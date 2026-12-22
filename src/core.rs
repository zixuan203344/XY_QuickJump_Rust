#![windows_subsystem = "windows"]

use anyhow::{ensure, Result};
use std::{
    cell::Cell,
    collections::HashMap,
    env, fs,
    io::Write,
    mem::zeroed,
    panic::{catch_unwind, AssertUnwindSafe},
    ptr::{null, null_mut},
    task::Poll,
    time::{Duration, Instant, SystemTime},
};
use windows_sys::Win32::{
    Foundation::*,
    System::{
        LibraryLoader::GetModuleHandleW,
        Ole::{OleInitialize, OleUninitialize},
        Recovery::{
            RegisterApplicationRestart, UnregisterApplicationRestart, RESTART_NO_PATCH,
            RESTART_NO_REBOOT,
        },
        Threading::CreateMutexW,
    },
    UI::{
        Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK},
        HiDpi::*,
        Input::KeyboardAndMouse::*,
        WindowsAndMessaging::*,
    },
};
use xyjump::{
    config::{hotkey, Config},
    path_task::PathTask,
    popup::PopupHost,
    target::Target,
    *,
};

// Keep lifecycle evidence separate from the last error consumed by the GUI.
// No paths, window titles or search text belong in the lifecycle log.
fn lifecycle(event: &str) {
    let path = home().join("核心运行.log");
    let rotate = fs::metadata(&path).is_ok_and(|m| m.len() >= 64 * 1024);
    if let Ok(mut file) = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(!rotate)
        .truncate(rotate)
        .open(path)
    {
        let _ = writeln!(
            file,
            "{} v{} PID={} {event}",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
            env!("CARGO_PKG_VERSION"),
            std::process::id()
        );
    }
}

const CHECK_FOREGROUND: u32 = WM_APP + 25;

// Out-of-context hooks run on this thread, including during nested message
// loops. Never inspect the picker or re-enter the monitor from a callback.
thread_local! {
    static WAKE_TARGET: Cell<HWND> = const { Cell::new(null_mut()) };
}

unsafe extern "system" fn wake_monitor(
    _: HWINEVENTHOOK,
    _: u32,
    _: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    // An empty slot coalesces both events until the monitor runs again.
    let hwnd = WAKE_TARGET.take();
    if !hwnd.is_null() && PostMessageW(hwnd, CHECK_FOREGROUND, 0, 0) == 0 {
        WAKE_TARGET.set(hwnd);
    }
}

#[derive(Default, PartialEq)]
enum AutoPopup {
    #[default]
    Pending,
    Sent,
    Suppressed,
}

impl AutoPopup {
    fn request(&mut self, enabled: bool) -> bool {
        if *self != Self::Pending {
            return false;
        }
        *self = if enabled {
            Self::Sent
        } else {
            Self::Suppressed
        };
        enabled
    }

    fn rearm(&mut self) {
        if *self == Self::Sent {
            *self = Self::Pending;
        }
    }
}

// Opening the panel/menu is a once-per-picker action. Following a new
// manager visit is independent, and must never re-open a dismissed panel.
#[derive(Default)]
struct Picker {
    pid: u32,
    visit: Option<Instant>,
    directory: Option<String>,
    panel: AutoPopup,
    menu: AutoPopup,
    finished: bool,
}

impl Picker {
    fn navigation_due(&self, visit: Option<Instant>, follow: bool) -> bool {
        !self.finished || (follow && visit.is_some() && visit != self.visit)
    }

    fn finish(&mut self, visit: Option<Instant>, directory: Option<String>) {
        self.finished = true;
        self.visit = visit;
        if directory.is_some() {
            self.directory = directory;
        }
    }

    fn suppress(&mut self, visit: Option<Instant>) {
        self.panel = AutoPopup::Suppressed;
        self.menu = AutoPopup::Suppressed;
        self.finish(visit, None);
    }

    fn rearm(&mut self, event: usize) {
        match event {
            popup::AUTO_PANEL => self.panel.rearm(),
            0 => self.menu.rearm(),
            _ => {}
        }
    }

    fn same_folder(&self, path: &str) -> bool {
        self.directory
            .as_ref()
            .is_some_and(|old| *old == config::identity(path))
    }
}

