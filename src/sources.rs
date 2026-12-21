//! 自动跳转优先取最近前台窗口。列举已打开目录时，先固定 Z 序再发跨进程消息。
mod clipboard;
mod double_cmd;
pub mod everything;
mod opus;
mod recent;

pub use opus::favorites;
pub use recent::{Lookup, RecentManager};

use crate::config::Config;
use std::{
    fs::{self, OpenOptions},
    io::Read,
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows::{
    core::{w, Interface},
    Win32::{
        System::Com::{CoCreateInstance, IServiceProvider, CLSCTX_LOCAL_SERVER},
        UI::Shell::{
            Folder2, IShellBrowser, IShellFolderViewDual, IShellWindows, IWebBrowserApp,
            SID_STopLevelBrowser, ShellWindows,
        },
    },
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND},
    System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    },
    UI::WindowsAndMessaging::*,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Manager {
    Explorer,
    Opus,
    Total,
    Xy,
    QDir,
    Double,
}

struct Window {
    hwnd: HWND,
    pid: u32,
    manager: Manager,
    exe: PathBuf,
    paths: Vec<String>,
}

fn classify(class: &str, exe: &str) -> Option<Manager> {
    match (class, exe) {
        ("cabinetwclass" | "explorewclass", "explorer.exe") => Some(Manager::Explorer),
        ("dopus.lister", "dopus.exe") => Some(Manager::Opus),
        ("ttotal_cmd" | "tfrmmain", "doublecmd.exe") => Some(Manager::Double),
        ("ttotal_cmd", name) if name.starts_with("totalcmd") && name.ends_with(".exe") => {
            Some(Manager::Total)
        }
        ("thunderrt6formdc", "xyplorer.exe") => Some(Manager::Xy),
        (c, name)
            if c.starts_with("atl:") && name.starts_with("q-dir") && name.ends_with(".exe") =>
        {
            Some(Manager::QDir)
        }
        _ => None,
    }
}

fn pid(hwnd: HWND) -> u32 {
    let mut id = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut id) };
    id
}

fn identify(hwnd: HWND, buffer: &mut [u16]) -> Option<Window> {
    let mut name = [0u8; 256];
    let len = unsafe { GetClassNameA(hwnd, name.as_mut_ptr(), name.len() as i32) };
    let class = std::str::from_utf8_mut(&mut name[..len as usize]).ok()?;
    class.make_ascii_lowercase();
    if !matches!(
        &*class,
        "cabinetwclass"
            | "explorewclass"
            | "dopus.lister"
            | "ttotal_cmd"
            | "tfrmmain"
            | "thunderrt6formdc"
    ) && !class.starts_with("atl:")
    {
        return None;
    }
    let pid = pid(hwnd);
    let mut len = buffer.len() as u32;
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let ok = QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut len);
        CloseHandle(process);
        if ok == 0 {
            return None;
        }
    }
    let exe = PathBuf::from(String::from_utf16(&buffer[..len as usize]).ok()?);
    let manager = classify(class, &exe.file_name()?.to_str()?.to_ascii_lowercase())?;
    Some(Window {
        hwnd,
        pid,
        manager,
        exe,
        paths: Vec::new(),
    })
}

fn windows(parent: HWND) -> Vec<HWND> {
    unsafe extern "system" fn collect(hwnd: HWND, param: isize) -> i32 {
        if IsWindowVisible(hwnd) != 0 {
            (*(param as *mut Vec<HWND>)).push(hwnd);
        }
        1
    }
    let mut list = Vec::new();
    let param = &mut list as *mut Vec<HWND> as isize;
    unsafe {
        if parent.is_null() {
            EnumWindows(Some(collect), param);
        } else {
            EnumChildWindows(parent, Some(collect), param);
        }
    }
    list
}

pub fn opened(cfg: &Config) -> Vec<String> {
    collect_paths(cfg, false)
}

fn collect_paths(cfg: &Config, first_only: bool) -> Vec<String> {
    let mut buffer = vec![0u16; 32768];
    let mut managers: Vec<_> = windows(null_mut())
        .into_iter()
        .filter_map(|h| identify(h, &mut buffer))
        .collect();
    if managers.iter().any(|w| w.manager == Manager::Explorer) {
        explorer(&mut managers, false);
    }
    let mut exported_opus = Vec::new();
    for win in &mut managers {
        if pid(win.hwnd) != win.pid {
            continue;
        }
        // /info 一次导出同进程的全部 Lister。
        if win.manager == Manager::Opus && exported_opus.contains(&win.pid) {
            continue;
        }
        if win.manager != Manager::Explorer {
            win.paths = other_paths(win, cfg, &mut buffer);
        }
        if !win.paths.is_empty() {
            if first_only {
                return std::mem::take(&mut win.paths);
            }
            if win.manager == Manager::Opus {
                exported_opus.push(win.pid);
            }
        }
    }
    managers.into_iter().flat_map(|w| w.paths).collect()
}

fn other_paths(win: &Window, cfg: &Config, buffer: &mut [u16]) -> Vec<String> {
    let paths = match win.manager {
        Manager::Opus => opus::tabs(win, cfg.on("DirectoryOpus全标签路径", true)),
        Manager::Total | Manager::Xy => clipboard::panes(win),
        Manager::Double => double_cmd::tabs(win, cfg),
        Manager::QDir => Vec::new(),
        Manager::Explorer => unreachable!(),
    };
    if paths.is_empty() {
        control_paths(win.hwnd, buffer)
    } else {
        paths
    }
}

fn shell_windows() -> windows::core::Result<IShellWindows> {
    unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER) }
}

