use super::{run, Outcome};
use anyhow::{anyhow, Result};
use std::{
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc,
    },
    thread::{self, JoinHandle},
};

/// One update at a time per host. Neither the settings nor the core message
/// loop waits on the network or on archive verification.
pub struct Task {
    worker: JoinHandle<Result<Outcome>>,
    progress: Arc<AtomicU8>,
    pub installing: bool,
}

impl Task {
    pub fn start(installing: bool) -> Result<Self> {
        let progress = Arc::new(AtomicU8::new(0));
        let phase = progress.clone();
        let worker = thread::Builder::new().spawn(move || run(installing, &phase))?;
        Ok(Self {
            worker,
            progress,
            installing,
        })
    }

    pub fn status(&self) -> &'static str {
        match self.progress.load(Ordering::Relaxed) {
            0 => "正在查询 GitHub 最新正式版…",
            1 => "正在下载更新包和校验文件…",
            2 => "正在校验并解压更新包…",
            _ => "正在准备重启…",
        }
    }

    pub fn finished(&self) -> bool {
        self.worker.is_finished()
    }

    pub fn finish(self) -> Result<Outcome> {
        self.worker
            .join()
            .map_err(|_| anyhow!("更新任务意外中断"))?
    }
}
