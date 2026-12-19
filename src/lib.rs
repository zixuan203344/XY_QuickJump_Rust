//! Shared data and navigation services; no dependency on the graphical frontend.
pub mod config;
pub mod dialog;
pub mod sources;
pub mod target;
use anyhow::{ensure, Result};
use config::Config;
use std::{
    env, fs,
    path::{Path, PathBuf},
    sync::LazyLock,
    time::SystemTime,
};
use windows_sys::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};
pub const CORE_CLASS: &str = "XYQuickJump.Rust.Core";
pub const GUI_CLASS: &str = "XYQuickJump.Rust.Controller";
pub const EVENT: u32 = WM_APP + 10;
pub const PAUSE: u32 = WM_APP + 11;
pub const RELOAD: u32 = WM_APP + 12;
pub const FAILED: u32 = WM_APP + 13;
pub fn window(class: &str) -> HWND {
    unsafe { FindWindowW(wide(class).as_ptr(), std::ptr::null()) }
}
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
pub fn home() -> &'static Path {
    static ROOT: LazyLock<PathBuf> =
        LazyLock::new(|| env::current_exe().unwrap().parent().unwrap().to_owned());
    &ROOT
}
pub fn stamp() -> Option<SystemTime> {
    fs::metadata(home().join("个人配置.ini"))
        .ok()?
        .modified()
        .ok()
}
pub fn jump(t: &target::Target, path: &str, cfg: &Config) -> Result<()> {
    ensure!(t.valid(), "目标窗口已关闭");
    let folder = if path.contains("://") {
        path.to_owned()
    } else {
        target::directory(path, cfg)?
    };
    ensure!(t.valid(), "目标窗口已关闭");
    dialog::jump(t.hwnd, &folder, cfg)?;
    config::record(&folder, cfg)?;
    Ok(())
}
pub fn default_path(cfg: &Config) -> Option<String> {
    if cfg.on("历史路径设为默认路径", false) {
        if let Some(e) = config::history().ok().and_then(|v| v.into_iter().next()) {
            return Some(e.path);
        }
    }
    let path = config::expand(cfg.get("默认路径", ""));
    (!path.is_empty()).then_some(path)
}
pub fn auto_path(cfg: &Config, opened: &[String]) -> Option<String> {
    if cfg.on("自动跳转到文件管理器路径", false) {
        opened.first().cloned()
    } else if cfg.on("自动跳转到默认路径", false) {
        default_path(cfg)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn manager_takes_precedence() {
        let mut c = Config::from_text(
            "[基础配置]\n自动跳转到文件管理器路径=开启\n自动跳转到默认路径=开启\n默认路径=D:\\固定",
        );
        assert_eq!(auto_path(&c, &[r"C:\活动".into()]).unwrap(), r"C:\活动");
        assert_eq!(auto_path(&c, &[]), None);
        c.set("自动跳转到文件管理器路径", "关闭");
        assert_eq!(auto_path(&c, &[]).unwrap(), r"D:\固定");
    }
}
