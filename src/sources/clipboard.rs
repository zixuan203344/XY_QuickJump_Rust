//! Total Commander 和 XYplorer 的双栏查询都把结果写进系统剪贴板。
//! 先复制所有可还原的格式；无法无损保存时改用控件，不清空用户数据。
use super::{path_line, pid, send, Manager, Window};
use crate::wide;
use std::{
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows::core::w;
use windows_sys::Win32::{
    Foundation::{GetLastError, GlobalFree, ERROR_SUCCESS, HANDLE, HWND},
    Graphics::Gdi::{DeleteEnhMetaFile, DeleteMetaFile, DeleteObject},
    System::{
        DataExchange::*,
        Memory::{GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE},
        Ole::*,
    },
    UI::WindowsAndMessaging::*,
};

struct Open;
impl Open {
    fn acquire(owner: HWND) -> Option<Self> {
        let start = Instant::now();
        while unsafe { OpenClipboard(owner) } == 0 {
            if start.elapsed() >= Duration::from_millis(60) {
                return None;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Some(Self)
    }

    fn snapshot(&self) -> Option<Vec<Format>> {
        let mut formats = Vec::new();
        let mut id = 0;
        unsafe {
            loop {
                id = EnumClipboardFormats(id);
                if id == 0 {
                    return (GetLastError() == ERROR_SUCCESS).then_some(formats);
                }
                let kind = match id as u16 {
                    CF_OWNERDISPLAY
                    | CF_PRIVATEFIRST..=CF_PRIVATELAST
                    | CF_GDIOBJFIRST..=CF_GDIOBJLAST => return None,
                    CF_DSPBITMAP => CF_BITMAP,
                    CF_DSPMETAFILEPICT => CF_METAFILEPICT,
                    CF_DSPENHMETAFILE => CF_ENHMETAFILE,
                    other => other,
                };
                let src = GetClipboardData(id);
                if src.is_null() {
                    return None;
                }
                let handle = OleDuplicateData(src, kind, GMEM_MOVEABLE);
                if handle.is_null() {
                    return None;
                }
                formats.push(Format { id, kind, handle });
            }
        }
    }

    fn text(&self) -> Option<String> {
        unsafe {
            let handle = GetClipboardData(CF_UNICODETEXT as u32);
            if handle.is_null() {
                return None;
            }
            let len = GlobalSize(handle) / 2;
            let data = GlobalLock(handle).cast::<u16>();
            if data.is_null() {
                return None;
            }
            let units = std::slice::from_raw_parts(data, len);
            let end = units.iter().position(|&c| c == 0).unwrap_or(len);
            let text = String::from_utf16_lossy(&units[..end]);
            GlobalUnlock(handle);
            Some(text)
        }
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}

struct Format {
    id: u32,
    kind: u16,
    handle: HANDLE,
}
impl Drop for Format {
    fn drop(&mut self) {
        if self.handle.is_null() {
            return;
        }
        unsafe {
            match self.kind {
                CF_BITMAP | CF_PALETTE => {
                    DeleteObject(self.handle);
                }
                CF_ENHMETAFILE => {
                    DeleteEnhMetaFile(self.handle);
                }
                CF_METAFILEPICT => {
                    let pic = GlobalLock(self.handle).cast::<METAFILEPICT>();
                    if !pic.is_null() {
                        DeleteMetaFile((*pic).hMF);
                        GlobalUnlock(self.handle);
                    }
                    GlobalFree(self.handle);
                }
                _ => {
                    GlobalFree(self.handle);
                }
            }
        }
    }
}

struct Owner(HWND);
impl Drop for Owner {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.0);
        }
    }
}

fn copy_path(win: &Window, source: bool) {
    if win.manager == Manager::Total {
        // cm_CopySrcPathToClip / cm_CopyTrgPathToClip
        send(win.hwnd, 1075, if source { 2029 } else { 2030 }, 0, 200);
    } else {
        let mut script = wide(if source {
            "::copytext get('path', a);"
        } else {
            "::copytext get('path', i);"
        });
        let data = COPYDATASTRUCT {
            dwData: 0x0040_0001,
            cbData: ((script.len() - 1) * 2) as u32,
            lpData: script.as_mut_ptr().cast(),
        };
        send(win.hwnd, WM_COPYDATA, 0, &data as *const _ as isize, 200);
    }
}

fn read(win: &Window, owner: HWND) -> Option<Vec<String>> {
    let mut paths = Vec::new();
    let open = Open::acquire(owner)?;
    let mut saved = open.snapshot()?;
    let initial = unsafe { GetClipboardSequenceNumber() };
    let mut seq = initial;
    drop(open);
    for source in [true, false] {
        if unsafe { GetClipboardSequenceNumber() } != seq || pid(win.hwnd) != win.pid {
            break;
        }
        copy_path(win, source);
        if unsafe { GetClipboardSequenceNumber() } == seq {
            continue;
        }
        if pid(unsafe { GetClipboardOwner() }) != win.pid {
            break;
        }
        seq = unsafe { GetClipboardSequenceNumber() };
        let Some(open) = Open::acquire(owner) else {
            break;
        };
        if unsafe { GetClipboardSequenceNumber() } != seq {
            break;
        }
        if let Some(text) = open.text() {
            if let Some(path) = path_line(&text) {
                paths.push(path.to_owned());
            }
        }
        seq = unsafe { GetClipboardSequenceNumber() };
    }
    // 用户或其他程序刚复制了新内容时，不能把旧快照覆盖回去。
    if seq != initial {
        if let Some(_open) = Open::acquire(owner) {
            unsafe {
                if GetClipboardSequenceNumber() == seq
                    && pid(GetClipboardOwner()) == win.pid
                    && EmptyClipboard() != 0
                {
                    for item in &mut saved {
                        if !SetClipboardData(item.id, item.handle).is_null() {
                            item.handle = null_mut(); // 剪贴板已接管句柄。
                        }
                    }
                }
            }
        }
    }
    Some(paths)
}

pub(super) fn panes(win: &Window) -> Vec<String> {
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            w!("STATIC").as_ptr(),
            null(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            null_mut(),
            null_mut(),
            null(),
        )
    };
    if hwnd.is_null() {
        return Vec::new();
    }
    let owner = Owner(hwnd);
    read(win, owner.0).unwrap_or_default()
}
