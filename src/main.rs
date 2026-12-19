#![windows_subsystem = "windows"]

mod desktop;
mod icon;
mod menu;
mod palette;
mod panel;
mod settings;
use xy_quickjump::{
    config, default_path, dialog, home, jump, sources, stamp,
    target::{directory, Target},
    wide, window, CORE_CLASS, EVENT, FAILED, PAUSE, RELOAD,
};

use anyhow::{ensure, Result};
use config::{unique, Config, Entry};
use desktop::Desktop;
use menu::Command;
use panel::{Action, Panel};
use std::collections::HashMap;
use std::{
    env, fs,
    mem::zeroed,
    path::Path,
    ptr::{null, null_mut},
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, Instant, SystemTime},
};
use windows_sys::Win32::{
    Foundation::*,
    System::Ole::{OleInitialize, OleUninitialize},
    UI::{HiDpi::*, WindowsAndMessaging::*},
};

type Groups = Vec<(String, Vec<Entry>)>;

fn colorref(text: &str) -> Option<u32> {
    let text = text.trim();
    let digits = text
        .strip_prefix('#')
        .or_else(|| text.strip_prefix("0x"))
        .or_else(|| text.strip_prefix("0X"))
        .unwrap_or(text);
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(digits, 16)
        .ok()
        .map(|rgb| rgb.swap_bytes() >> 8)
}
fn catalog(cfg: &Config, exe: &str, opened: Vec<String>) -> Groups {
    let show = cfg.on("失效路径显示设置", true);
    let filter = |e: &Entry| show || Path::new(&e.path).exists();
    let mut groups = vec![
        (
            "当前打开".into(),
            unique(opened.into_iter().map(Entry::plain)),
        ),
        ("常用路径".into(), cfg.common("常用路径", exe)),
        (
            "历史打开".into(),
            config::history()
                .unwrap_or_default()
                .into_iter()
                .filter(filter)
                .collect(),
        ),
        ("全部路径".into(), Vec::new()),
        (
            "do收藏夹".into(),
            if cfg.on("DO的收藏夹", true) {
                unique(
                    sources::favorites(cfg)
                        .into_iter()
                        .map(Entry::plain)
                        .filter(filter),
                )
            } else {
                vec![]
            },
        ),
    ];
    for i in 1..=5 {
        if cfg.on(&format!("常用路径开关{i}"), false) {
            groups.push((
                cfg.get(&format!("常用路径名称{i}"), &format!("常用{i}"))
                    .to_owned(),
                cfg.common(&format!("常用路径{i}"), exe),
            ));
        }
    }
    groups[3].1 = unique(groups.iter().flat_map(|(_, items)| items.iter().cloned()));
    groups
}
fn control(msg: u32, value: usize) {
    let hwnd = window(CORE_CLASS);
    if !hwnd.is_null() {
        unsafe {
            PostMessageW(hwnd, msg, value, 0);
        }
    }
}
fn connect() -> Result<()> {
    if window(CORE_CLASS).is_null() {
        let mut child = std::process::Command::new(home().join("xy-quickjump-core.exe")).spawn()?;
        let start = Instant::now();
        while window(CORE_CLASS).is_null() {
            ensure!(
                child.try_wait()?.is_none() && start.elapsed() < Duration::from_secs(5),
                "后台核心未启动，请检查核心错误.log"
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
    view: Panel,
}
struct Search {
    send: Sender<(usize, String, Config)>,
    recv: Receiver<(usize, String, Config, Vec<Entry>)>,
}
impl Search {
    fn new() -> Self {
        let (send, requests) = mpsc::channel::<(usize, String, Config)>();
        let (results, recv) = mpsc::channel();
        // The Everything SDK has process-wide query state. Keep it on one worker and
        // discard superseded queries for the same panel before starting the next IPC.
        std::thread::spawn(move || {
            let mut engine = sources::everything::Engine::default();
            while let Ok((id, q, cfg)) = requests.recv() {
                let mut pending = HashMap::from([(id, (q, cfg))]);
                for (id, q, cfg) in requests.try_iter() {
                    pending.insert(id, (q, cfg));
                }
                for (id, (q, cfg)) in pending {
                    let rows = unique(engine.search(&q, &cfg).into_iter().map(Entry::plain));
                    if results.send((id, q, cfg, rows)).is_err() {
                        return;
                    }
                }
            }
        });
        Self { send, recv }
    }
}
struct App {
    desk: Desktop,
    cfg: Config,
    modified: Option<SystemTime>,
    panels: Vec<Session>,
    search: Search,
    paused: bool,
    poll: Instant,
    quit: bool,
}
impl App {
    fn new(desk: Desktop, cfg: Config) -> Self {
        let now = Instant::now();
        Self {
            desk,
            cfg,
            modified: stamp(),
            panels: vec![],
            search: Search::new(),
            paused: false,
            poll: now,
            quit: false,
        }
    }
    fn refresh(&mut self) {
        if self.panels.is_empty() {
            return;
        }
        let opened = sources::opened(&self.cfg);
        for p in &mut self.panels {
            p.view
                .update(&self.cfg, catalog(&self.cfg, &p.target.exe, opened.clone()));
        }
    }
    fn reload(&mut self) -> Result<()> {
        self.cfg = Config::load()?;
        self.modified = stamp();
        connect()?;
        let only = self.cfg.on("只保留核心后台", false);
        self.quit = only;
        self.desk
            .tray(!only && !self.cfg.on("隐藏软件托盘图标", false));
        if !only {
            self.refresh();
        }
        desktop::startup(&self.cfg)?;
        Ok(())
    }
    fn store(&mut self, change: impl FnOnce(&mut Config)) -> Result<()> {
        let mut cfg = Config::load()?;
        change(&mut cfg);
        cfg.save()?;
        self.cfg = cfg;
        self.modified = stamp();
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
    fn restore(&mut self) -> Result<()> {
        let Ok(data) = fs::read_to_string(home().join("常驻窗口.dat")) else {
            return Ok(());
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
                || self.cfg.blocked(&t.exe)
            {
                continue;
            }
            let global = it.next() == Some("true");
            if !global && !t.supported(&self.cfg) {
                continue;
            }
            self.panel(&t, global, false, None)?;
        }
        self.remember()
    }
    fn panel(
        &mut self,
        t: &Target,
        global: bool,
        focus: bool,
        opened: Option<Vec<String>>,
    ) -> Result<()> {
        if let Some(p) = self
            .panels
            .iter()
            .find(|p| p.target.hwnd == t.hwnd && p.global == global)
        {
            if focus {
                p.view.focus();
            }
            return Ok(());
        }
        let rows = catalog(
            &self.cfg,
            &t.exe,
            opened.unwrap_or_else(|| sources::opened(&self.cfg)),
        );
        let view = Panel::new(t.hwnd, global, &self.cfg, rows)?;
        if focus {
            view.focus();
        }
        self.panels.push(Session {
            target: t.clone(),
            global,
            view,
        });
        self.remember()
    }
    fn handle(&mut self, cmd: Command, target: Option<&Target>, global: bool) -> Result<()> {
        use Command::*;
        let target = || target.ok_or_else(|| anyhow::anyhow!("没有可用的目标窗口"));
        match cmd {
            Choose(path) if !global => jump(target()?, &path, &self.cfg)?,
            Choose(path) => {
                let cmd = if self.cfg.get("全局性菜单项功能", "") == "直接打开" {
                    Open(path)
                } else {
                    Copy(path)
                };
                return self.handle(cmd, None, true);
            }
            Copy(path) => {
                desktop::copy(self.desk.hwnd, &path)?;
                self.desk.notify(&format!("已复制：{path}"));
            }
            Open(path) => desktop::open(Path::new(&directory(&path, &self.cfg)?))?,
            Add(path) => {
                let t = target()?;
                self.store(|c| c.add_common(&path, &t.exe))?;
                self.refresh();
            }
            Style => {
                self.store(|c| {
                    c.set(
                        "界面风格",
                        if c.get("界面风格", "现代") == "现代" {
                            "经典"
                        } else {
                            "现代"
                        },
                    )
                })?;
                self.refresh();
            }
            Settings | About => {
                control(PAUSE, 1);
                let saved = settings::show(&self.cfg, matches!(cmd, About));
                control(PAUSE, self.paused as usize);
                if saved? {
                    self.reload()?;
                }
            }
            Home => desktop::open(home())?,
            Reload => self.reload()?,
            Suspend => {
                self.paused = !self.paused;
                control(PAUSE, self.paused as usize);
                if self.paused {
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
                self.store(|c| {
                    for name in ["窗口列表1", "窗口列表2"] {
                        let mut lines: Vec<_> = c.lines(name).map(String::from).collect();
                        if (matches!(cmd, Include) && name == "窗口列表1")
                            || (matches!(cmd, Exclude) && name == "窗口列表2")
                        {
                            if !lines.iter().any(|s| t.matches(s)) {
                                lines.push(t.rule());
                            }
                        } else if (name == "窗口列表1" && matches!(cmd, Unlist))
                            || (name == "窗口列表2" && matches!(cmd, Include))
                        {
                            lines.retain(|s| !t.matches(s));
                        }
                        c.set_lines(name, &lines);
                    }
                })?;
                control(RELOAD, 0);
            }
            Close => {}
        }
        Ok(())
    }
    fn show_menu(&mut self, t: &Target, global: bool, opened: Vec<String>) -> Result<()> {
        let groups = catalog(&self.cfg, &t.exe, opened);
        let cmd = menu::paths(self.desk.hwnd, &self.cfg, t, global, &groups);
        if t.valid() {
            unsafe {
                SetForegroundWindow(t.hwnd);
            }
        }
        self.handle(cmd, Some(t), global)
    }
    fn event(&mut self, id: usize, hwnd: HWND) -> Result<()> {
        if self.paused {
            return Ok(());
        }
        let Some(t) = Target::read(hwnd) else {
            return Ok(());
        };
        if self.cfg.blocked(&t.exe) {
            return Ok(());
        }
        if id != 0 {
            self.count("手动弹出计数")?;
        }
        match id {
            0 => {
                let menu = self.cfg.on("自动弹出菜单", false);
                if self.cfg.on("自动弹出常驻窗口", true) {
                    self.panel(&t, false, false, None)?;
                    self.count("自动弹出常驻窗口次数")?;
                }
                if menu {
                    self.count("自动弹出菜单计数")?;
                    self.show_menu(&t, false, sources::opened(&self.cfg))?;
                }
            }
            1 | 4 => self.show_menu(&t, id == 4, sources::opened(&self.cfg))?,
            3 | 5 => self.panel(&t, id == 5, true, None)?,
            _ => {}
        }
        Ok(())
    }
    fn action(&mut self, i: usize, action: Action) -> Result<()> {
        let p = &self.panels[i];
        let t = p.target.clone();
        let global = p.global;
        let cmd = match action {
            Action::Close => {
                self.panels.swap_remove(i);
                return self.remember();
            }
            Action::Search(q) => {
                if !q.is_empty() && self.cfg.on("启用ev进行搜索", true) {
                    self.search
                        .send
                        .send((p.view.hwnd() as usize, q, self.cfg.clone()))?;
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
                desktop::copy(self.desk.hwnd, &path)?;
                return desktop::paste(&t);
            }
            Action::Add(path) => Command::Add(path),
            Action::Remove(path) => {
                let group = p.view.favorite_group().and_then(|n| {
                    if n == 1 {
                        Some(0)
                    } else {
                        (1..=5)
                            .filter(|i| self.cfg.on(&format!("常用路径开关{i}"), false))
                            .nth(n.checked_sub(5)?)
                    }
                });
                self.store(|c| c.remove_common(&path, &t.exe, group))?;
                self.refresh();
                return Ok(());
            }
            Action::Default(path) => {
                self.store(|c| {
                    c.set("默认路径", &path);
                    c.set("历史路径设为默认路径", "关闭");
                })?;
                self.desk.notify("已设为默认路径");
                return Ok(());
            }
            Action::Block => Command::Block,
            Action::Include => Command::Include,
            Action::Exclude => Command::Exclude,
            Action::Settings => Command::Settings,
            Action::More => menu::more(p.view.hwnd(), &self.cfg, !global),
        };
        self.handle(cmd, Some(&t), global)
    }
    fn tick(&mut self) -> Result<()> {
        if self.poll.elapsed() >= Duration::from_millis(750) {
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
        for (id, q, cfg, rows) in self.search.recv.try_iter() {
            if !sources::everything::same_settings(&cfg, &self.cfg) {
                continue;
            }
            if let Some(p) = self
                .panels
                .iter_mut()
                .find(|p| p.view.hwnd() as usize == id)
            {
                p.view.results(&q, rows);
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
        if msg.hwnd == self.desk.hwnd {
            match msg.message {
                WM_TIMER => return self.tick(),
                EVENT => return self.event(msg.wParam, msg.lParam as HWND),
                FAILED => {
                    self.desk
                        .notify(&fs::read_to_string(home().join("核心错误.log"))?);
                    return Ok(());
                }
                desktop::SETTINGS => return self.handle(Command::Settings, None, true),
                desktop::UPDATE => match msg.lParam as u32 {
                    WM_RBUTTONUP => {
                        return self.handle(menu::tray(self.desk.hwnd, self.paused), None, true)
                    }
                    WM_LBUTTONDBLCLK => return self.handle(Command::Settings, None, true),
                    _ => return Ok(()),
                },
                m if m == self.desk.taskbar => {
                    self.desk.tray(false);
                    self.desk.tray(!self.cfg.on("隐藏软件托盘图标", false));
                    return Ok(());
                }
                _ => {}
            }
        }
        if !self.panels.iter_mut().any(|p| p.view.key(msg)) {
            unsafe {
                TranslateMessage(msg);
                DispatchMessageW(msg);
            }
        }
        Ok(())
    }
    fn run(&mut self) -> Result<()> {
        unsafe {
            connect()?;
            let only = self.cfg.on("只保留核心后台", false);
            if only || env::args().nth(1).as_deref() == Some("--settings") {
                self.handle(Command::Settings, None, true)?;
            }
            if self.cfg.on("只保留核心后台", false) {
                return Ok(());
            }
            self.desk.tray(!self.cfg.on("隐藏软件托盘图标", false));
            if let Err(e) = desktop::startup(&self.cfg) {
                self.desk.notify(&e.to_string());
            }
            self.restore()?;
            let mut msg = zeroed();
            while !self.quit {
                match GetMessageW(&mut msg, null_mut(), 0, 0) {
                    0 => break,
                    -1 => return Err(std::io::Error::last_os_error().into()),
                    _ => {}
                }
                if let Err(e) = self.message(&msg) {
                    self.desk.notify(&format!("{e:#}"));
                }
            }
            Ok(())
        }
    }
}
fn start() -> Result<()> {
    let cfg = Config::load()?;
    if desktop::elevate(&cfg)? {
        return Ok(());
    }
    let Some(desk) = Desktop::create()? else {
        return Ok(());
    };
    App::new(desk, cfg).run()
}
fn main() {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        if OleInitialize(null()) < 0 {
            desktop::alert("初始化 Windows OLE 失败");
            return;
        }
        if let Err(e) = start() {
            desktop::alert(&format!("{e:#}"));
        }
        OleUninitialize();
    }
}
