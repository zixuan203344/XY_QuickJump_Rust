//! The current GUI's backup runs the installer, so neither live executable
//! has to be overwritten until its original process has actually exited.
mod download;
mod files;

use crate::{home, window, Config, CORE_CLASS};
use anyhow::{bail, ensure, Context, Result};
use std::{
    env, fs,
    io::{self, Read, Write},
    os::windows::{
        ffi::OsStringExt,
        fs::MetadataExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    process::{self, Child, Command, Stdio},
    sync::atomic::{AtomicU8, Ordering},
};
use windows_sys::Win32::{
    Foundation::WAIT_OBJECT_0,
    Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT,
    System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    },
    UI::WindowsAndMessaging::GetWindowThreadProcessId,
};

const FILES: [&str; 4] = [
    "xy-quickjump.exe",
    "xy-quickjump-core.exe",
    "plugin/Everything64.dll",
    "plugin/get_tabs.lua",
];
const LATEST: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases/latest");
pub const MODE: &str = "--apply-update";

pub enum Outcome {
    Message(String),
    Ready(Prepared),
}

pub fn run(install: bool, progress: &AtomicU8) -> Result<Outcome> {
    let (version, bytes) = match download::fetch(install, progress)? {
        download::Release::Current(message) => return Ok(Outcome::Message(message)),
        download::Release::New(version, bytes) => (version, bytes),
    };
    let root = home();
    let gui = env::current_exe()?;
    ensure!(
        gui.file_name() == Some(FILES[0].as_ref()),
        "请恢复程序原文件名后再更新"
    );
    let mut core_pid = 0;
    unsafe {
        GetWindowThreadProcessId(window(&CORE_CLASS), &mut core_pid);
    }
    ensure!(core_pid != 0, "未找到当前版本的配套核心");
    let backups = root.join("backups");
    fs::create_dir_all(&backups).context("无法创建备份目录")?;
    ensure!(
        fs::symlink_metadata(&backups)?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "备份目录不可使用链接"
    );
    let backup = backups.join(format!(
        "upgrade-{}-{}",
        chrono::Local::now().format("%Y%m%d-%H%M%S-%f"),
        process::id()
    ));
    fs::create_dir(&backup)?;
    let mut prepared = Prepared {
        backup,
        helper: None,
        committed: false,
    };
    let next = prepared.backup.join("next");
    fs::create_dir(&next)?;
    files::stage(&bytes, &version, &next).context("更新包解压或版本校验失败")?;
    drop(bytes);
    progress.store(3, Ordering::Relaxed);
    let helper = prepared.backup.join(FILES[0]);
    fs::copy(gui, &helper).context("无法备份图形程序")?;
    let mut child = Command::new(helper)
        .arg(MODE)
        .arg(process::id().to_string())
        .arg(core_pid.to_string())
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .context("启动更新助手失败")?;
    let mut ready = child.stdout.take().unwrap();
    prepared.helper = Some(child);
    let mut signal = [0];
    ready
        .read_exact(&mut signal)
        .context("更新助手无法确认当前程序与核心的身份")?;
    ensure!(signal == [1], "更新助手未就绪");
    Ok(Outcome::Ready(prepared))
}

// Closing settings or discarding a result closes the anonymous pipe. The
// helper may proceed only after an explicit handoff from the settings loop.
pub struct Prepared {
    backup: PathBuf,
    helper: Option<Child>,
    committed: bool,
}

impl Prepared {
    pub fn launch(mut self) -> Result<()> {
        let only = Config::existing()?.on("只保留核心后台", false);
        self.helper
            .as_mut()
            .unwrap()
            .stdin
            .take()
            .unwrap()
            .write_all(&[u8::from(only)])?;
        self.committed = true;
        Ok(())
    }
}

impl Drop for Prepared {
    fn drop(&mut self) {
        if !self.committed {
            if let Some(child) = &mut self.helper {
                drop(child.stdin.take());
                let _ = child.wait();
            }
            let _ = fs::remove_dir_all(&self.backup);
        }
    }
}

// Obtain real wait handles before signalling readiness. Never terminate by
// filename: another installation may be running in parallel.
fn running(pid: u32, path: &Path) -> Result<OwnedHandle> {
    let mut buf = vec![0u16; 32768];
    let mut len = buf.len() as u32;
    unsafe {
        let raw = OpenProcess(
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            pid,
        );
        ensure!(!raw.is_null(), "无法等待原进程退出");
        let handle = OwnedHandle::from_raw_handle(raw);
        ensure!(
            QueryFullProcessImageNameW(raw, 0, buf.as_mut_ptr(), &mut len) != 0,
            "无法读取进程路径"
        );
        let image = PathBuf::from(std::ffi::OsString::from_wide(&buf[..len as usize]));
        ensure!(
            image.canonicalize()? == path.canonicalize()?,
            "目标进程不属于当前安装目录"
        );
        Ok(handle)
    }
}

fn restart(root: &Path, index: usize) -> Result<()> {
    let mut child = Command::new(root.join(FILES[index]))
        .current_dir(root)
        .spawn()
        .context("无法重启程序")?;
    if unsafe { WaitForSingleObject(child.as_raw_handle(), 750) } == WAIT_OBJECT_0 {
        bail!("程序启动后异常退出：{:?}", child.try_wait()?);
    }
    Ok(())
}

pub fn apply() -> Result<()> {
    let backup = home();
    let backups = backup.parent().context("缺少备份目录")?;
    ensure!(
        backups.ends_with("backups")
            && backup
                .file_name()
                .is_some_and(|s| s.to_string_lossy().starts_with("upgrade-")),
        "请从关于页启动更新"
    );
    let root = backups.parent().context("未找到程序目录")?;
    let next = backup.join("next");
    let mut args = env::args().skip(2);
    let mut pid = || -> Result<u32> { Ok(args.next().context("缺少原进程信息")?.parse()?) };
    let gui = running(pid()?, &root.join(FILES[0]))?;
    let core = running(pid()?, &root.join(FILES[1]))?;
    io::stdout().write_all(&[1])?;
    io::stdout().flush()?;
    let mut mode = [0];
    if io::stdin().read(&mut mode)? == 0 {
        return Ok(());
    }
    ensure!(mode[0] <= 1, "无效的重启方式");
    let start = || restart(root, mode[0] as usize);
    if let Err(e) = replace(root, &next, backup, [gui, core], start) {
        crate::desktop::alert(&format!("自动更新失败：{e:#}"));
    }
    Ok(())
}

fn replace(
    root: &Path,
    next: &Path,
    backup: &Path,
    processes: [OwnedHandle; 2],
    start: impl Fn() -> Result<()>,
) -> Result<()> {
    for handle in processes {
        if unsafe { WaitForSingleObject(handle.as_raw_handle(), 15000) } != WAIT_OBJECT_0 {
            bail!("原进程未及时退出，文件未替换。请退出后手动重新启动。");
        }
    }
    if let Err(error) = files::install(root, next, backup, &start) {
        if error.is::<files::IncompleteRollback>() {
            return Err(error.context(format!("备份位置：{}", backup.display())));
        }
        start()
            .with_context(|| format!("更新失败：{error:#}，请从 {} 恢复旧版", backup.display()))?;
        return Err(error.context(format!("已尝试重启原版本。备份：{}", backup.display())));
    }
    let _ = fs::remove_dir_all(next);
    Ok(())
}