struct Monitor {
    hwnd: HWND,
    gui: HWND,
    popup: Option<PopupHost>,
    take_over: bool,
    keys: Vec<i32>,
    cfg: Config,
    modified: Option<SystemTime>,
    active: Option<Target>,
    foreground: HWND,
    local: bool,
    paused: bool,
    user_paused: bool,
    update: Option<update::Task>,
    update_status: &'static str,
    seen: HashMap<HWND, Picker>,
    recent: Option<sources::RecentManager>,
    manual: Option<sources::Lookup>,
    pending: Option<(bool, PathTask)>,
    auto_excluded: bool,
    since: Instant,
    checked: Instant,
    poll: Instant,
}
impl Monitor {
    fn new(hwnd: HWND, cfg: Config) -> Self {
        let now = Instant::now();
        Self {
            hwnd,
            gui: window(&GUI_CLASS),
            popup: None,
            take_over: cfg.on("只保留核心后台", false),
            recent: cfg
                .on("自动跳转到文件管理器路径", false)
                .then(Default::default),
            manual: None,
            keys: vec![],
            cfg,
            modified: stamp(),
            active: None,
            foreground: null_mut(),
            local: false,
            paused: false,
            user_paused: false,
            update: None,
            update_status: "",
            seen: HashMap::new(),
            pending: None,
            auto_excluded: false,
            since: now,
            checked: now,
            poll: now,
        }
    }
    fn unbind(&mut self) {
        for key in self.keys.drain(..) {
            unsafe {
                UnregisterHotKey(self.hwnd, key);
            }
        }
    }
    fn reset(&mut self) {
        self.unbind();
        self.active = None;
        self.manual = None;
        self.pending = None;
        self.auto_excluded = false;
        self.foreground = null_mut();
        self.local = false;
    }
    fn sync_manager_mode(&mut self) {
        let enabled = self.cfg.on("自动跳转到文件管理器路径", false);
        if enabled != self.recent.is_some() {
            self.recent = enabled.then(Default::default);
            self.reset();
        }
    }
    fn reload(&mut self) -> Result<()> {
        let was_background = self.background();
        self.cfg = Config::load()?;
        self.sync_manager_mode();
        self.modified = stamp();
        self.gui = window(&GUI_CLASS);
        if !self.background() {
            // The desktop controller restores open panels from 常驻窗口.dat.
            self.popup = None;
            self.take_over = false;
            if !self.gui.is_null() {
                self.user_paused = false;
            }
        } else if !was_background {
            // Settings may stay open in the GUI after Apply. Only the selected
            // host owns panels; switching hosts must not repeat navigation.
            self.take_over = true;
        } else if let Some(popup) = &mut self.popup {
            popup.apply_config(&self.cfg, self.modified)?;
        }
        self.reset();
        Ok(())
    }
    fn background(&self) -> bool {
        self.cfg.on("只保留核心后台", false)
    }
    fn popup(&mut self) -> &mut PopupHost {
        self.popup
            .get_or_insert_with(|| PopupHost::background(self.hwnd, self.cfg.clone()))
    }

    fn finish_dispatch(&mut self) {
        let mut saved = false;
        if let Some(popup) = &mut self.popup {
            if let Some((cfg, modified)) = popup.take_saved() {
                self.cfg.clone_from(cfg);
                self.modified = modified;
                saved = true;
            }
            if popup.idle() {
                self.popup = None;
            }
        }
        if saved {
            self.sync_manager_mode();
        }
    }

    fn set_paused(&mut self, pause: bool) -> Result<()> {
        ensure!(
            self.background() || self.gui.is_null() || (self.user_paused && !pause),
            "请通过托盘菜单停用或恢复快速跳转"
        );
        if self.user_paused != pause {
            self.user_paused = pause;
            self.reset();
            // Dropping the live surface releases its hover hotkey as well.
            // Its saved window list is retained for resumption.
            self.popup = None;
            self.take_over = !pause && self.background();
        }
        notice::show(
            if pause {
                "快速跳转已暂停。再次运行核心程序可恢复。"
            } else {
                "快速跳转已恢复。"
            },
            false,
        );
        Ok(())
    }