fn browser_tab(app: &IWebBrowserApp) -> Option<HWND> {
    unsafe {
        let services: IServiceProvider = app.cast().ok()?;
        let browser: IShellBrowser = services
            .QueryService(&IShellBrowser::IID)
            .or_else(|_| services.QueryService(&SID_STopLevelBrowser))
            .ok()?;
        Some(browser.GetWindow().ok()?.0)
    }
}

fn active_tab(hwnd: HWND) -> HWND {
    unsafe {
        let class = w!("ShellTabWindowClass").as_ptr();
        let first = FindWindowExW(hwnd, null_mut(), class, null());
        let mut child = first;
        while !child.is_null() {
            if IsWindowVisible(child) != 0 {
                return child;
            }
            child = FindWindowExW(hwnd, child, class, null());
        }
        first
    }
}

fn explorer(managers: &mut [Window], active_only: bool) {
    let Ok(shell) = shell_windows() else { return };
    unsafe {
        for i in 0..shell.Count().unwrap_or(0) {
            let Ok(app) = shell
                .Item(&i.into())
                .and_then(|item| item.cast::<IWebBrowserApp>())
            else {
                continue;
            };
            let Ok(handle) = app.HWND() else { continue };
            let Some(win) = managers
                .iter_mut()
                .find(|w| w.manager == Manager::Explorer && w.hwnd == handle.0 as HWND)
            else {
                continue;
            };
            // Win11 的多个标签共用顶层 HWND；只有当前 ShellTabWindowClass 可见。
            let tab = active_tab(win.hwnd);
            let active = !tab.is_null() && browser_tab(&app) == Some(tab);
            if active_only && !tab.is_null() && !active {
                continue;
            }
            let Ok(path) = app
                .Document()
                .and_then(|doc| doc.cast::<IShellFolderViewDual>())
                .and_then(|view| view.Folder())
                .and_then(|folder| folder.cast::<Folder2>())
                .and_then(|folder| folder.Self_())
                .and_then(|item| item.Path())
            else {
                continue;
            };
            let path = path.to_string();
            if !Path::new(&path).is_absolute() {
                continue;
            }
            if active_only {
                win.paths.push(path);
                return;
            }
            if active {
                win.paths.insert(0, path);
            } else {
                win.paths.push(path);
            }
        }
    }
}

fn send(hwnd: HWND, msg: u32, wparam: usize, lparam: isize, timeout: u32) -> Option<usize> {
    let mut result = 0;
    let ok = unsafe {
        SendMessageTimeoutW(
            hwnd,
            msg,
            wparam,
            lparam,
            SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT | SMTO_BLOCK,
            timeout,
            &mut result,
        )
    };
    (ok != 0).then_some(result)
}

fn focus(hwnd: HWND) -> HWND {
    unsafe {
        let thread = GetWindowThreadProcessId(hwnd, null_mut());
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        if thread != 0
            && GetGUIThreadInfo(thread, &mut gui) != 0
            && IsChild(hwnd, gui.hwndFocus) != 0
        {
            return gui.hwndFocus;
        }
        hwnd
    }
}

fn control_paths(hwnd: HWND, buffer: &mut [u16]) -> Vec<String> {
    let mut paths = Vec::new();
    let start = Instant::now();
    let focused = focus(hwnd);
    let mut controls = windows(hwnd);
    // Q-Dir 的活动列表和地址框位于同一子面板。
    if hwnd != focused {
        let pane = unsafe { GetParent(focused) };
        controls.sort_by_key(|&child| unsafe { child != focused && IsChild(pane, child) == 0 });
    }
    for child in controls {
        if start.elapsed() >= Duration::from_millis(160) {
            break;
        }
        let Some(len) = send(child, WM_GETTEXTLENGTH, 0, 0, 30) else {
            continue;
        };
        if len < 3 || len >= buffer.len() {
            continue;
        }
        let Some(count) = send(child, WM_GETTEXT, len + 1, buffer.as_mut_ptr() as isize, 30) else {
            continue;
        };
        if count > len {
            continue;
        }
        let text = String::from_utf16_lossy(&buffer[..count]);
        paths.extend(text.lines().filter_map(path_line).map(str::to_owned));
    }
    paths
}

fn path_line(line: &str) -> Option<&str> {
    let path = line.trim().trim_matches('"');
    Path::new(path).is_absolute().then_some(path)
}

// 等写入者关闭文件后再读取，避免得到半个 UTF-8 字符或不完整的标签列表。
fn wait_for_export(path: &Path, timeout: Duration) -> Option<String> {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if let Ok(mut file) = OpenOptions::new().read(true).share_mode(0).open(path) {
            let mut text = String::new();
            file.read_to_string(&mut text).ok()?;
            return Some(text);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    None
}

struct Export(PathBuf);
impl Drop for Export {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_window_classes_are_not_sufficient() {
        assert_eq!(
            classify("ttotal_cmd", "doublecmd.exe"),
            Some(Manager::Double)
        );
        assert_eq!(
            classify("ttotal_cmd", "totalcmd64.exe"),
            Some(Manager::Total)
        );
        assert_eq!(classify("atl:0042", "q-dir_x64.exe"), Some(Manager::QDir));
        assert_eq!(classify("atl:0042", "other.exe"), None);
        assert_eq!(classify("thunderrt6formdc", "other.exe"), None);
    }

    #[test]
    fn roots_and_unc_are_not_relative_or_virtual_paths() {
        assert_eq!(path_line("\"C:\\\""), Some(r"C:\"));
        assert_eq!(path_line(r"\\files\共享"), Some(r"\\files\共享"));
        assert_eq!(path_line("C:relative"), None);
        assert_eq!(path_line("::{shell}"), None);
        assert_eq!(path_line("lib://收藏"), None);
    }
}
