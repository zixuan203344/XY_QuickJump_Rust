//! One read-only watcher per popup host, only while a panel exists.
use super::*;
use std::{
    sync::{
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
        Arc,
    },
    thread,
};
use windows_sys::Win32::System::Ole::{OleInitialize, OleUninitialize};

// Only value data crosses threads. Shell COM objects and Window handles stay
// on the apartment that obtained them.
struct Folders {
    manager: Manager,
    hwnd: usize,
    pid: u32,
    paths: Arc<Vec<String>>,
    sampled: Instant,
    focused: bool,
    title: Vec<u16>,
}

impl Folders {
    fn matches(&self, win: &Window) -> bool {
        self.pid == win.pid
            && self.manager == win.manager
            && (self.manager == Manager::Opus || self.hwnd == win.hwnd as usize)
    }
}

fn read(
    cfg: &Config,
    first_only: bool,
    prior: Option<&[Folders]>,
    buffer: &mut [u16],
) -> Vec<Folders> {
    let mut managers: Vec<_> = windows(null_mut())
        .into_iter()
        .filter_map(|h| identify(h, buffer))
        .collect();
    if managers.iter().any(|w| w.manager == Manager::Explorer) {
        explorer(&mut managers, false);
    }
    let foreground = unsafe { GetForegroundWindow() };
    let mut result: Vec<Folders> = Vec::with_capacity(managers.len());
    for win in managers {
        if pid(win.hwnd) != win.pid
            || (win.manager == Manager::Opus && result.iter().any(|s| s.matches(&win)))
        {
            continue;
        }
        let old = prior.and_then(|v| v.iter().find(|s| s.matches(&win)));
        let focused = foreground == win.hwnd;
        let mut sampled = Instant::now();
        let title = if win.manager == Manager::Opus {
            let n = unsafe { GetWindowTextW(win.hwnd, buffer.as_mut_ptr(), 512) };
            buffer[..n as usize].to_vec()
        } else {
            Vec::new()
        };
        let paths = match win.manager {
            Manager::Explorer => Arc::new(win.paths),
            _ if prior.is_none() => Arc::new(other_paths(&win, cfg, buffer)),
            Manager::Opus => {
                // Foreground and title changes are cheap hints. Fall back to a
                // slower scan for fixed titles and tabs opened in the background.
                if let Some(old) = old.filter(|s| {
                    s.focused == focused
                        && s.title == title
                        && s.hwnd == win.hwnd as usize
                        && s.sampled.elapsed() < Duration::from_secs(if focused { 2 } else { 5 })
                }) {
                    sampled = old.sampled;
                    old.paths.clone()
                } else {
                    let tabs = opus::tabs(&win, cfg.on("DirectoryOpus全标签路径", true));
                    if tabs.is_empty() {
                        old.map_or_else(
                            || Arc::new(fallback_paths(&win, cfg, buffer)),
                            |s| s.paths.clone(),
                        )
                    } else {
                        Arc::new(tabs)
                    }
                }
            }
            Manager::QDir => Arc::new(control_paths(win.hwnd, buffer)),
            // The explicit listing uses the clipboard or sends an export
            // hotkey for these managers. Never do either on a background poll.
            Manager::Total | Manager::Xy | Manager::Double => old.map_or_else(
                || Arc::new(control_paths(win.hwnd, buffer)),
                |s| s.paths.clone(),
            ),
        };
        let ready = first_only && !paths.is_empty();
        result.push(Folders {
            manager: win.manager,
            hwnd: win.hwnd as usize,
            pid: win.pid,
            paths,
            sampled,
            focused,
            title,
        });
        if ready {
            break;
        }
    }
    result
}

fn paths(rows: &[Folders]) -> impl Iterator<Item = &String> {
    rows.iter().flat_map(|s| s.paths.iter())
}

pub(super) fn collect_paths(cfg: &Config, first_only: bool) -> Vec<String> {
    read(cfg, first_only, None, &mut vec![0; 32768])
        .into_iter()
        .flat_map(|s| Arc::unwrap_or_clone(s.paths))
        .collect()
}

pub(crate) struct Watch {
    changes: Receiver<Vec<String>>,
    refresh: SyncSender<()>,
}

impl Watch {
    // The first Shell/Opus enumeration can be the slowest. Never wait for it
    // in the thread that paints the picker, even in one-shot refresh mode.
    pub(crate) fn start(cfg: &Config, host: HWND) -> std::io::Result<Self> {
        let (tx, changes) = mpsc::sync_channel(1);
        let (refresh, wait) = mpsc::sync_channel(1);
        let cfg = cfg.clone();
        let host = host as usize;
        thread::Builder::new()
            .name("live-folders".into())
            .spawn(move || {
                let ole = unsafe { OleInitialize(null()) } >= 0;
                let mut buffer = vec![0; 32768];
                let auto = cfg.on("列表自动刷新", true);
                let mut previous = Vec::new();
                let mut explicit = true;
                loop {
                    // Only an explicit request may use clipboard/export hotkeys.
                    let next = read(
                        &cfg,
                        false,
                        (!explicit).then_some(previous.as_slice()),
                        &mut buffer,
                    );
                    if explicit || paths(&next).ne(paths(&previous)) {
                        if tx.send(paths(&next).cloned().collect()).is_err() {
                            break;
                        }
                        unsafe {
                            PostMessageW(host as HWND, crate::popup::FOLDERS_READY, 0, 0);
                        }
                    }
                    previous = next;
                    if auto {
                        explicit = match wait.recv_timeout(Duration::from_millis(600)) {
                            Ok(()) => true,
                            Err(RecvTimeoutError::Timeout) => false,
                            Err(RecvTimeoutError::Disconnected) => break,
                        };
                    } else if wait.recv().is_err() {
                        break;
                    }
                }
                if ole {
                    unsafe { OleUninitialize() };
                }
            })?;
        Ok(Self { changes, refresh })
    }

    pub(crate) fn rescan(&self) {
        // At most one outstanding explicit refresh behind a slow manager.
        let _ = self.refresh.try_send(());
    }

    pub(crate) fn changed(&self) -> Option<Vec<String>> {
        self.changes.try_iter().last()
    }
}
