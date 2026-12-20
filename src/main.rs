#![windows_subsystem = "windows"]

mod settings;

use std::env;
use windows_sys::Win32::{
    System::Ole::{OleInitialize, OleUninitialize},
    UI::HiDpi::*,
};
use xy_quickjump::{
    config::{self, Config},
    desktop, home, icon,
    palette::{self, colorref},
    popup, sources,
    target::Target,
    update, wide,
};

fn start() -> anyhow::Result<()> {
    let cfg = Config::load()?;
    let arg = env::args().nth(1).filter(|s| s == "--settings");
    if desktop::elevate(&cfg, arg.as_deref())? {
        return Ok(());
    }
    popup::run_desktop(cfg, settings::show)
}

fn main() {
    if env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new(update::MODE)) {
        // Before handoff the parent reports failures through the settings UI.
        if update::apply().is_err() {
            std::process::exit(1);
        }
        return;
    }
    if let Some(code) = sources::everything::worker_exit_code() {
        std::process::exit(code);
    }
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        if OleInitialize(std::ptr::null_mut()) < 0 {
            desktop::alert("初始化 Windows OLE 失败");
            return;
        }
        if let Err(e) = start() {
            desktop::alert(&format!("{e:#}"));
        }
        OleUninitialize();
    }
}
