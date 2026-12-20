#![windows_subsystem = "windows"]

use anyhow::{ensure, Result};
use std::{
    collections::HashMap,
    env, fs,
    mem::zeroed,
    ptr::{null, null_mut},
    time::{Duration, Instant, SystemTime},
};
use windows_sys::Win32::{
    Foundation::*,
    System::{
        LibraryLoader::GetModuleHandleW,
        Ole::{OleInitialize, OleUninitialize},
        Threading::CreateMutexW,
    },
    UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};
use xy_quickjump::{
    config::{hotkey, Config},
    path_task::PathTask,
    popup::PopupHost,
    target::Target,
    *,
};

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
    seen: HashMap<HWND, u32>,
    pending: Option<(bool, PathTask)>,
    auto_excluded: bool,
    since: Instant,
    checked: Instant,
    poll: Instant,
}
impl Monitor {
    fn new(hwnd: HWND) -> Result<Self> {
        let now = Instant::now();
        Ok(Self {
            hwnd,
            gui: window(&GUI_CLASS),
            popup: None,
            take_over: false,
            keys: vec![],
            cfg: Config::load()?,
            modified: stamp(),
            active: None,
            foreground: null_mut(),
            local: false,
            paused: false,
            seen: HashMap::new(),
            pending: None,
            auto_excluded: false,
            since: now,
            checked: now,
            poll: now,
        })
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
        self.pending = None;
        self.auto_excluded = false;
        self.foreground = null_mut();
        self.local = false;
    }
    fn reload(&mut self) -> Result<()> {
        let was_background = self.background();
        self.cfg = Config::load()?;
        self.modified = stamp();
        self.gui = window(&GUI_CLASS);
        if !self.background() {
            // The desktop controller restores open panels from 常驻窗口.dat.
            self.popup = None;
            self.take_over = false;
        } else if !was_background {
            // Restore existing panels after the GUI exits. Keep `seen` so
            // switching mode never repeats auto-navigation or an auto-menu.
            self.take_over = true;
        }
        self.reset();
        Ok(())
    }
    fn background(&self) -> bool {
        self.cfg.on("只保留核心后台", false)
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
        if self.background() {
            // Ctrl+F has already navigated. It needs no visible surface.
            if id != 2 {
                let popup = self
                    .popup
                    .get_or_insert_with(|| PopupHost::background(self.hwnd, self.cfg.clone()));
                popup.event(id, hwnd)?;
            }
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
        if !self.gui.is_null() {
            unsafe {
                PostMessageW(self.gui, FAILED, 0, 0);
            }
        }
    }
    fn hotkey(&mut self, id: usize) -> Result<()> {
        let Some(t) = &self.active else { return Ok(()) };
        if self.paused
            || unsafe { GetForegroundWindow() } != t.hwnd
            || self.local != (id <= 3)
            || !t.valid()
        {
            return Ok(());
        }
        if id == 2 {
            let opened = sources::opened(&self.cfg);
            let path = opened
                .first()
                .ok_or_else(|| anyhow::anyhow!("没有检测到打开的文件夹"))?;
            if unsafe { GetForegroundWindow() } == t.hwnd {
                self.pending = Some((
                    false,
                    PathTask::resolve(path.clone(), self.cfg.on("不存在时新建", false))?,
                ));
            }
            return Ok(());
        }
        self.send(id, t.hwnd)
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
        if self.paused {
            return Ok(());
        }
        if self.take_over && self.gui.is_null() {
            self.take_over = false;
            if home().join("常驻窗口.dat").is_file() {
                let mut popup = PopupHost::background(self.hwnd, self.cfg.clone());
                popup.restore()?;
                self.popup = Some(popup);
            }
        }
        if let Some(popup) = &mut self.popup {
            popup.tick()?;
            if popup.idle() {
                self.popup = None;
            }
        }
        let hwnd = unsafe { GetForegroundWindow() };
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
            self.active =
                Target::read(hwnd).filter(|t| t.pid != gui_pid && !self.cfg.blocked(&t.exe));
        }
        let Some(t) = self.active.as_ref() else {
            return Ok(());
        };
        // Dialog controls may appear shortly after their top-level window.
        if changed
            || (!self.local
                && self.since.elapsed() < Duration::from_secs(2)
                && self.checked.elapsed() >= Duration::from_millis(150))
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
        if let Some((automatic, task)) = &self.pending {
            let Some(result) = task.poll() else {
                return Ok(());
            };
            let automatic = *automatic;
            self.pending = None;
            if !t.valid() || unsafe { GetForegroundWindow() } != hwnd {
                return Ok(());
            }
            let result = result.and_then(|path| jump(t, &path, &self.cfg));
            if !automatic {
                self.send(2, hwnd)?;
                return result;
            }
            if let Err(e) = result {
                self.error(&e.to_string());
            }
            return self.finish_auto(hwnd, t.pid);
        }
        if !self.local
            || self.auto_excluded
            || self.seen.get(&hwnd) == Some(&t.pid)
            || self.since.elapsed()
                < Duration::from_millis(self.cfg.num("延迟自动弹出时间", 100).clamp(0, 60000) as u64)
        {
            return Ok(());
        }
        let opened = if self.cfg.on("自动跳转到文件管理器路径", false) {
            sources::opened(&self.cfg)
        } else {
            vec![]
        };
        let path = auto_path(&self.cfg, &opened);
        if !t.valid() || unsafe { GetForegroundWindow() } != hwnd {
            return Ok(());
        }
        if let Some(path) = path {
            match PathTask::resolve(path, self.cfg.on("不存在时新建", false)) {
                Ok(task) => {
                    self.pending = Some((true, task));
                    return Ok(());
                }
                Err(e) => self.error(&e.to_string()),
            }
        }
        self.finish_auto(hwnd, t.pid)
    }

