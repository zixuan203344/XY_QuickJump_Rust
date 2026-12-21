//! Keep potentially blocking filesystem metadata calls off the Win32 message loops.
use crate::target::Directory;
use anyhow::{ensure, Result};
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    time::{Duration, Instant},
};

static ACTIVE: AtomicUsize = AtomicUsize::new(0);
const LIMIT: usize = 4;
const TIMEOUT: Duration = Duration::from_secs(4);

struct Permit;
impl Drop for Permit {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::Relaxed);
    }
}

pub struct PathTask {
    result: Receiver<Result<Directory>>,
    started: Instant,
}
impl PathTask {
    pub(crate) fn start(work: impl FnOnce() -> Result<Directory> + Send + 'static) -> Result<Self> {
        // A disconnected share can outlive the caller. Never queue unlimited
        // native requests or perform a late dialog action from a worker.
        ensure!(
            ACTIVE
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| (n < LIMIT)
                    .then_some(n + 1))
                .is_ok(),
            "仍有路径未响应，请稍后重试"
        );
        let permit = Permit;
        let (tx, result) = mpsc::channel();
        std::thread::Builder::new()
            .name("path-check".into())
            .spawn(move || {
                let _permit = permit;
                let _ = tx.send(work());
            })?;
        Ok(Self {
            result,
            started: Instant::now(),
        })
    }
    pub fn resolve(path: String, create: bool) -> Result<Self> {
        Self::start(move || {
            if path.contains("://") {
                Ok(Directory {
                    original: path,
                    unc: None,
                })
            } else {
                crate::target::directory(path, create)
            }
        })
    }
    pub fn poll(&self) -> Option<Result<Directory>> {
        if self.started.elapsed() >= TIMEOUT {
            return Some(Err(anyhow::anyhow!("访问路径超时，请检查网络或磁盘")));
        }
        match self.result.try_recv() {
            Ok(value) => Some(value),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(anyhow::anyhow!("路径检查异常结束"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stalled_metadata_never_blocks_the_ui_or_delivers_a_late_result() {
        let (send, recv) = mpsc::channel();
        let mut task = PathTask::start(move || {
            recv.recv()?;
            Ok(Directory {
                original: "stale".into(),
                unc: None,
            })
        })
        .unwrap();
        assert!(task.poll().is_none());
        task.started -= TIMEOUT;
        send.send(()).unwrap();
        assert!(task.poll().unwrap().is_err());
    }
}
