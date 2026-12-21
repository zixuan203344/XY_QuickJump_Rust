use crate::GUI_CLASS as CLASS;
use crate::{config::Config, wide, Target};
use anyhow::{ensure, Result};
use std::{
    env, io,
    mem::{size_of, zeroed},
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTONEAREST},
    System::{DataExchange::*, LibraryLoader::*, Memory::*, Registry::*, Threading::*},
    UI::{Shell::*, WindowsAndMessaging::*},
};

pub const TRAY: u32 = WM_APP + 1;
pub const SETTINGS: u32 = WM_APP + 2;
pub const UPDATE: u32 = WM_APP + 3;
pub fn alert(text: &str) {
    unsafe {
        MessageBoxW(
            null_mut(),
            wide(text).as_ptr(),
            wide("XYJump · 快速跳转").as_ptr(),
            MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND,
        );
    }
}
fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

pub fn open(path: &Path) -> Result<()> {
    ensure!(path.is_dir(), "目录不存在：{}", path.display());
    shell("open", path)
}
pub(crate) fn open_folder(folder: &crate::target::Directory) -> Result<()> {
    shell("open", Path::new(folder.navigation()))
}
pub(crate) fn open_settings() -> Result<()> {
    let gui = crate::home().join(crate::GUI_EXE);
    if gui.is_file() {
        std::process::Command::new(gui).arg("--settings").spawn()?;
        Ok(())
    } else {
        shell("open", &crate::home().join("个人配置.ini"))
    }
}

pub fn open_url(url: &'static str) -> Result<()> {
    shell("open", Path::new(url))
}

fn shell(verb: &str, path: &Path) -> Result<()> {
    execute(verb, path, None)
}

fn execute(verb: &str, path: &Path, arg: Option<&str>) -> Result<()> {
    let params = arg.map(wide);
    unsafe {
        let code = ShellExecuteW(
            null_mut(),
            wide(verb).as_ptr(),
            wide(&path.to_string_lossy()).as_ptr(),
            params.as_ref().map_or(null(), |s| s.as_ptr()),
            null(),
            SW_SHOWNORMAL,
        ) as isize;
        ensure!(code > 32, "启动失败（{code}）：{}", path.display());
        Ok(())
    }
}
pub fn elevate(cfg: &Config, arg: Option<&str>) -> Result<bool> {
    if cfg.on("管理员启动", false) && unsafe { IsUserAnAdmin() } == 0 {
        // Only pass the already parsed application switch to the UAC launch.
        execute("runas", &env::current_exe()?, arg)?;
        return Ok(true);
    }
    Ok(false)
}
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const STARTUP: &str = "XYJump";
const OLD_STARTUP: &str = "XYQuickJumpRust";

// A portable copy must not remove another installation's startup entry.
fn owns_command(root: &Path, command: &str, files: &[&str]) -> bool {
    let path = command.trim_matches('"');
    files.iter().any(|file| {
        root.join(file)
            .as_os_str()
            .eq_ignore_ascii_case(std::ffi::OsStr::new(path))
    })
}

fn registered_here(name: &str, files: &[&str]) -> io::Result<bool> {
    let mut size = 0;
    let path = wide(RUN_KEY);
    let name = wide(name);
    let read = |data, size| unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            path.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            data,
            size,
        )
    };
    match read(null_mut(), &mut size) {
        ERROR_FILE_NOT_FOUND => return Ok(false),
        ERROR_SUCCESS => {}
        e => return Err(io::Error::from_raw_os_error(e as i32)),
    }
    let mut buf = vec![0u16; size as usize / 2];
    let result = read(buf.as_mut_ptr().cast(), &mut size);
    if result != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(result as i32));
    }
    let cmd = String::from_utf16_lossy(&buf[..size as usize / 2]);
    Ok(owns_command(
        crate::home(),
        cmd.trim_end_matches('\0'),
        files,
    ))
}

fn legacy_startup() -> io::Result<bool> {
    registered_here(OLD_STARTUP, &["xy-quickjump.exe", "xy-quickjump-core.exe"])
}

