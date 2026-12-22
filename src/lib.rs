//! Shared navigation, on-demand controls and updates. The graphical settings
//! editor and permanent tray remain exclusive to the desktop executable.
mod availability;
pub mod desktop;
pub mod icon;
mod item_editor;
mod items;
mod menu;
pub mod quick_menu;
pub use menu::preview::MenuPreview;
pub mod notice;
pub mod palette;
mod panel;
pub mod popup;
pub mod rounded;
pub mod update;
use popup::Groups;
use target::Target;
pub mod config;
pub mod dialog;
pub mod path_task;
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
pub(crate) const GUI_EXE: &str = "XYJump.exe";
pub(crate) const CORE_EXE: &str = "XYJumpCore.exe";

// Both executables derive the same identity independently, including for
// --stop/--reload. The absolute installation path must never enter a mutex name.
fn instance_name(role: &str, dir: &Path, version: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    dir.as_os_str().to_ascii_lowercase().hash(&mut hasher);
    format!("XYJump.{role}.{version}.{:016x}", hasher.finish())
}
pub static CORE_CLASS: LazyLock<String> =
    LazyLock::new(|| instance_name("Core", home(), env!("CARGO_PKG_VERSION")));
pub static GUI_CLASS: LazyLock<String> =
    LazyLock::new(|| instance_name("Controller", home(), env!("CARGO_PKG_VERSION")));
pub const EVENT: u32 = WM_APP + 10;
pub const PAUSE: u32 = WM_APP + 11;
pub const RELOAD: u32 = WM_APP + 12;
pub const FAILED: u32 = WM_APP + 13;
pub const REARM: u32 = WM_APP + 14;
// Unlike PAUSE (the desktop tray's suspension state), the user's
// pause must survive opening and closing the settings window.
pub const CORE_MENU: u32 = WM_APP + 15;
pub const CORE_PAUSE: u32 = WM_APP + 16;
pub const CORE_RESUME: u32 = WM_APP + 17;
pub const CHECK_UPDATE: u32 = WM_APP + 18;
pub const INSTALL_UPDATE: u32 = WM_APP + 19;
pub const MANUAL_CHOICE: u32 = WM_APP + 20;
pub const SYNC_PANELS: u32 = WM_APP + 23;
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
/// Only pass a resolved folder here. History follows verified navigation, not
/// resolution or the act of posting a key to another window.
pub fn jump(t: &target::Target, folder: &target::Directory, cfg: &Config) -> Result<()> {
    ensure!(t.valid(), "目标窗口已关闭");
    dialog::jump(t, folder.navigation(), cfg)?;
    config::record(&folder.original, cfg)?;
    Ok(())
}
pub fn default_path(cfg: &Config) -> Option<String> {
    if cfg.on("历史路径设为默认路径", false) {
        if let Some(e) = config::visible_history(cfg).into_iter().next() {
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
    fn instance_identity_is_shared_only_by_the_same_install_and_version() {
        let name = |dir: &str, version: &str| instance_name("Core", Path::new(dir), version);
        assert_ne!(name(r"C:\工具", "1"), name(r"D:\工具", "1"));
        assert_ne!(name(r"C:\工具", "1"), name(r"C:\工具", "2"));
        assert_eq!(name(r"C:\QuickJump", "1"), name(r"c:\quickjump", "1"));
    }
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
