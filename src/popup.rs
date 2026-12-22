//! One implementation of the path panel, menu and search for either host.
mod editor;
use crate::{
    availability, config, default_path, desktop, home, item_editor,
    items::{custom_slots, Change, Source},
    jump, menu, panel,
    path_task::PathTask,
    sources, stamp,
    target::{directory, RuleAction, Target},
    window, CORE_CLASS, EVENT, FAILED, PAUSE, RELOAD,
};
pub use editor::{SettingsLink, SETTINGS_REQUEST};

use anyhow::{ensure, Result};
use config::{unique, Config, Entry};
use desktop::Desktop;
use menu::Command;
use panel::{Action, Panel};
use std::collections::HashMap;
use std::{
    cell::OnceCell,
    env, fs,
    mem::zeroed,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::null_mut,
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, Instant, SystemTime},
};
use windows_sys::Win32::{
    Foundation::*,
    System::Threading::{
        CreateWaitableTimerExW, SetWaitableTimer, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
        TIMER_ALL_ACCESS,
    },
    UI::WindowsAndMessaging::*,
};

pub(super) type Groups = Vec<(String, Vec<Entry>)>;
pub use panel::Preview;
pub const SETTINGS_WIDTH: i32 = 748;
// A non-activating panel is independent of navigation and the modal menu.
pub const AUTO_PANEL: usize = 6;
pub const FOLDERS_READY: u32 = WM_APP + 24;

pub enum SettingsExit {
    Cancelled,
    Saved,
    Updating,
}

pub enum SettingsEntry {
    General,
    About,
    Probe,
    Donate,
}

pub type ShowSettings = fn(Config, SettingsEntry, &SettingsLink) -> Result<SettingsExit>;

enum Host {
    Desktop(Box<Desktop>, ShowSettings),
    Background(HWND),
}

impl Host {
    fn hwnd(&self) -> HWND {
        match self {
            Self::Desktop(desk, _) => desk.hwnd,
            Self::Background(hwnd) => *hwnd,
        }
    }

    fn notify(&self, message: &str) {
        match self {
            Self::Desktop(desk, _) => desk.notify(message),
            Self::Background(_) => crate::notice::show(message, false),
        }
    }
}

fn catalog(cfg: &Config, exe: &str, opened: Vec<Entry>) -> Groups {
    let mut groups = vec![
        ("当前打开".into(), opened),
        ("常用路径".into(), cfg.common("常用路径", exe)),
        ("历史打开".into(), config::visible_history(cfg)),
        ("全部路径".into(), Vec::new()),
        (
            "do收藏夹".into(),
            if cfg.on("DO的收藏夹", true) {
                unique(sources::favorites(cfg).into_iter().map(Entry::plain))
            } else {
                vec![]
            },
        ),
    ];
    for i in custom_slots(cfg) {
        groups.push((
            Source::Favorite(i).name(cfg),
            cfg.common(&format!("常用路径{i}"), exe),
        ));
    }
    if cfg.on("失效路径显示设置", true) {
        availability::populate_all(&mut groups);
    }
    groups
}

fn filter_catalog(
    cache: &mut Option<availability::Availability>,
    cfg: &Config,
    groups: Groups,
) -> (Groups, Option<Groups>) {
    if cfg.on("失效路径显示设置", true) {
        return (groups, None);
    }
    let cache = cache.get_or_insert_with(availability::Availability::new);
    cache.check(&groups);
    let (visible, pending) = cache.filtered(&groups);
    (visible, pending.then_some(groups))
}

struct WaitingMenu {
    target: Target,
    global: bool,
    automatic: bool,
    groups: Groups,
    started: Instant,
}
struct PendingAction {
    task: PathTask,
    target: Option<Target>,
    focus: HWND,
}
fn rearm(hwnd: HWND, event: usize) {
    let monitor = window(&CORE_CLASS);
    if !monitor.is_null() {
        unsafe {
            PostMessageW(monitor, crate::REARM, hwnd as usize, event as isize);
        }
    }
}

