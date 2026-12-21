use crate::{config::Entry, wide};
use anyhow::{ensure, Result};
use std::{
    io,
    mem::size_of,
    ptr::{null, null_mut},
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::{HWND, LPARAM, RECT, WPARAM},
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::{EM_LIMITTEXT, EM_SETMARGINS, EM_SETSEL},
            HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow},
            Input::KeyboardAndMouse::*,
            WindowsAndMessaging::*,
        },
    },
};

const STYLE: u32 = WS_POPUP | WS_CAPTION | WS_SYSMENU | DS_MODALFRAME as u32;
const PATH_LABEL: i32 = 10;
const PATH: i32 = 11;
const ALIAS_LABEL: i32 = 12;
const ALIAS: i32 = 13;
const HINT: i32 = 14;
const ACTION: u32 = WM_APP + 1;
const REFIT: u32 = WM_APP + 2;

#[repr(C, align(4))]
struct Template {
    header: DLGTEMPLATE,
    strings: [u16; 3],
}

unsafe extern "system" fn dialog(hwnd: HWND, msg: u32, wp: WPARAM, _: LPARAM) -> isize {
    let id = match msg {
        WM_CLOSE => IDCANCEL,
        WM_COMMAND if matches!(wp as i32, IDOK | IDCANCEL) => wp as i32,
        WM_DPICHANGED | WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_EXITSIZEMOVE => {
            // Let the per-monitor dialog manager apply its suggested bounds first.
            PostMessageW(hwnd, REFIT, 0, 0);
            return 0;
        }
        _ => return 0,
    };
    PostMessageW(hwnd, ACTION, id as usize, 0);
    1
}

struct Editor {
    hwnd: HWND,
    disabled: HWND,
    font: HFONT,
    allow_alias: bool,
}

impl Drop for Editor {
    fn drop(&mut self) {
        unsafe {
            if !self.disabled.is_null() {
                EnableWindow(self.disabled, 1);
            }
            DestroyWindow(self.hwnd);
            if !self.font.is_null() {
                DeleteObject(self.font);
            }
        }
    }
}

pub(crate) fn edit(
    owner: HWND,
    group: &str,
    original: Option<&Entry>,
    allow_alias: bool,
) -> Result<Option<Entry>> {
    unsafe {
        let template = Template {
            header: DLGTEMPLATE {
                style: STYLE,
                dwExtendedStyle: WS_EX_DLGMODALFRAME,
                ..Default::default()
            },
            strings: [0; 3],
        };
        let instance = GetModuleHandleW(null());
        let hwnd = CreateDialogIndirectParamW(instance, &template.header, owner, Some(dialog), 0);
        if hwnd.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        let mut editor = Editor {
            hwnd,
            disabled: null_mut(),
            font: null_mut(),
            allow_alias,
        };
        let verb = if original.is_some() {
            "编辑"
        } else {
            "增加"
        };
        SetWindowTextW(hwnd, wide(&format!("{verb}路径 · {group}")).as_ptr());
        let control = |id: i32, class, text: &str, style| -> Result<HWND> {
            let child = CreateWindowExW(
                0,
                class,
                wide(text).as_ptr(),
                WS_CHILD | WS_VISIBLE | style,
                0,
                0,
                0,
                0,
                hwnd,
                id as _,
                instance,
                null(),
            );
            if child.is_null() {
                return Err(io::Error::last_os_error().into());
            }
            Ok(child)
        };
        // A one-row multiline EDIT preserves pasted line breaks for validation
        // instead of silently accepting just the first line of a path list.
        let field = WS_TABSTOP | WS_BORDER | (ES_AUTOHSCROLL | ES_MULTILINE) as u32;
        control(PATH_LABEL, w!("STATIC"), "路径", 0)?;
        let path = control(
            PATH,
            w!("EDIT"),
            original.map_or("", |e| e.path.as_str()),
            field,
        )?;
        SendMessageW(path, EM_LIMITTEXT, 0, 0);
        let hint = if allow_alias {
            control(ALIAS_LABEL, w!("STATIC"), "显示名称（别名）", 0)?;
            let alias = control(
                ALIAS,
                w!("EDIT"),
                original.map_or("", |e| e.alias.as_str()),
                field,
            )?;
            SendMessageW(alias, EM_LIMITTEXT, 0, 0);
            "显示名称可留空。"
        } else {
            "此分组仅保存路径。"
        };
        control(HINT, w!("STATIC"), hint, 0)?;
        control(
            IDOK,
            w!("BUTTON"),
            "确定",
            WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
        )?;
        control(IDCANCEL, w!("BUTTON"), "取消", WS_TABSTOP)?;
        SendMessageW(hwnd, DM_SETDEFID, IDOK as usize, 0);
        editor.layout(true)?;
        if !owner.is_null() && IsWindowEnabled(owner) != 0 {
            EnableWindow(owner, 0);
            editor.disabled = owner;
        }
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetFocus(path);
        SendMessageW(path, EM_SETSEL, 0, -1);
        editor.run()
    }
}

