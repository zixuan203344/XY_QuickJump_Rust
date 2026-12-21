//! 仅跟踪真正到过前台的管理器。窗口失焦后不再追踪它在后台发生的导航。
use super::{active_tab, classify, collect_paths, explorer, identify, opus, other_paths, Manager};
use crate::{config::Config, target::Target};
use anyhow::{ensure, Result};
use std::{
    ptr::null,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    task::Poll,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::HWND,
    System::Ole::{OleInitialize, OleUninitialize},
    UI::WindowsAndMessaging::GetWindowTextW,
};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Source {
    hwnd: usize,
    pid: u32,
    manager: Manager,
}

impl Source {
    fn read(t: &Target) -> Option<Self> {
        Some(Self {
            hwnd: t.hwnd as usize,
            pid: t.pid,
            manager: classify(&t.class.to_ascii_lowercase(), &t.exe.to_ascii_lowercase())?,
        })
    }

    fn capture(self) -> bool {
        matches!(self.manager, Manager::Explorer | Manager::Opus)
    }

    fn path(self, cfg: Option<&Config>) -> Option<String> {
        let mut buffer = [0u16; 32768];
        let mut win = identify(self.hwnd as HWND, &mut buffer)?;
        if win.pid != self.pid || win.manager != self.manager {
            return None;
        }
        match self.manager {
            Manager::Explorer => {
                explorer(std::slice::from_mut(&mut win), true);
                win.paths.pop()
            }
            Manager::Opus => opus::active_tab(&win),
            // 旧管理器可能使用剪贴板或导出热键，只在实际发起跳转时查询。
            _ => other_paths(&win, cfg?, &mut buffer).into_iter().next(),
        }
    }
}

// Shell COM 可能无响应，限制超时或失焦后仍留在系统调用里的线程数量。
static ACTIVE: AtomicUsize = AtomicUsize::new(0);
struct Permit;
impl Drop for Permit {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::Relaxed);
    }
}

pub struct Lookup {
    result: Receiver<Option<String>>,
    started: Instant,
}

impl Lookup {
    fn start(read: impl FnOnce() -> Option<String> + Send + 'static) -> Result<Self> {
        ensure!(
            ACTIVE
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| (n < 3)
                    .then_some(n + 1))
                .is_ok(),
            "文件管理器仍未响应"
        );
        let permit = Permit;
        let (tx, result) = mpsc::channel();
        thread::Builder::new()
            .name("manager-path".into())
            .spawn(move || {
                let _permit = permit;
                if unsafe { OleInitialize(null()) } >= 0 {
                    let _ = tx.send(read());
                    unsafe { OleUninitialize() };
                }
            })?;
        Ok(Self {
            result,
            started: Instant::now(),
        })
    }

    pub fn opened(cfg: &Config) -> Result<Self> {
        let cfg = cfg.clone();
        Self::start(move || collect_paths(&cfg, true).into_iter().next())
    }

    pub fn poll(&self) -> Poll<Option<String>> {
        match self.result.try_recv() {
            Ok(path) => Poll::Ready(path),
            Err(TryRecvError::Empty) if self.started.elapsed() < Duration::from_secs(2) => {
                Poll::Pending
            }
            Err(_) => Poll::Ready(None),
        }
    }
}

// 标题/可见标签仅用于决定何时取样，不把标题猜作文件系统路径。
#[derive(PartialEq, Eq)]
struct Hint {
    title: [u16; 512],
    tab: HWND,
}

impl Hint {
    fn read(source: Source) -> Self {
        let hwnd = source.hwnd as HWND;
        let mut title = [0; 512];
        unsafe { GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32) };
        let tab = if source.manager == Manager::Explorer {
            active_tab(hwnd)
        } else {
            std::ptr::null_mut()
        };
        Self { title, tab }
    }
}

#[derive(Default)]
pub struct RecentManager {
    last: Option<Source>,
    visit: Option<Instant>,
    path: Option<String>,
    focused: Option<(Hint, Instant)>,
    refresh: Option<Instant>,
    capture: Option<Lookup>,
    lookup: Option<Lookup>,
}

