//! Settings can run nested native dialogs (colour picker, browsing, rule
//! editor). Keep those message pumps off the live panel/controller thread.
use super::*;
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    thread::{self, JoinHandle},
};
use windows_sys::Win32::System::Ole::{OleInitialize, OleUninitialize};

pub(super) const APPLIED: u32 = WM_APP + 21;
pub const SETTINGS_REQUEST: u32 = WM_APP + 22;

pub struct SettingsLink {
    pub monitor: usize,
    controller: usize,
    window: Arc<AtomicUsize>,
}

impl SettingsLink {
    pub fn opened(&self, hwnd: HWND) {
        self.window.store(hwnd as usize, Ordering::Release);
    }

    pub fn applied(&self) -> Result<()> {
        ensure!(
            unsafe { PostMessageW(self.controller as HWND, APPLIED, 0, 0) } != 0,
            "无法通知跳转窗口重新加载配置"
        );
        Ok(())
    }
}

pub(super) struct Editor {
    window: Arc<AtomicUsize>,
    thread: JoinHandle<Result<SettingsExit>>,
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { OleUninitialize() };
    }
}

impl Editor {
    pub fn start(
        owner: HWND,
        show: ShowSettings,
        cfg: Config,
        entry: SettingsEntry,
        monitor: usize,
    ) -> Result<Self> {
        let window = Arc::new(AtomicUsize::new(0));
        let link = SettingsLink {
            monitor,
            controller: owner as usize,
            window: window.clone(),
        };
        let thread = thread::Builder::new()
            .name("settings".into())
            .spawn(move || {
                ensure!(
                    unsafe { OleInitialize(std::ptr::null()) } >= 0,
                    "无法初始化设置窗口 OLE"
                );
                let _apartment = Apartment;
                let result = show(cfg, entry, &link);
                link.window.store(0, Ordering::Release);
                result
            })?;
        Ok(Self { window, thread })
    }

    pub fn activate(&self, entry: SettingsEntry, monitor: usize) {
        let owner = self.window.load(Ordering::Acquire) as HWND;
        if !owner.is_null() {
            unsafe {
                let active = GetLastActivePopup(owner);
                if IsIconic(active) != 0 {
                    ShowWindowAsync(active, SW_RESTORE);
                }
                SetForegroundWindow(active);
                if active == owner {
                    PostMessageW(owner, SETTINGS_REQUEST, entry as usize, monitor as isize);
                }
            }
        }
    }

    pub fn finished(&self) -> bool {
        self.thread.is_finished()
    }

    pub fn finish(self) -> Result<SettingsExit> {
        self.thread
            .join()
            .map_err(|_| anyhow::anyhow!("设置窗口异常退出，跳转服务仍在运行"))?
    }
}