impl Editor {
    unsafe fn layout(&mut self, initial: bool) -> Result<()> {
        let hwnd = self.hwnd;
        let anchor = if initial {
            GetWindow(hwnd, GW_OWNER)
        } else {
            hwnd
        };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let monitor = MonitorFromWindow(anchor, MONITOR_DEFAULTTONEAREST);
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let work = info.rcWork;
        let (w, h) = (work.right - work.left, work.bottom - work.top);
        let flags = SWP_NOACTIVATE | SWP_NOZORDER;
        if initial {
            // Move the hidden dialog onto the panel's monitor before measuring DPI.
            SetWindowPos(
                hwnd,
                null_mut(),
                work.left + w / 2,
                work.top + h / 2,
                0,
                0,
                flags | SWP_NOSIZE,
            );
        }
        let dpi = GetDpiForWindow(hwnd);
        let mut frame = RECT::default();
        if AdjustWindowRectExForDpi(&mut frame, STYLE, 0, WS_EX_DLGMODALFRAME, dpi) == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let (dx, dy) = (frame.right - frame.left, frame.bottom - frame.top);
        let actions = if self.allow_alias { 102 } else { 60 };
        let height = actions + 46;
        let scale = (dpi as i32)
            .min((w - dx) * 96 / 440)
            .min((h - dy) * 96 / height)
            .max(1);
        let px = |n: i32| (n * scale + 48) / 96;
        let width = px(560).min(w - dx);
        let (cx, cy) = (width + dx, (px(height) + dy).min(h));
        let (x, y) = if initial {
            (work.left + (w - cx) / 2, work.top + (h - cy) / 2)
        } else {
            let mut rect = RECT::default();
            GetWindowRect(hwnd, &mut rect);
            (
                rect.left.clamp(work.left, work.right - cx),
                rect.top.clamp(work.top, work.bottom - cy),
            )
        };
        if SetWindowPos(hwnd, null_mut(), x, y, cx, cy, flags) == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let font = CreateFontW(
            -px(14),
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            0,
            0,
            CLEARTYPE_QUALITY as u32,
            0,
            w!("Microsoft YaHei UI"),
        );
        ensure!(!font.is_null(), "无法创建路径编辑窗口字体。");
        let place = |id, x, y, width, height| {
            let child = GetDlgItem(hwnd, id);
            SendMessageW(child, WM_SETFONT, font as usize, 0);
            MoveWindow(child, x, px(y), width, px(height), 1);
            if matches!(id, PATH | ALIAS) {
                let margin = px(5) as isize;
                SendMessageW(child, EM_SETMARGINS, 3, margin | (margin << 16));
            }
        };
        place(PATH_LABEL, px(18), 21, px(112), 24);
        place(PATH, px(134), 17, width - px(152), 27);
        if self.allow_alias {
            place(ALIAS_LABEL, px(18), 63, px(112), 24);
            place(ALIAS, px(134), 59, width - px(152), 27);
        }
        place(HINT, px(18), actions + 5, width - px(218), 25);
        place(IDOK, width - px(190), actions, px(82), 30);
        place(IDCANCEL, width - px(100), actions, px(82), 30);
        if !self.font.is_null() {
            DeleteObject(self.font);
        }
        self.font = font;
        Ok(())
    }

    unsafe fn run(&mut self) -> Result<Option<Entry>> {
        let hwnd = self.hwnd;
        let mut msg = MSG::default();
        while IsWindow(hwnd) != 0 {
            match GetMessageW(&mut msg, null_mut(), 0, 0) {
                -1 => return Err(io::Error::last_os_error().into()),
                0 => {
                    PostQuitMessage(msg.wParam as i32);
                    return Ok(None);
                }
                _ => {}
            }
            if msg.message == WM_CLOSE && msg.hwnd != hwnd {
                // The core handles --stop in its outer pump, not its window procedure.
                PostMessageW(msg.hwnd, WM_CLOSE, msg.wParam, msg.lParam);
                return Ok(None);
            }
            if msg.hwnd == hwnd && msg.message == REFIT {
                self.layout(false)?;
                continue;
            }
            if msg.hwnd == hwnd && msg.message == ACTION {
                if msg.wParam as i32 == IDCANCEL {
                    return Ok(None);
                }
                let path = text(GetDlgItem(hwnd, PATH))?;
                let alias = if self.allow_alias {
                    text(GetDlgItem(hwnd, ALIAS))?
                } else {
                    String::new()
                };
                let (id, warning) = if path.is_empty() {
                    (PATH, w!("请输入路径。"))
                } else if path.contains(['\r', '\n']) {
                    (PATH, w!("路径不能包含换行。"))
                } else if alias.contains(['\r', '\n']) {
                    (ALIAS, w!("显示名称不能包含换行。"))
                } else if alias.contains('?') || alias.contains("://") {
                    (ALIAS, w!("显示名称不能含 ? 或 ://。"))
                } else if !alias.is_empty() && path.contains("://") {
                    (ALIAS, w!("网址不支持显示名称，请留空。"))
                } else {
                    return Ok(Some(Entry { path, alias }));
                };
                SetWindowTextW(GetDlgItem(hwnd, HINT), warning);
                SetFocus(GetDlgItem(hwnd, id));
                continue;
            }
            if msg.message == WM_KEYDOWN && IsChild(hwnd, msg.hwnd) != 0 {
                let key = msg.wParam as u16;
                if key == VK_ESCAPE {
                    return Ok(None);
                }
                if matches!(GetDlgCtrlID(msg.hwnd), PATH | ALIAS) {
                    if key == VK_RETURN {
                        PostMessageW(hwnd, ACTION, IDOK as usize, 0);
                        continue;
                    }
                    if key == VK_A && GetKeyState(VK_CONTROL as i32) < 0 {
                        SendMessageW(msg.hwnd, EM_SETSEL, 0, -1);
                        continue;
                    }
                }
            }
            if IsDialogMessageW(hwnd, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        Ok(None)
    }
}

unsafe fn text(hwnd: HWND) -> Result<String> {
    let mut buf = vec![0; GetWindowTextLengthW(hwnd) as usize + 1];
    let len = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
    let mut value = String::from_utf16(&buf[..len as usize])?;
    if !value.contains(['\r', '\n']) {
        value.truncate(value.trim_end().len());
        value.drain(..value.len() - value.trim_start().len());
    }
    Ok(value)
}
