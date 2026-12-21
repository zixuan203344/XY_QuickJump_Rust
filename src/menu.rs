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
    icons: Vec<windows_sys::Win32::Graphics::Gdi::HBITMAP>,
    background: windows_sys::Win32::Graphics::Gdi::HBRUSH,
}
impl Menu {
    fn new() -> Self {
        Self {
            root: unsafe { CreatePopupMenu() },
            items: vec![],
            icons: vec![],
            background: std::ptr::null_mut(),
        }
    }
    fn add(&mut self, parent: HMENU, label: &str, action: Command) {
        self.items.push(action);
        unsafe {
            AppendMenuW(parent, MF_STRING, self.items.len(), wide(label).as_ptr());
        }
    }
    fn sub(&self, label: &str) -> HMENU {
        unsafe {
            let sub = CreatePopupMenu();
            AppendMenuW(self.root, MF_POPUP, sub as usize, wide(label).as_ptr());
            sub
        }
    }
    fn divider(&self) {
        unsafe {
            AppendMenuW(self.root, MF_SEPARATOR, 0, null());
        }
    }
    fn rows<'a>(
        &mut self,
        parent: HMENU,
        rows: &'a [Entry],
        cfg: &Config,
        keys: &mut impl Iterator<Item = char>,
        names: &mut std::collections::HashMap<&'a str, usize>,
    ) {
        let only = cfg.on("只显示文件夹名", false);
        let first = cfg.on("文件夹名显示在前", false);
        let icons = cfg.on("是否加载图标", true);
        for row in rows {
            let label = row.label(only, first, names);
            let label = if label.contains('&') {
                std::borrow::Cow::Owned(label.replace('&', "&&"))
            } else {
                label
            };
            let command = Choose(row.path.clone());
            if let Some(c) = keys.next() {
                self.add(parent, &format!("(&{c}) {label}"), command);
            } else {
                self.add(parent, &label, command);
            }
            if icons {
                self.icon(parent);
            }
        }
    }
    fn icon(&mut self, parent: HMENU) {
        unsafe {
            use windows_sys::Win32::{
                Graphics::Gdi::*,
                UI::Shell::{
                    SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_SMALLICON,
                    SHGFI_USEFILEATTRIBUTES,
                },
            };
            if self.icons.is_empty() {
                let mut info: SHFILEINFOW = zeroed();
                if SHGetFileInfoW(
                    wide("folder").as_ptr(),
                    16,
                    &mut info,
                    std::mem::size_of::<SHFILEINFOW>() as u32,
                    SHGFI_ICON | SHGFI_SMALLICON | SHGFI_USEFILEATTRIBUTES,
                ) == 0
                {
                    return;
                }
                let screen = GetDC(std::ptr::null_mut());
                let dc = CreateCompatibleDC(screen);
                let size = GetSystemMetrics(SM_CXSMICON);
                let mut bmi: BITMAPINFO = zeroed();
                bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
                bmi.bmiHeader.biWidth = size;
                bmi.bmiHeader.biHeight = -size;
                bmi.bmiHeader.biPlanes = 1;
                bmi.bmiHeader.biBitCount = 32;
                let mut bits = std::ptr::null_mut();
                let bitmap =
                    CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
                if !bitmap.is_null() {
                    let old = SelectObject(dc, bitmap);
                    DrawIconEx(
                        dc,
                        0,
                        0,
                        info.hIcon,
                        size,
                        size,
                        0,
                        std::ptr::null_mut(),
                        DI_NORMAL,
                    );
                    SelectObject(dc, old);
                    self.icons.push(bitmap);
                }
                DestroyIcon(info.hIcon);
                DeleteDC(dc);
                ReleaseDC(std::ptr::null_mut(), screen);
            }
            if let Some(&bitmap) = self.icons.first() {
                let data = MENUITEMINFOW {
                    cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
                    fMask: MIIM_BITMAP,
                    hbmpItem: bitmap,
                    ..zeroed()
                };
                SetMenuItemInfoW(parent, self.items.len() as u32, 0, &data);
            }
        }
    }
    fn group(&mut self, label: &str, rows: &[Entry], cfg: &Config) {
        if !rows.is_empty() {
            let sub = self.sub(label);
            self.rows(
                sub,
                rows,
                cfg,
                &mut "1234567890ABCDEFGHIJKLMNOPQRSTUVWXYZ".chars(),
                &mut Default::default(),
            );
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
        self.show(owner, point, None)
    }
    fn show(mut self, owner: HWND, point: POINT, bar: Option<RECT>) -> Command {
        unsafe {
            SetForegroundWindow(owner);
            let exclude = bar.map(|rect| TPMPARAMS {
                cbSize: std::mem::size_of::<TPMPARAMS>() as u32,
                rcExclude: rect,
            });
            let id = TrackPopupMenuEx(
                self.root,
                TPM_RETURNCMD
                    | TPM_RIGHTBUTTON
                    | TPM_NONOTIFY
                    | if exclude.is_some() { TPM_VERTICAL } else { 0 },
                point.x,
                point.y,
                owner,
                exclude.as_ref().map_or(null(), |params| params),
            );
            PostMessageW(owner, WM_NULL, 0, 0);
            if id <= 0 {
                return Close;
            }
            match self.items.swap_remove(id as usize - 1) {
                Choose(s) if GetAsyncKeyState(VK_SHIFT as i32) < 0 => Copy(s),
                Choose(s) if GetAsyncKeyState(VK_CONTROL as i32) < 0 => Open(s),
                cmd => cmd,
            }
        }
    }
}
impl Drop for Menu {
    fn drop(&mut self) {
        unsafe {
            DestroyMenu(self.root);
            if !self.background.is_null() {
                windows_sys::Win32::Graphics::Gdi::DeleteObject(self.background);
            }
            for icon in self.icons.drain(..) {
                windows_sys::Win32::Graphics::Gdi::DeleteObject(icon);
            }
        }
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
        ("关于(&G)", About),
        ("程序目录(&F)", Home),
    ] {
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

pub fn more(owner: HWND, cfg: &Config, local: bool) -> Command {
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
                x: mouse().x,
                y: bar.bottom,
            },
            Some(bar),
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
    let mut m = Menu::new();
    let hint = if global {
        cfg.get("全局性菜单项功能", "复制到剪切板")
    } else {
        "跳转"
    };
    unsafe {
        AppendMenuW(
            m.root,
            MF_DISABLED | MF_GRAYED,
            0,
            wide(&format!("{hint}   ·   Shift 复制   Ctrl 打开")).as_ptr(),
        );
    }
    let mut keys = "1234567890IJKLNQRUVWXYZ".chars();
    let mut names = std::collections::HashMap::new();
    if let Some(active) = groups[0].1.first() {
        m.rows(
            m.root,
            &groups[0].1,
            cfg,
            &mut std::iter::once('A').chain(&mut keys),
            &mut names,
        );
        m.add(m.root, "(&T) 将当前路径加入常用", Add(active.path.clone()));
    } else if !global {
        if let Some(path) = crate::dialog::current(target.hwnd) {
            m.add(m.root, "(&T) 将当前路径加入常用", Add(path));
        }
    }
    m.divider();
    let common = &groups[1].1;
    let count = common
        .len()
        .min(cfg.num("常用路径最多显示数量", 9).max(0) as usize);
    m.rows(m.root, &common[..count], cfg, &mut keys, &mut names);
    m.group("(&M) 更多常用", &common[count..], cfg);
    for ((name, rows), c) in groups.iter().skip(5).zip("BDEFG".chars()) {
        m.group(&format!("(&{c}) {}", name.replace('&', "&&")), rows, cfg);
    }
    if cfg.on("显示此电脑子菜单", true) {
        m.group("(&P) 此电脑", &computer(), cfg);
    }
    m.group("(&H) 历史打开", &groups[2].1, cfg);
    m.group("(&O) DO 收藏夹", &groups[4].1, cfg);
    m.divider();
    let sub = m.sub("(&S) 更多设置");
    m.settings(sub, cfg, !global);
    m.add(m.root, "(&C) 关闭菜单", Close);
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
    if let Some(color) = crate::palette::menu_color(cfg) {
        unsafe {
            m.background = windows_sys::Win32::Graphics::Gdi::CreateSolidBrush(color);
            let info = MENUINFO {
                cbSize: std::mem::size_of::<MENUINFO>() as u32,
                fMask: MIM_BACKGROUND | MIM_APPLYTOSUBMENUS,
                hbrBack: m.background,
                ..Default::default()
            };
            SetMenuInfo(m.root, &info);
        }
    }
    m.run(owner, p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_submenu_can_hide_icons_and_shorten_duplicate_names_without_changing_targets() {
        let rows = [
            Entry::plain(r"C:\one\A&B".into()),
            Entry::plain(r"D:\two\A&B".into()),
        ];
        for compact in [false, true] {
            let mut cfg = Config::from_text("[基础配置]\n文件夹名显示在前=开启");
            cfg.set("只显示文件夹名", if compact { "开启" } else { "关闭" });
            cfg.set("是否加载图标", if compact { "关闭" } else { "开启" });
            let mut menu = Menu::new();
            menu.group("常用", &rows, &cfg);
            let submenu = unsafe { GetSubMenu(menu.root, 0) };
            for (index, entry) in rows.iter().enumerate() {
                let mut text = [0u16; 128];
                let mut info = MENUITEMINFOW {
                    cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
                    fMask: MIIM_STRING | MIIM_BITMAP | MIIM_ID,
                    dwTypeData: text.as_mut_ptr(),
                    cch: text.len() as u32,
                    ..Default::default()
                };
                assert_ne!(
                    unsafe { GetMenuItemInfoW(submenu, index as u32, 1, &mut info) },
                    0
                );
                let label = String::from_utf16_lossy(&text[..info.cch as usize]);
                assert!(label.contains("A&&B"));
                assert_eq!(label.contains('\\'), !compact);
                assert_eq!(info.hbmpItem.is_null(), compact);
                if compact && index == 1 {
                    assert!(label.contains("(2)"));
                }
                assert!(
                    matches!(&menu.items[info.wID as usize - 1], Choose(path) if path == &entry.path)
                );
            }
        }
    }
}