    fn finish_auto(&mut self, hwnd: HWND, pid: u32) -> Result<()> {
        // A focus change during source discovery, metadata or navigation must
        // not consume a window's one automatic action.
        if unsafe { GetForegroundWindow() } != hwnd {
            return Ok(());
        }
        self.seen.insert(hwnd, pid);
        if self.cfg.on("自动弹出常驻窗口", true) || self.cfg.on("自动弹出菜单", false)
        {
            self.send(0, hwnd)?;
        }
        Ok(())
    }
    fn run(&mut self) -> Result<()> {
        unsafe {
            let mut msg = zeroed();
            while popup::next_message(self.popup.as_ref(), &mut msg)? {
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
                let result = match msg.message {
                    WM_TIMER => self.tick(),
                    WM_HOTKEY => self.hotkey(msg.wParam),
                    PAUSE => {
                        self.paused = msg.wParam != 0;
                        self.reset();
                        Ok(())
                    }
                    RELOAD => self.reload(),
                    REARM => {
                        self.seen.remove(&(msg.wParam as HWND));
                        Ok(())
                    }
                    WM_CLOSE => return Ok(()),
                    _ => {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                        Ok(())
                    }
                };
                if let Err(e) = result {
                    self.error(&format!("{e:#}"));
                }
            }
            Ok(())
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
fn run() -> Result<()> {
    unsafe {
        let class = wide(&CORE_CLASS);
        let arg = env::args().nth(1);
        if let Some(version) = arg
            .as_deref()
            .and_then(|s| s.strip_prefix("--gui-version="))
        {
            ensure!(
                version == env!("CARGO_PKG_VERSION"),
                "核心与图形程序版本不匹配"
            );
        } else if let Some(arg) = arg {
            let hwnd = window(&CORE_CLASS);
            let msg = match arg.as_str() {
                "--stop" => WM_CLOSE,
                "--reload" => RELOAD,
                _ => anyhow::bail!("参数应为 --stop 或 --reload"),
            };
            if !hwnd.is_null() {
                ensure!(PostMessageW(hwnd, msg, 0, 0) != 0, "发送核心控制消息失败");
            }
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
        let result = Monitor::new(hwnd)?.run();
        DestroyWindow(hwnd);
        CloseHandle(mutex);
        result
    }
}
fn main() {
    if let Some(code) = sources::everything::worker_exit_code() {
        std::process::exit(code);
    }
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        if OleInitialize(null()) < 0 {
            std::process::exit(1);
        }
        let result = run();
        OleUninitialize();
        if let Err(e) = result {
            let _ = fs::write(home().join("核心错误.log"), format!("{e:#}"));
            std::process::exit(1);
        }
    }
}