fn control(msg: u32, value: usize) {
    let hwnd = window(&CORE_CLASS);
    if !hwnd.is_null() {
        unsafe {
            PostMessageW(hwnd, msg, value, 0);
        }
    }
}
fn connect() -> Result<()> {
    if window(&CORE_CLASS).is_null() {
        let mut child = std::process::Command::new(home().join(crate::CORE_EXE))
            .arg(concat!("--gui-version=", env!("CARGO_PKG_VERSION")))
            .spawn()?;
        let start = Instant::now();
        while window(&CORE_CLASS).is_null() {
            ensure!(
                child.try_wait()?.is_none() && start.elapsed() < Duration::from_secs(5),
                "匹配的后台核心未启动，请确认两个 EXE 的版本一致，并检查核心错误.log"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    control(RELOAD, 0);
    Ok(())
}

struct Session {
    target: Target,
    global: bool,
    automatic: bool,
    first_scan: bool,
    view: Panel,
    pending: Option<Groups>,
}
struct SearchResponse {
    id: usize,
    query: String,
    cfg: Config,
    rows: Vec<Entry>,
    status: sources::everything::Status,
    elapsed: Duration,
}
struct Search {
    send: Sender<(usize, String, Config)>,
    recv: Receiver<SearchResponse>,
}
impl Search {
    fn new() -> Self {
        let (send, requests) = mpsc::channel::<(usize, String, Config)>();
        let (results, recv) = mpsc::channel();
        // Coalesce pending requests by panel before starting the next SDK process.
        std::thread::spawn(move || {
            let mut engine = sources::everything::Engine::default();
            while let Ok((id, q, cfg)) = requests.recv() {
                let mut pending = HashMap::from([(id, (q, cfg))]);
                for (id, q, cfg) in requests.try_iter() {
                    pending.insert(id, (q, cfg));
                }
                for (id, (q, cfg)) in pending {
                    let started = Instant::now();
                    let result = engine.search(&q, &cfg);
                    let elapsed = started.elapsed();
                    let rows = unique(result.paths.into_iter().map(Entry::plain));
                    if results
                        .send(SearchResponse {
                            id,
                            query: q,
                            cfg,
                            rows,
                            status: result.status,
                            elapsed,
                        })
                        .is_err()
                    {
                        return;
                    }
                }
            }
        });
        Self { send, recv }
    }
}
pub struct PopupHost {
    host: Host,
    editor: Option<editor::Editor>,
    cfg: Config,
    modified: Option<SystemTime>,
    stored: bool,
    panels: Vec<Session>,
    folders: Option<sources::Watch>,
    opened: Option<Vec<Entry>>,
    deferred_menu: Option<Target>,
    availability: Option<availability::Availability>,
    waiting_menu: Option<WaitingMenu>,
    pending_action: Option<PendingAction>,
    search: Option<Search>,
    drag_timer: OnceCell<Option<OwnedHandle>>,
    paused: bool,
    poll: Instant,
    quit: bool,
}
impl PopupHost {
    pub fn background(hwnd: HWND, cfg: Config) -> Self {
        Self::new(Host::Background(hwnd), cfg)
    }

    pub fn control_menu(&mut self, paused: bool) -> Result<()> {
        let cmd = menu::background(self.host.hwnd(), paused);
        self.handle(cmd, None, true)
    }

    // The monitor is the only file watcher in background mode. A popup
    // write goes back to the monitor in the same dispatch, not on a later tick.
    pub fn take_saved(&mut self) -> Option<(&Config, Option<SystemTime>)> {
        std::mem::take(&mut self.stored).then_some((&self.cfg, self.modified))
    }

    pub fn apply_config(&mut self, cfg: &Config, modified: Option<SystemTime>) -> Result<()> {
        let restart_watch = ["列表自动刷新", "DirectoryOpus全标签路径", "给dc发送热键"]
            .iter()
            .any(|key| self.cfg.value(key) != cfg.value(key));
        self.cfg.clone_from(cfg);
        self.deferred_menu = None;
        self.modified = modified;
        self.stored = false;
        self.waiting_menu = None;
        self.pending_action = None;
        let previous = self.panels.len();
        self.panels.retain(|p| {
            p.target.valid()
                && !cfg.blocked(&p.target.exe)
                && (!p.automatic
                    || (cfg.on("自动弹出常驻窗口", true)
                        && !p.target.auto_blocked(cfg)
                        && p.target.supported(cfg)))
        });
        if restart_watch && !self.panels.is_empty() {
            self.folders = Some(sources::Watch::start(&self.cfg, self.host.hwnd())?);
            self.rebuild();
        } else {
            self.refresh();
        }
        if self.panels.len() != previous {
            self.remember()?;
        }
        Ok(())
    }

    pub fn restored_targets(&self) -> impl Iterator<Item = (HWND, u32)> + '_ {
        self.panels
            .iter()
            .filter(|p| !p.global)
            .map(|p| (p.target.hwnd, p.target.pid))
    }

    pub fn idle(&self) -> bool {
        self.panels.is_empty() && self.waiting_menu.is_none() && self.pending_action.is_none()
    }

    fn new(host: Host, cfg: Config) -> Self {
        let now = Instant::now();
        Self {
            host,
            editor: None,
            cfg,
            modified: stamp(),
            stored: false,
            panels: vec![],
            folders: None,
            opened: None,
            deferred_menu: None,
            availability: None,
            waiting_menu: None,
            pending_action: None,
            search: None,
            drag_timer: OnceCell::new(),
            paused: false,
            poll: now,
            quit: false,
        }
    }
    // Ready messages carry no pointers. Results of an old watcher disappear
    // with its receiver when settings change or the last panel closes.
    pub fn folders_ready(&mut self) {
        let Some(paths) = self.folders.as_ref().and_then(sources::Watch::changed) else {
            return;
        };
        let entries = unique(paths.into_iter().map(Entry::plain));
        for session in &mut self.panels {
            // A late availability result must not restore the old manager list.
            if let Some(pending) = &mut session.pending {
                pending[0].1.clone_from(&entries);
            }
            if std::mem::take(&mut session.first_scan) {
                session.view.finish_initial(&entries);
            } else {
                session.view.update_current(&entries);
            }
        }
        self.opened = Some(entries);
        if let Some(t) = self.deferred_menu.take() {
            if let Err(e) = self.auto_menu(&t) {
                self.host.notify(&format!("{e:#}"));
            }
        }
    }

    fn clear_folders(&mut self) {
        self.folders = None;
        self.opened = None;
        self.deferred_menu = None;
    }

    fn refresh(&mut self) {
        if self.panels.is_empty() {
            return;
        }
        if let Some(watch) = &self.folders {
            watch.rescan();
        }
        self.rebuild();
    }

    fn rebuild(&mut self) {
        for p in &mut self.panels {
            let (rows, pending) = filter_catalog(
                &mut self.availability,
                &self.cfg,
                catalog(
                    &self.cfg,
                    &p.target.exe,
                    self.opened.clone().unwrap_or_default(),
                ),
            );
            p.pending = pending;
            p.view.update(&self.cfg, rows);
        }
    }
    fn reload(&mut self) -> Result<()> {
        let cfg = Config::load()?;
        let modified = stamp();
        let was_background = self.cfg.on("只保留核心后台", false);
        let background = cfg.on("只保留核心后台", false);
        let sync = cfg.on("自动弹出常驻窗口", true)
            && (!self.cfg.on("自动弹出常驻窗口", true)
                || self.cfg.get("屏蔽xiaoyao程序列表", "") != cfg.get("屏蔽xiaoyao程序列表", "")
                || ["窗口列表1", "窗口列表2", crate::target::JUMP_RULES]
                    .iter()
                    .any(|key| self.cfg.lines(key).ne(cfg.lines(key))));
        if let Host::Desktop(desk, _) = &mut self.host {
            desk.tray(!background && !cfg.on("隐藏软件托盘图标", false));
            if background {
                // Keep the editor alive, not a second set of panels. The
                // monitor can restore the saved owners immediately.
                self.panels.clear();
                self.clear_folders();
                self.pending_action = None;
                self.waiting_menu = None;
                self.quit = self.editor.is_none();
            }
            connect()?;
        }
        if matches!(self.host, Host::Desktop(..)) && (background || was_background) {
            self.cfg = cfg;
            self.modified = modified;
            if !background && !self.paused {
                self.restore()?;
            }
        } else {
            self.apply_config(&cfg, modified)?;
        }
        if matches!(self.host, Host::Desktop(..)) {
            if sync {
                self.sync_panels()?;
            }
            desktop::startup(&self.cfg)?;
        }
        Ok(())
    }

    fn sync_panels(&mut self) -> Result<()> {
        if self.cfg.on("只保留核心后台", false) {
            control(crate::SYNC_PANELS, 0);
            Ok(())
        } else {
            self.attach_visible()
        }
    }

    // Settings can take foreground before the monitor sees an already-open
    // picker. Attach without activating, jumping, showing a menu or counting.
    pub fn attach_visible(&mut self) -> Result<()> {
        if self.paused || !self.cfg.on("自动弹出常驻窗口", true) {
            return Ok(());
        }
        let mut gui_pid = 0;
        let gui = window(&crate::GUI_CLASS);
        if !gui.is_null() {
            unsafe {
                GetWindowThreadProcessId(gui, &mut gui_pid);
            }
        }
        for hwnd in sources::windows(null_mut()) {
            if unsafe {
                IsIconic(hwnd) != 0
                    || windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(hwnd) == 0
            } || self
                .panels
                .iter()
                .any(|p| !p.global && p.target.hwnd == hwnd)
            {
                continue;
            }
            let Some(t) = Target::read(hwnd) else {
                continue;
            };
            if t.pid != gui_pid && !t.auto_blocked(&self.cfg) && t.supported(&self.cfg) && t.valid()
            {
                self.panel(&t, false, false)?;
            }
        }
        Ok(())
    }

    fn finish_editor(&mut self) -> Result<()> {
        if !self.editor.as_ref().is_some_and(editor::Editor::finished) {
            return Ok(());
        }
        let result = self.editor.take().unwrap().finish();
        match result {
            Ok(SettingsExit::Updating) => {
                control(WM_CLOSE, 0);
                self.quit = true;
            }
            Ok(SettingsExit::Saved) => self.reload()?,
            Ok(SettingsExit::Cancelled) => (),
            Err(e) => self.host.notify(&format!("设置窗口退出：{e:#}")),
        }
        if self.cfg.on("只保留核心后台", false) {
            self.quit = true;
        }
        Ok(())
    }
    fn store(&mut self, change: impl FnOnce(&mut Config)) -> Result<()> {
        (self.cfg, self.modified) = config::edit_settings(|| {
            let mut cfg = Config::existing()?;
            change(&mut cfg);
            cfg.save()?;
            Ok((cfg, stamp()))
        })?;
        self.stored = matches!(self.host, Host::Background(_));
        Ok(())
    }
    fn count(&mut self, key: &str) -> Result<()> {
        self.store(|cfg| cfg.set(key, &cfg.num(key, 0).saturating_add(1).to_string()))
    }
    fn remember(&self) -> Result<()> {
        let file = home().join("常驻窗口.dat");
        if self.panels.is_empty() {
            if file.exists() {
                fs::remove_file(file)?;
            }
        } else {
            let mut text = String::new();
            for p in &self.panels {
                text.push_str(&format!(
                    "{} {} {}\n",
                    p.target.hwnd as usize, p.target.pid, p.global
                ));
            }
            fs::write(file, text)?;
        }
        Ok(())
    }
    pub fn restore(&mut self) -> Result<()> {
        let data = match fs::read_to_string(home().join("常驻窗口.dat")) {
            Ok(data) => data,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        for line in data.lines() {
            let mut it = line.split_whitespace();
            let Some(hwnd) = it.next().and_then(|v| v.parse::<usize>().ok()) else {
                continue;
            };
            let Some(t) = Target::read(hwnd as HWND) else {
                continue;
            };
            if it.next().and_then(|v| v.parse::<u32>().ok()) != Some(t.pid)
                || unsafe { IsWindowVisible(t.hwnd) == 0 }
                || t.auto_blocked(&self.cfg)
            {
                continue;
            }
            let global = it.next() == Some("true");
            if !global && !t.supported(&self.cfg) {
                continue;
            }
            self.panel(&t, global, false)?;
        }
        self.remember()
    }
    fn panel(&mut self, t: &Target, global: bool, focus: bool) -> Result<()> {
        if let Some(p) = self
            .panels
            .iter_mut()
            .find(|p| p.target.hwnd == t.hwnd && p.global == global)
        {
            if focus {
                p.automatic = false;
                p.view.focus();
            }
            return Ok(());
        }
        if let Some(watch) = &self.folders {
            if self.opened.is_some() {
                watch.rescan();
            }
        } else {
            self.folders = Some(sources::Watch::start(&self.cfg, self.host.hwnd())?);
        }
        let rows = catalog(&self.cfg, &t.exe, self.opened.clone().unwrap_or_default());
        let (rows, pending) = filter_catalog(&mut self.availability, &self.cfg, rows);
        let view = Panel::new(t.hwnd, global, &self.cfg, rows)?;
        if focus {
            view.focus();
        }
        self.panels.push(Session {
            target: t.clone(),
            global,
            automatic: !focus && !global && self.cfg.on("自动弹出常驻窗口", true),
            first_scan: true,
            view,
            pending,
        });
        self.remember()
    }
    fn settings(&mut self, entry: SettingsEntry, monitor: usize) -> Result<()> {
        let Host::Desktop(_, show) = self.host else {
            return desktop::open_settings();
        };
        self.finish_editor()?;
        if let Some(editor) = &self.editor {
            editor.activate(entry, monitor);
        } else if !self.quit {
            let sync = !matches!(entry, SettingsEntry::Probe);
            self.editor = Some(editor::Editor::start(
                self.host.hwnd(),
                show,
                self.cfg.clone(),
                entry,
                monitor,
            )?);
            if sync {
                self.sync_panels()?;
            }
        }
        Ok(())
    }

    fn handle(&mut self, cmd: Command, target: Option<&Target>, global: bool) -> Result<()> {
        use Command::*;
        let target = || target.ok_or_else(|| anyhow::anyhow!("没有可用的目标窗口"));
        match cmd {
            Choose(path) if !global => {
                let picker = target()?;
                // A panel selection can itself reactivate its owner. It takes
                // precedence over any pending follow-on-return operation.
                control(crate::MANUAL_CHOICE, picker.hwnd as usize);
                self.pending_action = Some(PendingAction {
                    task: PathTask::resolve(path, self.cfg.on("不存在时新建", false))?,
                    target: Some(picker.clone()),
                    focus: unsafe { GetForegroundWindow() },
                });
            }
            Choose(path) => {
                let cmd = if self.cfg.get("全局性菜单项功能", "") == "直接打开" {
                    Open(path)
                } else {
                    Copy(path)
                };
                return self.handle(cmd, None, true);
            }
            Copy(path) => {
                desktop::copy(self.host.hwnd(), &path)?;
                self.host.notify(&format!("已复制：{path}"));
            }
            Open(path) => {
                let create = self.cfg.on("不存在时新建", false);
                self.pending_action = Some(PendingAction {
                    task: PathTask::start(move || {
                        let path = directory(path, create)?;
                        desktop::open_folder(&path)?;
                        Ok(path)
                    })?,
                    target: None,
                    focus: null_mut(),
                });
            }
            Add(path) => {
                let t = target()?;
                self.store(|c| c.add_common(&path, &t.exe))?;
                self.refresh();
            }
            Style => {
                self.store(|c| {
                    let style = crate::palette::Interface::from_name(c.get("界面风格", "现代"));
                    c.set("界面风格", style.next())
                })?;
                self.refresh();
            }
            Settings | Donate | About | Probe => {
                let entry = match cmd {
                    Donate => SettingsEntry::Donate,
                    About => SettingsEntry::About,
                    Probe => SettingsEntry::Probe,
                    _ => SettingsEntry::General,
                };
                self.settings(entry, desktop::pointer_monitor())?;
            }
            Home => desktop::open(home())?,
            Background(message) => control(message, 0),
            Reload if matches!(self.host, Host::Background(_)) => control(RELOAD, 0),
            Reload => self.reload()?,
            Suspend => {
                self.paused = !self.paused;
                control(PAUSE, self.paused as usize);
                if self.paused {
                    self.pending_action = None;
                    self.waiting_menu = None;
                    self.clear_folders();
                    self.panels.clear();
                } else {
                    self.restore()?;
                }
            }
            Quit => {
                control(WM_CLOSE, 0);
                self.quit = true;
            }
            Toggle(key) => {
                self.store(|c| c.set(key, if c.on(key, false) { "关闭" } else { "开启" }))?
            }
            ShowDefault => desktop::alert(
                default_path(&self.cfg)
                    .as_deref()
                    .unwrap_or("未设置默认路径"),
            ),
            Info => desktop::alert(&target()?.rule()),
            Block => {
                let t = target()?;
                ensure!(!t.exe.is_empty(), "读取程序名失败");
                self.store(|c| {
                    if !c.blocked(&t.exe) {
                        let list = c.get("屏蔽xiaoyao程序列表", "");
                        let value = if list.is_empty() {
                            t.exe.clone()
                        } else {
                            format!("{list},{}", t.exe)
                        };
                        c.set("屏蔽xiaoyao程序列表", &value);
                    }
                })?;
                self.panels
                    .retain(|p| !p.target.exe.eq_ignore_ascii_case(&t.exe));
                self.remember()?;
                control(RELOAD, 0);
            }
            Include | Exclude | Unlist => {
                let t = target()?;
                ensure!(
                    !t.exe.is_empty() && !t.class.is_empty(),
                    "缺少进程名或类名，无法定位当前窗口规则"
                );
                let action = match cmd {
                    Include => RuleAction::Allow,
                    Exclude => RuleAction::Block,
                    _ => RuleAction::Remove,
                };
                self.store(|c| t.edit_rule(c, action))?;
                control(RELOAD, 0);
            }
            Close => {}
        }
        Ok(())
    }
    fn auto_menu(&mut self, t: &Target) -> Result<()> {
        if !t.valid() || unsafe { GetForegroundWindow() } != t.hwnd {
            rearm(t.hwnd, 0);
            return Ok(());
        }
        let opened = match &self.opened {
            Some(entries) => entries.clone(),
            None if self.folders.is_some() => {
                self.deferred_menu = Some(t.clone());
                return Ok(());
            }
            None => unique(sources::opened(&self.cfg).into_iter().map(Entry::plain)),
        };
        self.show_menu(t, false, true, opened)
    }

    fn show_menu(
        &mut self,
        t: &Target,
        global: bool,
        automatic: bool,
        opened: Vec<Entry>,
    ) -> Result<()> {
        let groups = catalog(&self.cfg, &t.exe, opened);
        let (visible, pending) = filter_catalog(&mut self.availability, &self.cfg, groups);
        if let Some(groups) = pending {
            self.waiting_menu = Some(WaitingMenu {
                target: t.clone(),
                global,
                automatic,
                groups,
                started: Instant::now(),
            });
            return Ok(());
        }
        self.display_menu(t, global, automatic, &visible)
    }
    fn display_menu(
        &mut self,
        t: &Target,
        global: bool,
        automatic: bool,
        groups: &Groups,
    ) -> Result<()> {
        if !t.valid() || unsafe { GetForegroundWindow() } != t.hwnd {
            if automatic {
                rearm(t.hwnd, 0);
            }
            return Ok(());
        }
        if automatic {
            self.count("自动弹出菜单计数")?;
        }
        let cmd = menu::paths(self.host.hwnd(), &self.cfg, t, global, groups);
        if t.valid() {
            unsafe {
                SetForegroundWindow(t.hwnd);
            }
        }
        self.handle(cmd, Some(t), global)
    }
    pub fn event(&mut self, id: usize, hwnd: HWND) -> Result<()> {
        if self.paused {
            return Ok(());
        }
        let Some(t) = Target::read(hwnd) else {
            return Ok(());
        };
        let automatic = matches!(id, 0 | AUTO_PANEL);
        if self.cfg.blocked(&t.exe) || (automatic && t.auto_blocked(&self.cfg)) {
            return Ok(());
        }
        if !automatic {
            self.count("手动弹出计数")?;
        }
        match id {
            AUTO_PANEL if self.cfg.on("自动弹出常驻窗口", true) => {
                if !t.valid() || unsafe { GetForegroundWindow() } != hwnd {
                    rearm(hwnd, AUTO_PANEL);
                    return Ok(());
                }
                self.panel(&t, false, false)?;
                self.count("自动弹出常驻窗口次数")?;
            }
            0 if self.cfg.on("自动弹出菜单", false) => self.auto_menu(&t)?,
            1 | 4 => {
                self.deferred_menu = None;
                self.show_menu(
                    &t,
                    id == 4,
                    false,
                    unique(sources::opened(&self.cfg).into_iter().map(Entry::plain)),
                )?;
            }
            3 | 5 => self.panel(&t, id == 5, true)?,
            _ => {}
        }
        Ok(())
    }
    fn action(&mut self, i: usize, action: Action) -> Result<()> {
        let p = &self.panels[i];
        let t = p.target.clone();
        let global = p.global;
        let cmd = match action {
            Action::Close | Action::Failed(_) => {
                self.panels.swap_remove(i);
                if let Action::Failed(reason) = action {
                    if self
                        .pending_action
                        .as_ref()
                        .and_then(|a| a.target.as_ref())
                        .is_some_and(|target| target.hwnd == t.hwnd)
                    {
                        self.pending_action = None;
                    }
                    self.remember()?;
                    anyhow::bail!(reason);
                }
                return self.remember();
            }
            Action::Search(q) => {
                if !q.is_empty() && self.cfg.on("启用ev进行搜索", true) {
                    self.search.get_or_insert_with(Search::new).send.send((
                        p.view.hwnd() as usize,
                        q,
                        self.cfg.clone(),
                    ))?;
                }
                return Ok(());
            }
            Action::Refresh => {
                self.refresh();
                return Ok(());
            }
            Action::Execute(path) => Command::Choose(path),
            Action::Copy(path) => Command::Copy(path),
            Action::Open(path) => Command::Open(path),
            Action::Paste(path) => {
                desktop::copy(self.host.hwnd(), &path)?;
                return desktop::paste(&t);
            }
            Action::Create(source) => {
                self.pending_action = None;
                let name = source.name(&self.cfg);
                let Some(entry) =
                    item_editor::edit(p.view.hwnd(), &name, None, source != Source::History)?
                else {
                    return Ok(());
                };
                if matches!(source, Source::Live(_)) {
                    ensure!(
                        !p.view.contains_live(source, &entry.path),
                        "本分组已包含该路径"
                    );
                }
                let cfg = config::edit_settings(|| {
                    let mut cfg = Config::existing()?;
                    source.add(&mut cfg, &t.exe, &entry)?;
                    Ok(cfg)
                })?;
                self.items_changed(cfg, &format!("已增加到「{name}」"));
                return Ok(());
            }
            Action::Manage(item, change) => {
                self.pending_action = None;
                let edited = if matches!(change, Change::Edit) {
                    let original = item.editable(&self.cfg, &t.exe)?;
                    let Some(value) = item_editor::edit(
                        p.view.hwnd(),
                        &item.source.name(&self.cfg),
                        Some(&original),
                        item.source != Source::History,
                    )?
                    else {
                        return Ok(());
                    };
                    if value == original {
                        return Ok(());
                    }
                    if matches!(item.source, Source::Live(_))
                        && config::identity(&value.path) != config::identity(&original.path)
                    {
                        ensure!(
                            !p.view.contains_live(item.source, &value.path),
                            "本分组已包含该路径"
                        );
                    }
                    Some(value)
                } else {
                    None
                };
                let cfg = config::edit_settings(|| {
                    let mut cfg = Config::existing()?;
                    item.commit(&mut cfg, &t.exe, change, edited.as_ref())?;
                    Ok(cfg)
                })?;
                let feedback = match change {
                    Change::Copy(slot) => {
                        format!("已复制到「{}」", Source::Favorite(slot).name(&self.cfg))
                    }
                    Change::Move(slot) => {
                        format!("已移动到「{}」", Source::Favorite(slot).name(&self.cfg))
                    }
                    Change::Remove => format!("已从「{}」移除", item.source.name(&self.cfg)),
                    Change::Edit => "路径条目已更新".into(),
                };
                self.items_changed(cfg, &feedback);
                return Ok(());
            }
            Action::Default(path) => {
                self.store(|c| {
                    c.set("默认路径", &path);
                    c.set("历史路径设为默认路径", "关闭");
                })?;
                self.host.notify("已设为默认路径");
                return Ok(());
            }
            Action::Block => Command::Block,
            Action::Include => Command::Include,
            Action::Exclude => Command::Exclude,
            Action::Settings => Command::Settings,
            Action::More => menu::more(p.view.hwnd(), &self.cfg, !global, None),
            Action::HoverMore => p.view.hover_more(&self.cfg),
        };
        self.handle(cmd, Some(&t), global)
    }
    fn items_changed(&mut self, cfg: Config, feedback: &str) {
        self.cfg = cfg;
        self.modified = stamp();
        self.stored = matches!(self.host, Host::Background(_));
        self.refresh();
        crate::notice::show(feedback, false);
    }
    fn poll_paths(&mut self) -> Result<()> {
        if let Some(action) = &self.pending_action {
            let focus = unsafe { GetForegroundWindow() };
            if action
                .target
                .as_ref()
                .is_some_and(|t| !t.valid() || (focus != t.hwnd && focus != action.focus))
            {
                self.pending_action = None;
            } else if let Some(result) = action.task.poll() {
                let action = self.pending_action.take().unwrap();
                let folder = result.map_err(|e| {
                    if let Some(target) = &action.target {
                        crate::dialog::resolution_failed(target, &e);
                    }
                    anyhow::anyhow!(
                        "{}：{e:#}",
                        if action.target.is_some() {
                            "手动跳转失败"
                        } else {
                            "打开目录失败"
                        }
                    )
                })?;
                if let Some(t) = action.target {
                    jump(&t, &folder, &self.cfg)?;
                }
            }
        }
        let Some(cache) = &mut self.availability else {
            return Ok(());
        };
        let changed = cache.drain();
        if changed {
            for p in &mut self.panels {
                if let Some(groups) = &p.pending {
                    let (visible, pending) = cache.filtered(groups);
                    p.view.update(&self.cfg, visible);
                    if !pending {
                        p.pending = None;
                    }
                }
            }
        }
        if let Some(menu) = &self.waiting_menu {
            let expired = menu.started.elapsed() >= Duration::from_millis(300);
            if changed || expired {
                let (visible, pending) = cache.filtered(&menu.groups);
                if !pending || expired {
                    let menu = self.waiting_menu.take().unwrap();
                    self.display_menu(&menu.target, menu.global, menu.automatic, &visible)?;
                }
            }
        }
        Ok(())
    }

    // A one-shot timer is armed only while dragging. Incoming Windows
    // messages wake the loop immediately instead of waiting out a sleep.
    fn wait_for_drag(&self) {
        unsafe {
            let timer = self.drag_timer.get_or_init(|| {
                let handle = CreateWaitableTimerExW(
                    std::ptr::null(),
                    std::ptr::null(),
                    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                    TIMER_ALL_ACCESS,
                );
                (!handle.is_null()).then(|| OwnedHandle::from_raw_handle(handle))
            });
            if let Some(timer) = timer {
                let handle = timer.as_raw_handle();
                let due = -10_000i64; // 1 ms, in 100 ns units
                if SetWaitableTimer(handle, &due, 0, None, std::ptr::null(), 0) != 0
                    && MsgWaitForMultipleObjectsEx(1, &handle, 16, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
                        != WAIT_FAILED
                {
                    return;
                }
            }
        }
        // High-resolution waitable timers require Windows 10 1803 or later.
        std::thread::sleep(Duration::from_millis(1));
    }

    pub fn tick(&mut self) -> Result<()> {
        if self.editor.is_some() {
            self.finish_editor()?;
        }
        if self.quit {
            return Ok(());
        }
        if matches!(self.host, Host::Desktop(..))
            && self.poll.elapsed() >= Duration::from_millis(750)
        {
            self.poll = Instant::now();
            let modified = stamp();
            if modified.is_some() && modified != self.modified {
                self.modified = modified;
                self.reload()?;
            }
        }
        if self.paused {
            return Ok(());
        }
        self.poll_paths()?;
        if self.panels.is_empty() {
            self.clear_folders();
        } else {
            self.folders_ready();
        }
        for SearchResponse {
            id,
            query,
            cfg,
            rows,
            status,
            elapsed,
        } in self.search.iter().flat_map(|search| search.recv.try_iter())
        {
            if !sources::everything::same_settings(&cfg, &self.cfg) {
                continue;
            }
            if let Some(p) = self
                .panels
                .iter_mut()
                .find(|p| p.view.hwnd() as usize == id)
            {
                p.view.results(&query, rows, status, elapsed);
            }
        }
        for i in (0..self.panels.len()).rev() {
            if let Some(action) = self.panels[i].view.tick() {
                self.action(i, action)?;
                break;
            }
        }
        Ok(())
    }
    fn message(&mut self, msg: &MSG) -> Result<()> {
        let Host::Desktop(desk, _) = &mut self.host else {
            unreachable!()
        };
        if msg.hwnd == desk.hwnd {
            match msg.message {
                WM_TIMER => return self.tick(),
                FOLDERS_READY => {
                    self.folders_ready();
                    return Ok(());
                }
                editor::APPLIED => return self.reload(),
                EVENT => return self.event(msg.wParam, msg.lParam as HWND),
                FAILED => {
                    desk.notify(&fs::read_to_string(home().join("核心错误.log"))?);
                    return Ok(());
                }
                desktop::SETTINGS => return self.handle(Command::Settings, None, true),
                desktop::UPDATE => match msg.lParam as u32 {
                    WM_RBUTTONUP => {
                        let command = menu::tray(desk.hwnd, self.paused);
                        return match command {
                            Command::Settings => self.settings(SettingsEntry::General, msg.wParam),
                            Command::Donate => self.settings(SettingsEntry::Donate, msg.wParam),
                            Command::About => self.settings(SettingsEntry::About, msg.wParam),
                            Command::Probe => self.settings(SettingsEntry::Probe, msg.wParam),
                            _ => self.handle(command, None, true),
                        };
                    }
                    WM_LBUTTONDBLCLK => return self.settings(SettingsEntry::General, msg.wParam),
                    _ => return Ok(()),
                },
                m if m == desk.taskbar => {
                    desk.tray(false);
                    desk.tray(
                        !self.cfg.on("只保留核心后台", false)
                            && !self.cfg.on("隐藏软件托盘图标", false),
                    );
                    return Ok(());
                }
                _ => {}
            }
        }
        self.dispatch(msg);
        Ok(())
    }

    pub fn dispatch(&mut self, msg: &MSG) {
        if !self.panels.iter_mut().any(|p| p.view.message(msg)) {
            unsafe {
                TranslateMessage(msg);
                DispatchMessageW(msg);
            }
        }
    }

    fn run(&mut self) -> Result<()> {
        connect()?;
        let only = self.cfg.on("只保留核心后台", false);
        if !only {
            let Host::Desktop(desk, _) = &mut self.host else {
                unreachable!()
            };
            desk.tray(!self.cfg.on("隐藏软件托盘图标", false));
            if let Err(e) = desktop::startup(&self.cfg) {
                desk.notify(&e.to_string());
            }
            self.restore()?;
        }
        if only || env::args().nth(1).as_deref() == Some("--settings") {
            self.handle(Command::Settings, None, true)?;
        }
        let mut msg = unsafe { zeroed() };
        while !self.quit && next_message(Some(self), &mut msg)? {
            if let Err(e) = self.message(&msg) {
                self.host.notify(&format!("{e:#}"));
            }
        }
        Ok(())
    }
}

pub fn run_desktop(cfg: Config, show: ShowSettings) -> Result<()> {
    let Some(desk) = Desktop::create()? else {
        return Ok(());
    };
    PopupHost::new(Host::Desktop(Box::new(desk), show), cfg).run()
}

// Only sample while a picker is being dragged. A core without a visible
// panel stays on its normal blocking message loop.
pub fn next_message(host: Option<&PopupHost>, msg: &mut MSG) -> Result<bool> {
    if let Some(host) = host {
        loop {
            let mut dragging = false;
            for panel in &host.panels {
                dragging |= panel.view.sample_drag();
            }
            if !dragging {
                break;
            }
            if unsafe { PeekMessageW(msg, null_mut(), 0, 0, PM_REMOVE) } == 0 {
                host.wait_for_drag();
                continue;
            }
            // In core-only mode the 50 ms monitor timer shares this thread
            // with the picker. Defer file, rule and search work, not input.
            if msg.hwnd == host.host.hwnd()
                && msg.message == WM_TIMER
                && msg.wParam == 1
                && host.panels.iter().any(|p| p.view.still_dragging())
            {
                continue;
            }
            return Ok(msg.message != WM_QUIT);
        }
    }
    match unsafe { GetMessageW(msg, null_mut(), 0, 0) } {
        -1 => Err(std::io::Error::last_os_error().into()),
        n => Ok(n != 0),
    }
}
