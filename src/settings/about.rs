use super::*;
use crate::{
    desktop,
    update::{self, Outcome, Prepared},
};
use std::{
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc,
    },
    thread::{self, JoinHandle},
};

const REPO: &str = env!("CARGO_PKG_REPOSITORY");
const ORIGINAL_URL: &str = "https://github.com/lch319/XiaoYao_QuickJump";
pub(super) const GITHUB: i32 = 110;
pub(super) const ORIGINAL: i32 = 111;
pub(super) const CHECK: i32 = 112;
pub(super) const INSTALL: i32 = 113;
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
            "「检查更新」仅查询版本。「立即更新」将下载新版并自动重启，保留配置和历史。",
            [176, 224, 551, 22],
        )?;
        self.control(w!("STATIC"), "", 0, STATUS, [176, 254, 321, 24])?;
        self.button("检查更新", CHECK, [504, 248, 96, 32])?;
        self.button("立即更新", INSTALL, [612, 248, 115, 32])?;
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
    task: Option<JoinHandle<Result<Outcome>>>,
    progress: Arc<AtomicU8>,
    phase: u8,
    installing: bool,
    result: String,
}

impl Update {
    unsafe fn display(&self, hwnd: HWND) {
        let label = GetDlgItem(hwnd, STATUS);
        if label.is_null() {
            return;
        }
        let message = if self.task.is_some() {
            match self.phase {
                0 => "正在查询 GitHub 最新正式版…",
                1 => "正在下载更新包和校验文件…",
                2 => "正在校验并解压更新包…",
                _ => "正在准备重启…",
            }
        } else if self.result.is_empty() {
            "从 GitHub 获取最新正式版。"
        } else {
            &self.result
        };
        SetWindowTextW(label, wide(message).as_ptr());
        for id in [CHECK, INSTALL] {
            EnableWindow(GetDlgItem(hwnd, id), self.task.is_none() as i32);
        }
    }

    pub(super) unsafe fn message(&mut self, hwnd: HWND, message: &str) {
        self.result = message.into();
        self.display(hwnd);
    }

    pub(super) unsafe fn action(&mut self, hwnd: HWND, id: i32) -> Result<()> {
        match id {
            GITHUB => desktop::open_url(REPO),
            ORIGINAL => desktop::open_url(ORIGINAL_URL),
            CHECK | INSTALL if self.task.is_none() => {
                self.installing = id == INSTALL;
                self.phase = 0;
                self.progress.store(0, Ordering::Relaxed);
                let progress = self.progress.clone();
                ensure!(SetTimer(hwnd, TIMER, 150, None) != 0, "无法启动更新计时器");
                match thread::Builder::new().spawn(move || update::run(id == INSTALL, &progress)) {
                    Ok(task) => self.task = Some(task),
                    Err(e) => {
                        KillTimer(hwnd, TIMER);
                        return Err(e.into());
                    }
                }
                self.display(hwnd);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    pub(super) unsafe fn poll(&mut self, hwnd: HWND) -> Result<Option<Prepared>> {
        if !self.task.as_ref().is_some_and(JoinHandle::is_finished) {
            let phase = self.progress.load(Ordering::Relaxed);
            if phase != self.phase {
                self.phase = phase;
                self.display(hwnd);
            }
            return Ok(None);
        }
        KillTimer(hwnd, TIMER);
        let result = self
            .task
            .take()
            .unwrap()
            .join()
            .unwrap_or_else(|_| Err(anyhow::anyhow!("更新任务意外中断")));
        match result {
            Ok(Outcome::Message(text)) => self.message(hwnd, &text),
            Ok(Outcome::Ready(package)) => return Ok(Some(package)),
            Err(_) if !self.installing => self.message(hwnd, "检查失败，请检查网络后重试。"),
            Err(e) => {
                self.message(hwnd, "更新失败，当前版本未改变。");
                return Err(e);
            }
        }
        Ok(None)
    }
}
