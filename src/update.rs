//! The initiating executable's backup runs the installer after handoff.
mod download;
mod files;
mod task;

pub use task::Task;

use crate::{config::Config, home, instance_name, wide, window, CORE_CLASS, GUI_CLASS};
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
    Foundation::{GetLastError, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, WAIT_OBJECT_0},
    Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT,
    System::Threading::{
        CreateMutexW, OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    },
    UI::WindowsAndMessaging::GetWindowThreadProcessId,
};

const FILES: [&str; 4] = [
    crate::GUI_EXE,
    crate::CORE_EXE,
    "plugin/Everything64.dll",
    "plugin/get_tabs.lua",
];
const LATEST: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases/latest");
pub const MODE: &str = "--apply-update";
const GUI_BUSY: &str = "同目录的当前版本图形程序正在运行，请先退出图形程序，或在「关于」中更新。";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Program {
    Gui,
    Core,
}

impl Program {
    fn file(self) -> &'static str {
        FILES[self as usize]
    }

    fn from_path(path: &Path) -> Option<Self> {
        let name = path.file_name()?;
        [Self::Gui, Self::Core]
            .into_iter()
            .find(|p| name.eq_ignore_ascii_case(std::ffi::OsStr::new(p.file())))
    }
}

pub enum Outcome {
    Message(String),
    Ready(Prepared),
}

pub fn run(install: bool, progress: &AtomicU8) -> Result<Outcome> {
    let exe = env::current_exe()?;
    let initiator = Program::from_path(&exe);
    if install && initiator == Some(Program::Core) {
        ensure!(window(&GUI_CLASS).is_null(), GUI_BUSY);
    }
    let (version, bytes) = match download::fetch(install, progress)? {
        download::Release::Current(message) => return Ok(Outcome::Message(message)),
        download::Release::New(version, bytes) => (version, bytes),
    };
    let root = home();
    let initiator = initiator.context("请恢复程序原文件名后再更新")?;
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
        initiator,
        backup,
        helper: None,
        committed: false,
    };
    let next = prepared.backup.join("next");
    fs::create_dir(&next)?;
    files::stage(&bytes, &version, &next).context("更新包解压或版本校验失败")?;
    drop(bytes);
    progress.store(3, Ordering::Relaxed);
    let helper = prepared.backup.join(initiator.file());
    fs::copy(exe, &helper).context("无法备份当前程序")?;
    let mut command = Command::new(helper);
    command.arg(MODE).arg(process::id().to_string());
    if initiator == Program::Gui {
        let mut core_pid = 0;
        unsafe {
            GetWindowThreadProcessId(window(&CORE_CLASS), &mut core_pid);
        }
        ensure!(core_pid != 0, "未找到当前版本的配套核心");
        command.arg(core_pid.to_string());
    }
    let mut child = command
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
    ensure!(signal != [2], GUI_BUSY);
    ensure!(signal == [1], "更新助手未就绪");
    Ok(Outcome::Ready(prepared))
}

// Discarding a result closes the anonymous pipe without authorizing replacement.
pub struct Prepared {
    initiator: Program,
    backup: PathBuf,
    helper: Option<Child>,
    committed: bool,
}

impl Prepared {
    pub fn launch(mut self) -> Result<()> {
        let only = match self.initiator {
            Program::Gui => Config::existing()?.on("只保留核心后台", false),
            Program::Core => {
                ensure!(window(&GUI_CLASS).is_null(), GUI_BUSY);
                true
            }
        };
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

fn restart(root: &Path, program: Program) -> Result<()> {
    let mut child = Command::new(root.join(program.file()))
        .current_dir(root)
        .spawn()
        .context("无法重启程序")?;
    if unsafe { WaitForSingleObject(child.as_raw_handle(), 750) } == WAIT_OBJECT_0 {
        bail!("程序启动后异常退出：{:?}", child.try_wait()?);
    }
    Ok(())
}

// Match Desktop::create in the original installation, not the helper's backup
// directory. Hold the guard through replacement so a GUI cannot race handoff.
fn reserve_gui(root: &Path) -> Result<Option<OwnedHandle>> {
    let class = wide(&instance_name(
        "Controller",
        root,
        env!("CARGO_PKG_VERSION"),
    ));
    unsafe {
        let raw = CreateMutexW(std::ptr::null(), 0, class.as_ptr());
        let status = GetLastError();
        if raw.is_null() && status == ERROR_ACCESS_DENIED {
            // An elevated controller may already hold the mutex.
            return Ok(None);
        }
        ensure!(!raw.is_null(), "无法确认图形程序是否已退出");
        let handle = OwnedHandle::from_raw_handle(raw);
        Ok((status != ERROR_ALREADY_EXISTS).then_some(handle))
    }
}

pub fn apply() -> Result<()> {
    let backup = home();
    let backups = backup.parent().context("缺少备份目录")?;
    ensure!(
        backups.ends_with("backups")
            && backup
                .file_name()
                .is_some_and(|s| s.to_string_lossy().starts_with("upgrade-")),
        "请从程序的更新入口启动更新"
    );
    let root = backups.parent().context("未找到程序目录")?;
    let next = backup.join("next");
    let mut args = env::args().skip(2);
    let mut pid = || -> Result<u32> { Ok(args.next().context("缺少原进程信息")?.parse()?) };
    let initiator = Program::from_path(&env::current_exe()?).context("无效的更新助手")?;
    let gui = if initiator == Program::Gui {
        Some(running(pid()?, &root.join(Program::Gui.file()))?)
    } else {
        None
    };
    let core = running(pid()?, &root.join(Program::Core.file()))?;
    ensure!(args.next().is_none(), "原进程信息不符");
    let guard = if initiator == Program::Core {
        reserve_gui(root)?
    } else {
        None
    };
    let busy = initiator == Program::Core && guard.is_none();
    io::stdout().write_all(&[if busy { 2 } else { 1 }])?;
    io::stdout().flush()?;
    let mut mode = [0];
    if busy || io::stdin().read(&mut mode)? == 0 {
        return Ok(());
    }
    let program = match mode[0] {
        0 if initiator == Program::Gui => Program::Gui,
        1 => Program::Core,
        _ => bail!("无效的重启方式"),
    };
    let processes = gui.into_iter().chain([core]);
    let result = replace(root, &next, backup, initiator, processes, || {
        restart(root, program)
    });
    drop(guard);
    if let Err(e) = result {
        crate::desktop::alert(&format!("自动更新失败：{e:#}"));
    }
    Ok(())
}

fn replace(
    root: &Path,
    next: &Path,
    backup: &Path,
    initiator: Program,
    processes: impl IntoIterator<Item = OwnedHandle>,
    start: impl Fn() -> Result<()>,
) -> Result<()> {
    for handle in processes {
        if unsafe { WaitForSingleObject(handle.as_raw_handle(), 15000) } != WAIT_OBJECT_0 {
            bail!("原进程未及时退出，文件未替换。请退出后手动重新启动。");
        }
    }
    if let Err(error) = files::install(root, next, backup, initiator, &start) {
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
