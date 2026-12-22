pub(crate) mod hover;
mod outline;
mod paint;
pub(crate) mod preview;
use outline::Row;

use crate::{
    config::{folder, Config, Entry},
    panel::coordinate,
    wide, Groups, Target,
};
use std::{mem::zeroed, ptr::null};
use windows::Win32::UI::Shell::*;
use windows_sys::Win32::{
    Foundation::*,
    Storage::FileSystem::GetLogicalDrives,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

pub enum Command {
    Choose(String),
    Copy(String),
    Open(String),
    Add(String),
    Settings,
    Probe,
    Style,
    Donate,
    About,
    Home,
    Reload,
    Suspend,
    Background(u32),
    Quit,
    Toggle(&'static str),
    ShowDefault,
    Block,
    Include,
    Exclude,
    Unlist,
    Info,
    Close,
}
use Command::*;
struct Menu {
    root: HMENU,
    items: Vec<Command>,
}
impl Menu {
    fn new() -> Self {
        Self {
            root: unsafe { CreatePopupMenu() },
            items: vec![],
        }
    }
    fn add(&mut self, parent: HMENU, label: &str, action: Command) {
        self.items.push(action);
        unsafe {
            AppendMenuW(parent, MF_STRING, self.items.len(), wide(label).as_ptr());
        }
    }
    fn divider(&self) {
        unsafe {
            AppendMenuW(self.root, MF_SEPARATOR, 0, null());
        }
    }
    fn settings(&mut self, parent: HMENU, cfg: &Config, local: bool) {
        if local {
            for (key, label) in [
                ("自动跳转到默认路径", "自动跳到默认路径"),
                ("历史路径设为默认路径", "历史路径设为默认"),
                ("自动跳转到文件管理器路径", "自动跳到文件管理器路径"),
            ] {
                self.add(parent, label, Toggle(key));
                if cfg.on(key, false) {
                    unsafe {
                        CheckMenuItem(parent, self.items.len() as u32, MF_CHECKED);
                    }
                }
            }
            self.add(parent, "查看默认路径", ShowDefault);
            self.add(parent, "允许当前窗口自动弹出", Include);
            self.add(parent, "禁止当前窗口自动弹出", Exclude);
            self.add(parent, "从自动弹出列表移除", Unlist);
            self.add(parent, "在该程序中禁用", Block);
            self.add(parent, "窗口信息", Info);
        }
        self.add(parent, "设置(&D)", Settings);
        if cfg.on("只保留核心后台", false) {
            self.add(parent, "后台控制(&B)…", Background(crate::CORE_MENU));
        }
        self.add(parent, "重载(&R)", Reload);
        self.add(parent, "退出(&E)", Quit);
    }
    fn run(self, owner: HWND, point: POINT) -> Command {
        self.show(owner, point, None, None)
    }
    fn show(
        mut self,
        owner: HWND,
        point: POINT,
        bar: Option<RECT>,
        trigger: Option<RECT>,
    ) -> Command {
        unsafe {
            let exclude = bar.map(|rect| TPMPARAMS {
                cbSize: std::mem::size_of::<TPMPARAMS>() as u32,
                rcExclude: rect,
            });
            let id = hover::track(owner, self.root, trigger, || {
                TrackPopupMenuEx(
                    self.root,
                    TPM_RETURNCMD
                        | TPM_RIGHTBUTTON
                        | TPM_NONOTIFY
                        | if exclude.is_some() { TPM_VERTICAL } else { 0 },
                    point.x,
                    point.y,
                    owner,
                    exclude.as_ref().map_or(null(), |params| params),
                )
            });
            PostMessageW(owner, WM_NULL, 0, 0);
            if id <= 0 {
                return Close;
            }
            self.items.swap_remove(id as usize - 1)
        }
    }
}
impl Drop for Menu {
    fn drop(&mut self) {
        unsafe {
            DestroyMenu(self.root);
        }
    }
}
fn modified(command: Command) -> Command {
    match command {
        Choose(s) if unsafe { GetAsyncKeyState(VK_SHIFT as i32) } < 0 => Copy(s),
        Choose(s) if unsafe { GetAsyncKeyState(VK_CONTROL as i32) } < 0 => Open(s),
        cmd => cmd,
    }
}

fn mouse() -> POINT {
    unsafe {
        let mut p = zeroed();
        GetCursorPos(&mut p);
        p
    }
}
pub fn tray(owner: HWND, suspended: bool) -> Command {
    let mut m = Menu::new();
    for (label, cmd) in [
        ("设置(&D)", Settings),
        ("探测(&P)", Probe),
        ("切换界面风格(&U)", Style),
        ("捐赠(&J)", Donate),
        ("关于(&G)", About),
        ("程序目录(&F)", Home),
    ] {
        if matches!(cmd, Donate) && !cfg!(any(wechat_code, alipay_code)) {
            continue;
        }
        m.add(m.root, label, cmd);
    }
    m.divider();
    m.add(m.root, "重载(&R)", Reload);
    m.add(
        m.root,
        if suspended {
            "恢复(&S)"
        } else {
            "停用(&S)"
        },
        Suspend,
    );
    m.add(m.root, "退出(&E)", Quit);
    m.run(owner, mouse())
}
pub fn background(owner: HWND, paused: bool) -> Command {
    let mut m = Menu::new();
    if paused {
        m.add(m.root, "恢复快速跳转(&P)", Background(crate::CORE_RESUME));
    } else {
        m.add(m.root, "暂停快速跳转(&P)", Background(crate::CORE_PAUSE));
    }
    m.add(m.root, "设置(&D)", Settings);
    m.add(m.root, "重载配置(&R)", Reload);
    m.divider();
    m.add(m.root, "检查更新(&C)", Background(crate::CHECK_UPDATE));
    m.add(m.root, "立即更新(&U)", Background(crate::INSTALL_UPDATE));
    m.divider();
    m.add(m.root, "退出核心(&E)", Quit);
    m.run(owner, mouse())
}

pub fn more(owner: HWND, cfg: &Config, local: bool, trigger: Option<RECT>) -> Command {
    let mut m = Menu::new();
    m.settings(m.root, cfg, local);
    let mut bar = RECT::default();
    if local
        && cfg.get("窗口位置", "两侧") == "上下"
        && unsafe { GetWindowRect(owner, &mut bar) != 0 }
    {
        m.show(
            owner,
            POINT {
                x: trigger.map_or_else(|| mouse().x, |r| r.left),
                y: bar.bottom,
            },
            Some(bar),
            trigger,
        )
    } else if let Some(r) = trigger {
        m.show(
            owner,
            POINT {
                x: r.left,
                y: r.bottom,
            },
            Some(r),
            trigger,
        )
    } else {
        m.run(owner, mouse())
    }
}
fn computer() -> Vec<Entry> {
    let mut entries: Vec<_> = [
        FOLDERID_Desktop,
        FOLDERID_Documents,
        FOLDERID_Downloads,
        FOLDERID_Pictures,
        FOLDERID_Music,
        FOLDERID_Videos,
    ]
    .iter()
    .filter_map(folder)
    .map(Entry::plain)
    .collect();
    let mask = unsafe { GetLogicalDrives() };
    entries.extend(
        (0..26)
            .filter(|i| mask & (1 << i) != 0)
            .map(|i| Entry::plain(format!("{}:\\", (b'A' + i) as char))),
    );
    entries
}
pub fn paths(owner: HWND, cfg: &Config, target: &Target, global: bool, groups: &Groups) -> Command {
    let rows = outline::build(cfg, groups, global, Some(target));
    let mut p = mouse();
    if !global {
        let mut rect = RECT::default();
        unsafe {
            GetWindowRect(target.hwnd, &mut rect);
        }
        let at = |key: &str, base: i32, mouse: i32| {
            let v = cfg.get(key, "100");
            if v.contains("鼠标位置") {
                mouse
            } else {
                coordinate(v, target.hwnd)
                    .map(|n| {
                        if v.contains("父窗口X") || v.contains("父窗口Y") {
                            n
                        } else {
                            base.saturating_add(n)
                        }
                    })
                    .unwrap_or(mouse)
            }
        };
        p.x = at("弹出位置X坐标", rect.left, p.x);
        p.y = at("弹出位置Y坐标", rect.top, p.y);
    }
    paint::track(owner, p, cfg, rows)
}