    fn start_update(&mut self, install: bool) -> Result<()> {
        ensure!(self.update.is_none(), "更新任务正在进行中");
        let task = update::Task::start(install)?;
        self.update_status = task.status();
        notice::show(self.update_status, false);
        self.update = Some(task);
        Ok(())
    }

    // Only a successful handoff authorizes the update helper to replace us.
    fn poll_update(&mut self) -> Result<bool> {
        let Some(task) = &self.update else {
            return Ok(false);
        };
        if !task.finished() {
            let status = task.status();
            if status != self.update_status {
                self.update_status = status;
                notice::show(status, false);
            }
            return Ok(false);
        }
        match self.update.take().unwrap().finish()? {
            update::Outcome::Message(text) => notice::show(&text, false),
            update::Outcome::Ready(package) => {
                package.launch()?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn bind(&mut self) {
        self.unbind();
        let keys = if self.local {
            &[
                (1, "热键"),
                (2, "一键跳转热键"),
                (3, "常驻搜索窗口呼出热键"),
            ][..]
        } else {
            &[(4, "菜单全局热键"), (5, "常驻窗口全局热键")][..]
        };
        for &(id, key) in keys {
            if id != 2 && self.gui.is_null() && !self.background() {
                continue;
            }
            if let Some((mods, vk)) = hotkey(self.cfg.get(key, "")) {
                if unsafe { RegisterHotKey(self.hwnd, id, mods | MOD_NOREPEAT, vk) } != 0 {
                    self.keys.push(id);
                } else {
                    self.error(&format!(
                        "{key} {} 注册失败，请检查冲突",
                        self.cfg.get(key, "")
                    ));
                }
            }
        }
    }
    fn send(&mut self, id: usize, hwnd: HWND) -> Result<()> {
        if self.background() || (id == 2 && self.gui.is_null()) {
            // The same manual counter is used in both modes. Event 2 never
            // opens a window and the idle host is released after dispatch.
            self.popup().event(id, hwnd)?;
        } else if !self.gui.is_null() {
            unsafe {
                let mut pid = 0;
                GetWindowThreadProcessId(self.gui, &mut pid);
                if pid != 0 {
                    AllowSetForegroundWindow(pid);
                    ensure!(
                        PostMessageW(self.gui, EVENT, id, hwnd as isize) != 0,
                        "发送跳转窗口请求失败"
                    );
                }
            }
        }
        Ok(())
    }
    fn error(&self, why: &str) {
        let _ = fs::write(home().join("核心错误.log"), why);
        if self.background()
            || self.gui.is_null()
            || unsafe { PostMessageW(self.gui, FAILED, 0, 0) == 0 }
        {
            notice::show(why, true);
        }
    }
    fn picker(&mut self, hwnd: HWND, pid: u32) -> &mut Picker {
        let picker = self.seen.entry(hwnd).or_default();
        if picker.pid != pid {
            *picker = Picker {
                pid,
                ..Default::default()
            };
        }
        picker
    }
    fn manual_choice(&mut self, hwnd: HWND, pid: u32) {
        let visit = self.recent.as_ref().and_then(sources::RecentManager::visit);
        self.picker(hwnd, pid).suppress(visit);
        if self.foreground == hwnd {
            self.pending.take_if(|(automatic, _)| *automatic);
        }
    }
    fn hotkey(&mut self, id: usize) -> Result<()> {
        let Some(t) = &self.active else { return Ok(()) };
        if self.paused
            || self.user_paused
            || unsafe { GetForegroundWindow() } != t.hwnd
            || self.local != (id <= 3)
            || !t.valid()
        {
            return Ok(());
        }
        // Opening a panel or menu manually can precede the automatic delay.
        // Do not navigate a second time when focus returns to the picker.
        let hwnd = t.hwnd;
        if self.local {
            self.manual_choice(hwnd, t.pid);
        }
        if id == 2 {
            self.pending = None;
            self.manual = Some(sources::Lookup::opened(&self.cfg)?);
            return Ok(());
        }
        self.send(id, hwnd)
    }
    fn restore_panels(&mut self) -> Result<()> {
        if self.take_over {
            self.take_over = false;
            self.popup().restore()?;
            let visit = self.recent.as_ref().and_then(sources::RecentManager::visit);
            for (hwnd, pid) in self.popup.as_ref().unwrap().restored_targets() {
                // Preserve unfinished navigation when switching hosts after
                // the panel appeared, but never replay a restored session.
                self.seen.entry(hwnd).or_insert_with(|| {
                    let mut picker = Picker {
                        pid,
                        ..Default::default()
                    };
                    picker.suppress(visit);
                    picker
                });
            }
        }
        Ok(())
    }

    // The background host can have posted a selection during this very
    // tick. Let the pump consume it before starting or committing a jump.
    fn choice_queued(&self) -> bool {
        unsafe {
            let mut msg = zeroed();
            PeekMessageW(
                &mut msg,
                self.hwnd,
                MANUAL_CHOICE,
                MANUAL_CHOICE,
                PM_NOREMOVE,
            ) != 0
        }
    }

    fn tick(&mut self) -> Result<()> {
        if !self.gui.is_null() && unsafe { IsWindow(self.gui) } == 0 {
            self.gui = null_mut();
            self.paused = false;
            self.reset();
        }
        if self.poll.elapsed() >= Duration::from_millis(600) {
            self.poll = Instant::now();
            self.seen.retain(|&hwnd, _| unsafe { IsWindow(hwnd) != 0 });
            let gui = window(&GUI_CLASS);
            if self.gui != gui {
                self.gui = gui;
                self.paused = false;
                self.reset();
            }
            let modified = stamp();
            if modified.is_some() && modified != self.modified {
                self.modified = modified;
                self.reload()?;
            }
        }
        if self.paused || self.user_paused {
            return Ok(());
        }
        self.restore_panels()?;
        if let Some(popup) = &mut self.popup {
            popup.tick()?;
        }
        // The shell can own foreground for seconds before it actually shows
        // the picker. Start detection and the user's delay at visibility, not
        // while its controls are still being constructed.
        let hwnd = unsafe {
            let foreground = GetForegroundWindow();
            if IsWindowVisible(foreground) != 0 {
                foreground
            } else {
                null_mut()
            }
        };
        let changed = self.foreground != hwnd;
        if changed {
            self.reset();
            self.foreground = hwnd;
            self.since = Instant::now();
            let mut gui_pid = 0;
            if !self.gui.is_null() {
                unsafe {
                    GetWindowThreadProcessId(self.gui, &mut gui_pid);
                }
            }
            let target = Target::read(hwnd);
            if let Some(recent) = &mut self.recent {
                recent.foreground(target.as_ref());
            }
            self.active = target.filter(|t| t.pid != gui_pid && !self.cfg.blocked(&t.exe));
        }
        if let Some(recent) = &mut self.recent {
            recent.tick();
        }
        let Some(t) = self.active.as_ref() else {
            return Ok(());
        };
        // Give newly opening dialogs every wake/timer tick while their
        // controls appear, then back off. Never speed up the idle timer.
        let age = self.since.elapsed();
        if changed
            || (!self.local
                && age < Duration::from_secs(2)
                && (age < Duration::from_millis(250)
                    || self.checked.elapsed() >= Duration::from_millis(150)))
        {
            self.checked = Instant::now();
            let local = t.supported(&self.cfg);
            if changed || self.local != local {
                self.local = local;
                self.auto_excluded = local && t.auto_blocked(&self.cfg);
                self.bind();
            }
        }
        let t = self.active.as_ref().unwrap();
        if let Some(lookup) = &self.manual {
            let Poll::Ready(path) = lookup.poll() else {
                return Ok(());
            };
            self.manual = None;
            if !t.valid() || unsafe { GetForegroundWindow() } != hwnd {
                return Ok(());
            }
            let path = path.ok_or_else(|| anyhow::anyhow!("没有检测到打开的文件夹"))?;
            self.pending = Some((
                false,
                PathTask::resolve(path, self.cfg.on("不存在时新建", false))?,
            ));
            return Ok(());
        }
        if let Some((automatic, task)) = &self.pending {
            if *automatic && self.choice_queued() {
                return Ok(());
            }
            let Some(result) = task.poll() else {
                return Ok(());
            };
            let automatic = *automatic;
            self.pending = None;
            if !t.valid() || unsafe { GetForegroundWindow() } != hwnd {
                return Ok(());
            }
            let directory = if automatic && self.recent.is_some() {
                result
                    .as_ref()
                    .ok()
                    .map(|folder| config::identity(folder.original()))
            } else {
                None
            };
            let result = result
                .inspect_err(|e| dialog::resolution_failed(t, e))
                .and_then(|path| jump(t, &path, &self.cfg));
            if !automatic {
                result.map_err(|e| anyhow::anyhow!("一键跳转失败：{e:#}"))?;
                return self.send(2, hwnd);
            }
            if let Err(e) = result {
                self.error(&format!("自动跳转失败：{e:#}"));
                return self.finish_auto(hwnd, t.pid, None);
            }
            return self.finish_auto(hwnd, t.pid, directory);
        }
        if !self.local || self.auto_excluded {
            return Ok(());
        }
        let visit = self.recent.as_ref().and_then(sources::RecentManager::visit);
        let previous = self.seen.get(&hwnd).filter(|s| s.pid == t.pid);
        let navigate =
            previous.is_none_or(|s| s.navigation_due(visit, self.cfg.on("自动跳转目录", true)));
        let has_host = !self.gui.is_null() || self.background();
        if !navigate
            && (!has_host
                || previous
                    .is_some_and(|s| s.panel != AutoPopup::Pending && s.menu != AutoPopup::Pending))
        {
            return Ok(());
        }
        if self.since.elapsed()
            < Duration::from_millis(self.cfg.num("延迟自动弹出时间", 0).clamp(0, 60000) as u64)
            || self.choice_queued()
            || !t.valid()
            || unsafe { GetForegroundWindow() } != hwnd
        {
            return Ok(());
        }

        // The non-activating panel doesn't need keyboard focus, a manager
        // result or a resolved directory. A menu must wait for navigation.
        let pid = t.pid;
        let panel = self.cfg.on("自动弹出常驻窗口", true);
        let picker = self.picker(hwnd, pid);
        if has_host && picker.panel.request(panel) {
            self.send(popup::AUTO_PANEL, hwnd)?;
        }
        if !navigate {
            return self.finish_auto(hwnd, pid, None);
        }
        let t = self.active.as_ref().unwrap();
        let path = if let Some(recent) = &mut self.recent {
            if t.class == "#32770" && !dialog::ready_to_follow(hwnd) {
                return Ok(());
            }
            match recent.automatic(&self.cfg) {
                Ok(Poll::Pending) => return Ok(()),
                Ok(Poll::Ready(path)) => path,
                Err(e) => {
                    self.error(&format!("自动跳转失败：{e:#}"));
                    None
                }
            }
        } else {
            auto_path(&self.cfg, &[])
        };
        if !t.valid() || unsafe { GetForegroundWindow() } != hwnd {
            return Ok(());
        }
        if let Some(path) = path {
            if self.seen[&hwnd].same_folder(&path) {
                return self.finish_auto(hwnd, t.pid, None);
            }
            // A remembered folder can disappear; it is never a creation request.
            let create = self.recent.is_none() && self.cfg.on("不存在时新建", false);
            match PathTask::resolve(path, create) {
                Ok(task) => {
                    self.pending = Some((true, task));
                    return Ok(());
                }
                Err(e) => self.error(&e.to_string()),
            }
        }
        self.finish_auto(hwnd, t.pid, None)
    }

    fn finish_auto(&mut self, hwnd: HWND, pid: u32, directory: Option<String>) -> Result<()> {
        // A focus change during source discovery, metadata or navigation must
        // not consume a window's one automatic action.
        if unsafe { GetForegroundWindow() } != hwnd {
            return Ok(());
        }
        let visit = self.recent.as_ref().and_then(sources::RecentManager::visit);
        let menu = self.cfg.on("自动弹出菜单", false);
        let has_host = !self.gui.is_null() || self.background();
        let picker = self.picker(hwnd, pid);
        picker.finish(visit, directory);
        if has_host && picker.menu.request(menu) {
            self.send(0, hwnd)?;
        }
        Ok(())
    }
    fn run(&mut self) -> Result<&'static str> {
        let mut last_failure: Option<Instant> = None;
        loop {
            // A panic outside a native callback must not replay a partially
            // completed jump. Discard the affected session and wait for focus
            // to move before running automatic actions again.
            let failure = catch_unwind(AssertUnwindSafe(|| self.pump()));
            let repeated = last_failure.is_some_and(|at| at.elapsed() < Duration::from_secs(10));
            let reason = match failure {
                Ok(Ok(reason)) => return Ok(reason),
                Ok(Err(e)) if repeated => return Err(e.context("无法恢复核心消息循环")),
                Ok(Err(e)) => format!("读取窗口消息失败：{e:#}"),
                Err(payload) => {
                    let detail = payload
                        .downcast_ref::<String>()
                        .map(String::as_str)
                        .or_else(|| payload.downcast_ref::<&str>().copied())
                        .unwrap_or("未知异常");
                    format!("窗口处理异常：{detail}")
                }
            };
            last_failure = Some(Instant::now());
            self.reset();
            self.popup = None;
            self.take_over = false;
            self.foreground = unsafe { GetForegroundWindow() };
            if repeated {
                lifecycle("连续异常，暂停自动操作");
                self.user_paused = true;
                self.error(&format!(
                    "核心连续异常，已暂停自动操作。请执行 XYJumpCore.exe --resume 恢复。{reason}"
                ));
            } else {
                lifecycle("窗口处理发生异常，恢复监视");
                self.error(&format!("核心已恢复监视，已取消本次操作。{reason}"));
            }
        }
    }

    fn pump(&mut self) -> Result<&'static str> {
        unsafe {
            let mut msg = zeroed();
            loop {
                if !popup::next_message(self.popup.as_ref(), &mut msg)? {
                    // A nested shell component can post WM_QUIT to our thread.
                    // Explicit stop and updates have their own exit paths below.
                    if IsWindow(self.hwnd) == 0 {
                        return Ok("监视窗口已销毁");
                    }
                    lifecycle("收到意外 WM_QUIT，继续运行");
                    self.error("收到意外的 WM_QUIT，核心仍在运行。");
                    continue;
                }
                // Panel Return hotkeys, WM_CLOSE and edit messages must not
                // be mistaken for commands addressed to the hidden monitor.
                if msg.hwnd != self.hwnd {
                    if let Some(popup) = &mut self.popup {
                        popup.dispatch(&msg);
                    } else {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    continue;
                }
                // A modal loop may have swallowed a wake. The ordinary
                // 50 ms tick also releases the coalescing latch.
                if matches!(msg.message, CHECK_FOREGROUND | WM_TIMER) {
                    WAKE_TARGET.set(self.hwnd);
                }
                let result = match msg.message {
                    CHECK_FOREGROUND => self.tick(),
                    popup::FOLDERS_READY => {
                        if let Some(host) = &mut self.popup {
                            host.folders_ready();
                        }
                        Ok(())
                    }
                    WM_TIMER => match self.poll_update() {
                        Ok(true) => return Ok("已交接更新助手"),
                        Ok(false) => self.tick(),
                        Err(e) => Err(e),
                    },
                    WM_HOTKEY => self.hotkey(msg.wParam),
                    PAUSE => {
                        self.paused = msg.wParam != 0;
                        self.reset();
                        Ok(())
                    }
                    RELOAD => self.reload(),
                    SYNC_PANELS if self.background() && !self.paused && !self.user_paused => self
                        .restore_panels()
                        .and_then(|_| self.popup().attach_visible()),
                    CORE_MENU => {
                        let paused = self.user_paused;
                        self.popup().control_menu(paused)
                    }
                    CORE_PAUSE | CORE_RESUME => self.set_paused(msg.message == CORE_PAUSE),
                    CHECK_UPDATE | INSTALL_UPDATE => {
                        self.start_update(msg.message == INSTALL_UPDATE)
                    }
                    MANUAL_CHOICE => {
                        let hwnd = msg.wParam as HWND;
                        if let Some(t) = Target::read(hwnd) {
                            self.manual_choice(hwnd, t.pid);
                        }
                        Ok(())
                    }
                    REARM => {
                        // Losing focus before display releases only that
                        // notification, not a completed jump or its sibling.
                        if let Some(picker) = self.seen.get_mut(&(msg.wParam as HWND)) {
                            picker.rearm(msg.lParam as usize);
                        }
                        Ok(())
                    }
                    WM_CLOSE => return Ok("收到关闭请求 WM_CLOSE"),
                    _ => {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                        Ok(())
                    }
                };
                self.finish_dispatch();
                if let Err(e) = result {
                    self.error(&format!("{e:#}"));
                }
            }
        }
    }
}
unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_DESTROY {
        PostQuitMessage(0);
        return 0;
    }
    DefWindowProcW(hwnd, msg, w, l)
}
fn command(arg: &str) -> Result<u32> {
    Ok(match arg {
        "--stop" => WM_CLOSE,
        "--reload" => RELOAD,
        "--menu" => CORE_MENU,
        "--pause" => CORE_PAUSE,
        "--resume" => CORE_RESUME,
        "--check-update" => CHECK_UPDATE,
        "--update" => INSTALL_UPDATE,
        _ => anyhow::bail!(
            "支持 --menu、--pause、--resume、--reload、--stop、--check-update 和 --update"
        ),
    })
}

fn run() -> Result<()> {
    unsafe {
        let class = wide(&CORE_CLASS);
        let arg = env::args().nth(1);
        let version = arg
            .as_deref()
            .and_then(|s| s.strip_prefix("--gui-version="));
        let recovered = arg.as_deref() == Some("--recovered");
        let request = if recovered {
            None
        } else if let Some(version) = version {
            ensure!(
                version == env!("CARGO_PKG_VERSION"),
                "核心与图形程序版本不匹配"
            );
            None
        } else {
            arg.as_deref().map(command).transpose()?
        };
        let current = window(&CORE_CLASS);
        if !current.is_null() {
            if recovered
                || version.is_some()
                || (request.is_none() && !window(&GUI_CLASS).is_null())
            {
                return Ok(());
            }
            let msg = request.unwrap_or(CORE_MENU);
            if msg == CORE_MENU {
                let mut pid = 0;
                GetWindowThreadProcessId(current, &mut pid);
                AllowSetForegroundWindow(pid);
            }
            if PostMessageW(current, msg, 0, 0) == 0 {
                let error = GetLastError();
                if error != ERROR_ACCESS_DENIED
                    || !desktop::elevate(&Config::existing()?, arg.as_deref())?
                {
                    anyhow::bail!("发送核心控制消息失败（Windows 错误 {error}）");
                }
            }
            return Ok(());
        }
        match request {
            Some(WM_CLOSE | RELOAD) => return Ok(()),
            Some(CORE_PAUSE | CORE_RESUME) => anyhow::bail!("当前目录的核心尚未运行"),
            Some(CHECK_UPDATE) => {
                if let update::Outcome::Message(text) = update::run(false, &Default::default())? {
                    desktop::alert(&text);
                }
                return Ok(());
            }
            _ => {}
        }
        let cfg = Config::load()?;
        if version.is_none() && desktop::elevate(&cfg, arg.as_deref())? {
            return Ok(());
        }
        let mutex = CreateMutexW(null(), 0, class.as_ptr());
        ensure!(!mutex.is_null(), "创建核心互斥量失败");
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(mutex);
            return Ok(());
        }
        let instance = GetModuleHandleW(null());
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: instance,
            hIcon: LoadIconW(instance, 1 as _),
            lpszClassName: class.as_ptr(),
            ..zeroed()
        };
        ensure!(RegisterClassW(&wc) != 0, "注册后台窗口失败");
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class.as_ptr(),
            class.as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        ensure!(
            !hwnd.is_null() && SetTimer(hwnd, 1, 50, None) != 0,
            "初始化监视器失败"
        );
        if let Some(msg) = request {
            PostMessageW(hwnd, msg, 0, 0);
        }
        if let Err(e) = desktop::migrate_startup(&cfg) {
            notice::show(&format!("自启动项迁移失败：{e}"), true);
        }
        let mut monitor = Monitor::new(hwnd, cfg);
        lifecycle(if recovered {
            "由 Windows 恢复启动"
        } else {
            "启动监视"
        });
        // Use Windows Error Reporting for native crashes, not another resident
        // watchdog. Never opt into restarts after patching or system reboot.
        let hr = RegisterApplicationRestart(
            wide("--recovered").as_ptr(),
            RESTART_NO_PATCH | RESTART_NO_REBOOT,
        );
        if hr < 0 {
            monitor.error(&format!(
                "Windows 异常恢复注册失败（{hr:#x}），核心继续运行。"
            ));
        }
        if recovered {
            monitor.error("Windows 已在异常后重新启动快速跳转核心。");
        }
        // Subscribe separately: a range would include unrelated menu,
        // capture and scrolling events. Either hook can fail independently.
        WAKE_TARGET.set(hwnd);
        let hooks = [EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_DIALOGSTART].map(|event| {
            SetWinEventHook(
                event,
                event,
                null_mut(),
                Some(wake_monitor),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        });
        let result = monitor.run();
        WAKE_TARGET.set(null_mut());
        for hook in hooks {
            if !hook.is_null() {
                UnhookWinEvent(hook);
            }
        }
        if hr >= 0 {
            UnregisterApplicationRestart();
        }
        drop(monitor);
        if IsWindow(hwnd) != 0 {
            DestroyWindow(hwnd);
        }
        lifecycle(
            result
                .as_ref()
                .copied()
                .unwrap_or("消息循环异常停止，详见核心错误.log"),
        );
        CloseHandle(mutex);
        result.map(|_| ())
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reactivation_requires_a_new_manager_visit_for_this_picker() {
        let first = Instant::now();
        let next = first + Duration::from_secs(1);
        let mut picker = Picker::default();
        assert!(picker.panel.request(true));
        assert!(picker.navigation_due(None, false));
        assert!(!picker.panel.request(true));
        picker.finish(Some(first), Some(config::identity(r"D:\Source\")));
        assert!(picker.menu.request(true));
        assert!(!picker.navigation_due(None, true));
        assert!(!picker.navigation_due(Some(first), true));
        assert!(!picker.navigation_due(Some(next), false));
        assert!(picker.navigation_due(Some(next), true));
        assert!(picker.same_folder("d:/source"));
        assert!(!picker.same_folder(r"D:\Source\child"));
        picker.finish(Some(next), None);
        assert!(!picker.navigation_due(Some(next), true));
        assert!(!picker.panel.request(true));
        assert!(!picker.menu.request(true));
    }

    #[test]
    fn rearm_retries_only_the_missed_popup_and_never_overrides_a_choice() {
        let mut picker = Picker::default();
        assert!(picker.panel.request(true));
        picker.finish(None, None);
        assert!(picker.menu.request(true));
        picker.rearm(0);
        assert!(!picker.panel.request(true));
        assert!(picker.menu.request(true));
        assert!(!picker.navigation_due(None, true));
        picker.rearm(popup::AUTO_PANEL);
        assert!(picker.panel.request(true));
        assert!(!picker.menu.request(true));

        picker.suppress(None);
        picker.rearm(popup::AUTO_PANEL);
        picker.rearm(0);
        assert!(!picker.panel.request(true));
        assert!(!picker.menu.request(true));
        assert!(!picker.navigation_due(None, true));
        assert!(picker.navigation_due(Some(Instant::now()), true));
    }
}

fn main() {
    if env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new(update::MODE)) {
        if update::apply().is_err() {
            std::process::exit(1);
        }
        return;
    }
    if let Some(code) = sources::everything::worker_exit_code() {
        std::process::exit(code);
    }
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let result = if OleInitialize(null()) < 0 {
            Err(anyhow::anyhow!("初始化 Windows OLE 失败"))
        } else {
            let result = run();
            OleUninitialize();
            result
        };
        if let Err(e) = result {
            let message = format!("{e:#}");
            let _ = fs::write(home().join("核心错误.log"), &message);
            desktop::alert(&message);
            std::process::exit(1);
        }
    }
}