impl RecentManager {
    // Only a real manager activation can arm another navigation. Sampling,
    // directory enumeration and ordinary application switches are not visits.
    pub fn visit(&self) -> Option<Instant> {
        self.visit
    }

    pub fn foreground(&mut self, target: Option<&Target>) {
        self.lookup = None;
        let now = Instant::now();
        if self.focused.take().is_some() {
            // 即使两个目录同名或标题是固定的，也在离开时读一次最终活动面板。
            self.refresh = Some(now);
        }
        let Some(source) = target.and_then(Source::read) else {
            return;
        };
        self.visit = Some(now);
        if self.last != Some(source) {
            self.last = Some(source);
            self.path = None;
            self.capture = None;
            self.refresh = None;
        }
        if source.capture() {
            self.focused = Some((Hint::read(source), now));
            self.refresh = Some(now + Duration::from_millis(150));
        }
    }

    pub fn tick(&mut self) {
        let Some(source) = self.last else { return };
        if let Some(capture) = &self.capture {
            if let Poll::Ready(path) = capture.poll() {
                self.capture = None;
                if path.is_some() {
                    self.path = path;
                }
            }
        }
        let now = Instant::now();
        if let Some((hint, checked)) = &mut self.focused {
            let interval = match source.manager {
                Manager::Opus => Duration::from_millis(1500),
                _ => Duration::from_millis(500),
            };
            if checked.elapsed() >= interval {
                *checked = now;
                let current = Hint::read(source);
                if *hint != current {
                    *hint = current;
                    self.refresh = Some(now);
                }
            }
        }
        if self.capture.is_none() && self.refresh.is_some_and(|due| now >= due) {
            self.refresh = None;
            self.capture = Lookup::start(move || source.path(None)).ok();
        }
    }

    pub fn automatic(&mut self, cfg: &Config) -> Result<Poll<Option<String>>> {
        if self.last.is_some_and(Source::capture) {
            if self.refresh.is_some() || self.capture.is_some() {
                return Ok(Poll::Pending);
            }
            return Ok(Poll::Ready(self.path.clone()));
        }
        if self.lookup.is_none() {
            self.lookup = Some(match self.last {
                Some(source) => {
                    let cfg = cfg.clone();
                    Lookup::start(move || source.path(Some(&cfg)))?
                }
                None => Lookup::opened(cfg)?,
            });
        }
        let path = self.lookup.as_ref().unwrap().poll();
        if path.is_ready() {
            self.lookup = None;
        }
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visited() -> RecentManager {
        RecentManager {
            last: Some(Source {
                hwnd: 1,
                pid: 1,
                manager: Manager::Explorer,
            }),
            path: Some(r"D:\visited".into()),
            ..Default::default()
        }
    }

    #[test]
    fn picker_waits_for_final_tab_but_closing_the_window_keeps_the_snapshot() {
        let cfg = Config::from_text("");
        for (final_tab, expected) in [(Some(r"D:\new"), r"D:\new"), (None, r"D:\visited")] {
            let mut recent = visited();
            let (tx, result) = mpsc::channel();
            recent.capture = Some(Lookup {
                result,
                started: Instant::now(),
            });
            assert_eq!(recent.automatic(&cfg).unwrap(), Poll::Pending);
            tx.send(final_tab.map(str::to_owned)).unwrap();
            recent.tick();
            assert_eq!(
                recent.automatic(&cfg).unwrap(),
                Poll::Ready(Some(expected.to_owned()))
            );
        }
    }

    #[test]
    fn unrelated_foreground_preserves_last_folder_but_another_manager_supersedes_it() {
        let mut recent = visited();
        let mut target = Target {
            hwnd: 2 as HWND,
            pid: 2,
            class: "#32770".into(),
            exe: "dopus.exe".into(),
            title: String::new(),
        };
        recent.foreground(Some(&target));
        assert_eq!(
            recent.automatic(&Config::from_text("")).unwrap(),
            Poll::Ready(Some(r"D:\visited".into()))
        );
        target.class = "TTOTAL_CMD".into();
        target.exe = "TOTALCMD64.EXE".into();
        recent.foreground(Some(&target));
        assert_eq!(recent.last.unwrap().manager, Manager::Total);
        assert_eq!(recent.path, None);
    }
}