pub fn migrate_startup(cfg: &Config) -> io::Result<()> {
    if legacy_startup()? {
        write_startup(cfg, true)?;
    }
    Ok(())
}

pub fn startup(cfg: &Config) -> io::Result<()> {
    write_startup(cfg, legacy_startup()?)
}

fn write_startup(cfg: &Config, migrate: bool) -> io::Result<()> {
    let enabled = cfg.on("开机自启", false);
    let remove_current = !enabled && registered_here(STARTUP, &[crate::GUI_EXE, crate::CORE_EXE])?;
    if !enabled && !remove_current && !migrate {
        return Ok(());
    }
    let exe = crate::home().join(if cfg.on("只保留核心后台", false) {
        crate::CORE_EXE
    } else {
        crate::GUI_EXE
    });
    unsafe {
        let mut key = null_mut();
        let code = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            wide(RUN_KEY).as_ptr(),
            0,
            null(),
            0,
            KEY_SET_VALUE,
            null(),
            &mut key,
            null_mut(),
        );
        if code != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(code as i32));
        }
        let name = wide(STARTUP);
        let mut code = if enabled {
            let cmd = wide(&format!("\"{}\"", exe.display()));
            RegSetValueExW(
                key,
                name.as_ptr(),
                0,
                REG_SZ,
                cmd.as_ptr().cast(),
                (cmd.len() * 2) as u32,
            )
        } else if remove_current {
            RegDeleteValueW(key, name.as_ptr())
        } else {
            ERROR_SUCCESS
        };
        if migrate && code == ERROR_SUCCESS {
            code = RegDeleteValueW(key, wide(OLD_STARTUP).as_ptr());
        }
        RegCloseKey(key);
        if code == ERROR_SUCCESS || code == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(code as i32))
        }
    }
}

