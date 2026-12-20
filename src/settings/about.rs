use super::*;
use crate::desktop;
use semver::Version;
use std::{
    ffi::c_void,
    thread::{self, JoinHandle},
};
use windows_sys::Win32::Networking::WinHttp::*;

const REPO: &str = env!("CARGO_PKG_REPOSITORY");
const LATEST: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases/latest");
const ORIGINAL_URL: &str = "https://github.com/lch319/XiaoYao_QuickJump";
pub(super) const GITHUB: i32 = 110;
pub(super) const ORIGINAL: i32 = 111;
pub(super) const CHECK: i32 = 112;
pub(super) const RELEASES: i32 = 113;
const STATUS: i32 = 114;
pub(super) const TIMER: usize = 1;

impl Form {
    pub(super) unsafe fn about(&mut self, cfg: &Config) -> Result<()> {
        self.section(
            concat!("XY QuickJump Rust    v", env!("CARGO_PKG_VERSION")),
            12,
        )?;
        self.caption(
            "在文件对话框中，直接跳到已打开的文件夹、常用路径或历史目录。",
            176,
            40,
            551,
        )?;
        self.label(
            "用 Rust 和 Win32 重构 XiaoYao 快速跳转。核心可独立运行，无需 AutoHotkey。",
            [176, 70, 551, 22],
        )?;
        self.section("项目与作者", 93)?;
        for (id, author, url, y) in [
            (
                GITHUB,
                concat!("Rust 重构：", env!("CARGO_PKG_AUTHORS")),
                REPO,
                120,
            ),
            (ORIGINAL, "原版项目：逍遥", ORIGINAL_URL, 158),
        ] {
            // Keep the full URL as the accessible name of the icon-only button.
            self.button(url, id, [176, y, 34, 34])?;
            self.caption(author, 220, y + 4, 174)?;
            self.label(url.trim_start_matches("https://"), [396, y + 8, 331, 22])?;
        }
        self.section("版本更新", 196)?;
        self.label(
            "悬停路径后按回车或中键即可跳转。升级前请退出程序，保留配置和历史文件。",
            [176, 224, 551, 22],
        )?;
        self.control(w!("STATIC"), "", 0, STATUS, [176, 254, 321, 24])?;
        self.button("检查更新", CHECK, [504, 248, 96, 32])?;
        self.button("下载与日志", RELEASES, [612, 248, 115, 32])?;
        self.update.display(self.hwnd);
        self.section("使用统计", 298)?;
        let panel = i64::from(cfg.num("自动弹出常驻窗口次数", 0));
        let menu = i64::from(cfg.num("自动弹出菜单计数", 0));
        let manual = i64::from(cfg.num("手动弹出计数", 0));
        for (label, count, x, y) in [
            ("自动弹出跟随窗口", panel, 176, 330),
            ("自动弹出菜单", menu, 460, 330),
            ("手动呼出", manual, 176, 365),
            ("合计", panel + menu + manual, 460, 365),
        ] {
            self.caption(label, x, y, 145)?;
            self.label(&format!("{count} 次"), [x + 146, y + 4, 118, 22])?;
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Update {
    task: Option<JoinHandle<Result<String>>>,
    result: Option<String>,
}

impl Update {
    unsafe fn display(&self, hwnd: HWND) {
        let label = GetDlgItem(hwnd, STATUS);
        if label.is_null() {
            return;
        } // Page changed while waiting.
        let checking = self.task.is_some();
        let message = if checking {
            "正在查询 GitHub 最新正式版…"
        } else {
            self.result
                .as_deref()
                .unwrap_or("点击检查最新正式版，不会自动安装。")
        };
        SetWindowTextW(label, wide(message).as_ptr());
        EnableWindow(GetDlgItem(hwnd, CHECK), (!checking) as i32);
    }

    pub(super) unsafe fn action(&mut self, hwnd: HWND, id: i32) -> Result<()> {
        match id {
            GITHUB => desktop::open_url(REPO),
            ORIGINAL => desktop::open_url(ORIGINAL_URL),
            RELEASES => desktop::open_url(LATEST),
            CHECK if self.task.is_none() => {
                let task = thread::Builder::new().spawn(check_latest)?;
                ensure!(
                    SetTimer(hwnd, TIMER, 150, None) != 0,
                    "无法启动更新检查计时器"
                );
                self.task = Some(task);
                self.display(hwnd);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    pub(super) unsafe fn poll(&mut self, hwnd: HWND) {
        if self.task.as_ref().is_some_and(JoinHandle::is_finished) {
            KillTimer(hwnd, TIMER);
            let task = self.task.take().unwrap();
            self.result = Some(match task.join() {
                Ok(Ok(message)) => message,
                _ => "检查失败，请重试或点击「下载与日志」。".into(),
            });
            self.display(hwnd);
        }
    }
}

struct Handle(*mut c_void);
impl Handle {
    fn new(raw: *mut c_void) -> io::Result<Self> {
        if raw.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(raw))
        }
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}

// Use the stable release redirect only. Never execute a URL supplied by the server.
fn check_latest() -> Result<String> {
    let mut location = [0u16; 512];
    let mut bytes = size_of_val(&location) as u32;
    unsafe {
        let session = Handle::new(WinHttpOpen(
            w!("XY-QuickJump"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            null(),
            null(),
            0,
        ))?;
        ensure!(WinHttpSetTimeouts(session.0, 4000, 4000, 4000, 5000) != 0);
        let host = Handle::new(WinHttpConnect(session.0, w!("github.com"), 443, 0))?;
        let path = LATEST.strip_prefix("https://github.com").unwrap();
        let request = Handle::new(WinHttpOpenRequest(
            host.0,
            w!("HEAD"),
            wide(path).as_ptr(),
            null(),
            null(),
            null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        let flags = WINHTTP_DISABLE_REDIRECTS;
        ensure!(
            WinHttpSetOption(
                request.0,
                WINHTTP_OPTION_DISABLE_FEATURE,
                std::ptr::from_ref(&flags).cast(),
                size_of_val(&flags) as u32
            ) != 0
        );
        ensure!(WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0) != 0);
        ensure!(WinHttpReceiveResponse(request.0, null_mut()) != 0);
        ensure!(
            WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_LOCATION,
                null(),
                location.as_mut_ptr().cast(),
                &mut bytes,
                null_mut()
            ) != 0
        );
    }
    let url = String::from_utf16(&location[..bytes as usize / 2])?;
    notice(&url, env!("CARGO_PKG_VERSION"))
}

fn notice(url: &str, current: &str) -> Result<String> {
    let releases = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases");
    if url == releases {
        return Ok("暂未发布正式版。".into());
    }
    let tag = url
        .strip_prefix(releases)
        .and_then(|s| s.strip_prefix("/tag/"))
        .ok_or_else(|| anyhow::anyhow!("未找到版本标签"))?;
    let latest = Version::parse(tag.strip_prefix('v').unwrap_or(tag))?;
    ensure!(latest.pre.is_empty());
    Ok(match latest.cmp_precedence(&Version::parse(current)?) {
        std::cmp::Ordering::Greater => format!("发现新版 v{latest}，请点击「下载与日志」。"),
        std::cmp::Ordering::Equal => format!("已是最新正式版 v{latest}。"),
        std::cmp::Ordering::Less => format!("当前版本高于正式版 v{latest}。"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stable_redirects_only_and_numeric_order() {
        let status = |tag: &str| notice(&format!("{REPO}/releases/tag/{tag}"), "0.2.9");
        assert!(status("v0.2.10").unwrap().contains("发现新版 v0.2.10"));
        assert!(status("0.2.9").unwrap().contains("已是最新"));
        assert!(status("v0.2.8").unwrap().contains("高于"));
        assert!(status("v1.0.0-beta.1").is_err());
        assert!(notice("https://example.org/releases/tag/v1.0.0", "0.2.9").is_err());
        assert!(notice(&format!("{REPO}/releases"), "0.2.9")
            .unwrap()
            .contains("暂未发布"));
    }
}