pub fn copy(owner: HWND, text: &str) -> io::Result<()> {
    unsafe {
        let text = wide(text);
        check(OpenClipboard(owner))?;
        let result = (|| {
            let mem = GlobalAlloc(GMEM_MOVEABLE, text.len() * 2);
            if mem.is_null() {
                return Err(io::Error::last_os_error());
            }
            let data = GlobalLock(mem).cast::<u16>();
            if !data.is_null() {
                std::ptr::copy_nonoverlapping(text.as_ptr(), data, text.len());
                GlobalUnlock(mem);
                if EmptyClipboard() != 0 && !SetClipboardData(13, mem).is_null() {
                    return Ok(());
                }
            }
            let err = io::Error::last_os_error();
            GlobalFree(mem);
            Err(err)
        })();
        CloseClipboard();
        result
    }
}
pub fn paste(target: &Target) -> Result<()> {
    unsafe {
        ensure!(target.valid(), "目标窗口已关闭");
        SetForegroundWindow(target.hwnd);
        let mut info: GUITHREADINFO = zeroed();
        info.cbSize = size_of::<GUITHREADINFO>() as u32;
        check(GetGUIThreadInfo(
            GetWindowThreadProcessId(target.hwnd, null_mut()),
            &mut info,
        ))?;
        ensure!(
            !info.hwndFocus.is_null() && GetAncestor(info.hwndFocus, GA_ROOT) == target.hwnd,
            "请先选中目标输入框"
        );
        check(PostMessageW(info.hwndFocus, WM_PASTE, 0, 0))?;
        Ok(())
    }
}
fn taskbar_message() -> u32 {
    static MSG: std::sync::LazyLock<u32> = std::sync::LazyLock::new(|| unsafe {
        RegisterWindowMessageW(wide("TaskbarCreated").as_ptr())
    });
    *MSG
}
pub(crate) fn pointer_monitor() -> usize {
    unsafe {
        let mut point = POINT::default();
        if GetCursorPos(&mut point) == 0 {
            return 0;
        }
        MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) as usize
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // Shell callbacks are sent synchronously. Dispatch through the outer loop to avoid
    // borrowing the application recursively inside TrackPopupMenu and Ole calls.
    match msg {
        TRAY => {
            // Legacy NOTIFYICONDATA supplies the icon ID, not coordinates.
            // Capture the display before the controller or settings thread queues work.
            if matches!(l as u32, WM_LBUTTONDBLCLK | WM_RBUTTONUP) {
                PostMessageW(hwnd, UPDATE, pointer_monitor(), l);
            }
            0
        }
        m if m >= 0xc000 && m == taskbar_message() => {
            PostMessageW(hwnd, m, 0, 0);
            0
        }
        WM_CLOSE | WM_ENDSESSION => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, w, l),
    }
}
pub struct Desktop {
    pub hwnd: HWND,
    icon: NOTIFYICONDATAW,
    _icons: crate::icon::WindowIcons,
    visible: bool,
    pub taskbar: u32,
    _mutex: HANDLE,
}
impl Desktop {
    pub fn create() -> Result<Option<Self>> {
        unsafe {
            let class = wide(&CLASS);
            let mutex = CreateMutexW(null(), 0, class.as_ptr());
            if mutex.is_null() {
                return Err(io::Error::last_os_error().into());
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                CloseHandle(mutex);
                let other = FindWindowW(class.as_ptr(), null());
                if !other.is_null() {
                    PostMessageW(other, SETTINGS, 0, 0);
                }
                return Ok(None);
            }
            let instance = GetModuleHandleW(null());
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wndproc),
                hInstance: instance,
                lpszClassName: class.as_ptr(),
                ..zeroed()
            };
            ensure!(
                RegisterClassW(&wc) != 0,
                "注册主窗口失败：{}",
                io::Error::last_os_error()
            );
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class.as_ptr(),
                wide("XYJump").as_ptr(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            ensure!(
                !hwnd.is_null(),
                "创建主窗口失败：{}",
                io::Error::last_os_error()
            );
            let icons = crate::icon::WindowIcons::attach(hwnd);
            let mut icon = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: hwnd,
                uID: 1,
                uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
                uCallbackMessage: TRAY,
                hIcon: icons.small.0,
                ..zeroed()
            };
            let tip = wide(concat!("快速跳转 ", env!("CARGO_PKG_VERSION")));
            icon.szTip[..tip.len()].copy_from_slice(&tip);
            let taskbar = taskbar_message();
            ensure!(SetTimer(hwnd, 1, 50, None) != 0, "无法创建窗口监视定时器");
            Ok(Some(Self {
                hwnd,
                icon,
                _icons: icons,
                visible: false,
                taskbar,
                _mutex: mutex,
            }))
        }
    }
    pub fn tray(&mut self, show: bool) {
        unsafe {
            if self.visible == show {
                return;
            }
            self.visible =
                Shell_NotifyIconW(if show { NIM_ADD } else { NIM_DELETE }, &self.icon) != 0 && show;
        }
    }
    pub fn notify(&self, text: &str) {
        unsafe {
            if !self.visible {
                alert(text);
                return;
            }
            let mut data = self.icon;
            data.uFlags = NIF_INFO;
            data.dwInfoFlags = NIIF_INFO;
            for (unit, ch) in data.szInfo.iter_mut().take(255).zip(text.encode_utf16()) {
                *unit = ch;
            }
            Shell_NotifyIconW(NIM_MODIFY, &data);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn migration_only_claims_the_current_installation() {
        let dir = Path::new(r"D:\便携 软件");
        let names = ["xy-quickjump.exe", "xy-quickjump-core.exe"];
        assert!(owns_command(
            dir,
            r#""D:\便携 软件\xy-quickjump-core.exe""#,
            &names
        ));
        assert!(owns_command(dir, r"d:\便携 软件\XY-QUICKJUMP.EXE", &names));
        assert!(!owns_command(dir, r"D:\其他\xy-quickjump.exe", &names));
        assert!(!owns_command(
            dir,
            r#""D:\便携 软件\xy-quickjump.exe" --settings"#,
            &names
        ));
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        self.tray(false);
        unsafe {
            KillTimer(self.hwnd, 1);
            DestroyWindow(self.hwnd);
            CloseHandle(self._mutex);
        }
    }
}
