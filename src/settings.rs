//! One working copy shared by the structured pages and the complete INI editor.
mod about;
mod appearance;
mod diagnostics;
mod donation;
mod edits;
mod jump;
mod jump_editor;
mod layout;
mod pages;
mod persistence;
mod quick;
mod search;
mod theme;
mod widgets;

use crate::palette::{self, PALETTES};
use crate::sources::everything::sdk;
use crate::{
    config::{hotkey, Config},
    wide,
};
use anyhow::{bail, ensure, Result};
use pages::{Page, PAGES};
use std::rc::Rc;
use std::{
    io,
    mem::size_of,
    ptr::{null, null_mut},
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::{HWND, LPARAM, POINT, RECT, WPARAM},
        Graphics::Gdi::*,
        System::{LibraryLoader::GetModuleHandleW, SystemServices::SS_OWNERDRAW},
        UI::{
            Controls::{
                EM_GETMODIFY, EM_LIMITTEXT, EM_REPLACESEL, EM_SCROLLCARET, EM_SETCUEBANNER,
                EM_SETMARGINS, EM_SETMODIFY, EM_SETSEL, NMHDR, NM_CLICK, NM_RETURN,
            },
            HiDpi::*,
            Input::KeyboardAndMouse::*,
            WindowsAndMessaging::*,
        },
    },
};
use xyjump::popup::{
    Preview, SettingsEntry, SettingsExit as Exit, SettingsLink, SETTINGS_REQUEST,
    SETTINGS_WIDTH as WIDTH,
};
use xyjump::{quick_menu, MenuPreview};

const TITLE: &str = "XYJump · 快速跳转设置";
unsafe fn preview_inset(hwnd: HWND) -> i32 {
    Preview::inset(hwnd)
}
const HEIGHT: i32 = 464;
const STYLE: u32 = WS_POPUP
    | WS_CAPTION
    | WS_SYSMENU
    | WS_MINIMIZEBOX
    | WS_MAXIMIZEBOX
    | WS_THICKFRAME
    | DS_MODALFRAME as u32;
const LOOK: i32 = 180;
const LOOKS: std::ops::Range<i32> = LOOK..LOOK + 3;
const SWATCH: i32 = 100;
const SWATCHES: std::ops::Range<i32> = SWATCH..SWATCH + PALETTES.len() as i32 - 1;
const SDK_EDIT: i32 = 80;
const SDK_AUTO: i32 = 81;
const SDK_BROWSE: i32 = 82;
const SDK_INFO: i32 = 83;
const SEARCH: i32 = 90;
const RESULTS: i32 = 91;
const FIELD_CHANGED: u32 = WM_APP + 2;
const SCALE_CHANGED: u32 = WM_APP + 3;
const RESET_ALL: i32 = 15;
const APPLY: i32 = 16;
const UNDO: i32 = 17;
const PICK_DIAGNOSE: i32 = 18;
const ACTION: u32 = WM_APP + 1;
const RESET: i32 = 10;
const BROWSE: i32 = 11;
const ADD: i32 = 12;
const PICK_ALLOW: i32 = 13;
const PICK_BLOCK: i32 = 14;
const NAV: i32 = 20;
const GROUP: i32 = 40;
const RECORD: i32 = 50;
const SHORTCUTS: [&str; 6] = [
    "热键",
    "一键跳转热键",
    "常驻搜索窗口呼出热键",
    "菜单全局热键",
    "常驻窗口全局热键",
    "给dc发送热键",
];

// No menu, custom class, title or static controls. Dialog templates start on a DWORD boundary.
#[repr(C, align(4))]
struct Template {
    header: DLGTEMPLATE,
    strings: [u16; 3],
}

fn form_scale(dpi: u32, client_w: i32, client_h: i32) -> i32 {
    (dpi as i32)
        .min(client_w * 96 / (WIDTH + 128))
        .min(client_h * 96 / HEIGHT)
        .max(1)
}

unsafe fn refit(hwnd: HWND, proposed: RECT, dpi: u32) {
    let monitor = MonitorFromRect(&proposed, MONITOR_DEFAULTTONEAREST);
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if GetMonitorInfoW(monitor, &mut mi) == 0 {
        return;
    }
    let work = mi.rcWork;
    let mut border = RECT::default();
    AdjustWindowRectExForDpi(&mut border, STYLE, 0, WS_EX_DLGMODALFRAME, dpi);
    let dx = border.right - border.left;
    let dy = border.bottom - border.top;
    let w = work.right - work.left;
    let h = work.bottom - work.top;
    let scale = form_scale(dpi, w - dx, h - dy);
    let old = SetWindowLongPtrW(hwnd, GWLP_USERDATA, scale as isize);
    if IsZoomed(hwnd) == 0 {
        let width = (proposed.right - proposed.left)
            .max((WIDTH * scale + 48) / 96 + dx)
            .min(w);
        let height = (proposed.bottom - proposed.top)
            .max((HEIGHT * scale + 48) / 96 + dy)
            .min(h);
        SetWindowPos(
            hwnd,
            null_mut(),
            proposed.left.clamp(work.left, work.right - width),
            proposed.top.clamp(work.top, work.bottom - height),
            width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    if old != scale as isize {
        PostMessageW(hwnd, SCALE_CHANGED, scale as usize, 0);
    }
    Preview::dock(hwnd);
    layout::resize(hwnd);
}

unsafe fn minimum_size(hwnd: HWND, lp: LPARAM, width: i32, height: i32) -> isize {
    let scale = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as i32;
    if scale <= 0 {
        return 0;
    }
    let mut bounds = RECT {
        right: (width * scale + 48) / 96,
        bottom: (height * scale + 48) / 96,
        ..Default::default()
    };
    AdjustWindowRectExForDpi(
        &mut bounds,
        STYLE,
        0,
        WS_EX_DLGMODALFRAME,
        GetDpiForWindow(hwnd),
    );
    (*(lp as *mut MINMAXINFO)).ptMinTrackSize = POINT {
        x: bounds.right - bounds.left,
        y: bounds.bottom - bounds.top,
    };
    1
}

unsafe fn ui_font(height: i32, weight: i32) -> HFONT {
    CreateFontW(
        -height,
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        DEFAULT_CHARSET as u32,
        0,
        0,
        CLEARTYPE_QUALITY as u32,
        0,
        w!("Microsoft YaHei UI"),
    )
}

unsafe fn child(
    owner: HWND,
    class: *const u16,
    text: &str,
    style: u32,
    id: i32,
    [x, y, width, height]: [i32; 4],
) -> Result<HWND> {
    let hwnd = CreateWindowExW(
        0,
        class,
        wide(text).as_ptr(),
        WS_CHILD | WS_VISIBLE | style,
        x,
        y,
        width,
        height,
        owner,
        id as _,
        GetModuleHandleW(null()),
        null(),
    );
    if hwnd.is_null() {
        return Err(io::Error::last_os_error().into());
    }
    Ok(hwnd)
}

// Keep state in the modal loop, never behind a pointer borrowed by reentrant Win32 callbacks.
unsafe extern "system" fn dialog(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    if let Some(result) = quick::dialog(hwnd, msg, wp, lp) {
        return result;
    }
    let code = wp >> 16;
    let control = wp as u16 as i32;
    let field_changed = msg == WM_COMMAND
        && control != SEARCH
        && (code == CBN_SELCHANGE as usize
            || code == CBN_EDITCHANGE as usize
            || code == EN_CHANGE as usize
            || (code == BN_CLICKED as usize && control == 0));
    // Page construction runs hidden (WM_SETREDRAW). Its initial values are
    // not user edits. Process real notifications after the control has settled.
    if field_changed && IsWindowVisible(hwnd) != 0 && GetPropW(hwnd, appearance::FILLING).is_null()
    {
        PostMessageW(hwnd, FIELD_CHANGED, code, lp);
    } else if matches!(msg, WM_SETTINGCHANGE | WM_THEMECHANGED) && Preview::attached(hwnd) {
        PostMessageW(hwnd, FIELD_CHANGED, 0, 0);
    }
    let id = match msg {
        WM_GETMINMAXINFO => return minimum_size(hwnd, lp, WIDTH, HEIGHT),
        WM_DPICHANGED => {
            // During initial placement the destination DPI was already used.
            if GetWindowLongPtrW(hwnd, GWLP_USERDATA) != 0 {
                refit(hwnd, *(lp as *const RECT), wp as u16 as u32);
            }
            return 1;
        }
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_EXITSIZEMOVE if IsIconic(hwnd) == 0 => {
            let mut r = RECT::default();
            if GetWindowRect(hwnd, &mut r) != 0 {
                refit(hwnd, r, GetDpiForWindow(hwnd));
            }
            return 0;
        }
        WM_SIZE | WM_MOVE => {
            if IsIconic(hwnd) == 0 {
                let old = preview_inset(hwnd);
                Preview::dock(hwnd);
                if msg == WM_SIZE || old != preview_inset(hwnd) {
                    layout::resize(hwnd);
                }
            }
            return 0;
        }
        WM_COMMAND if control == SDK_EDIT && code == EN_CHANGE as usize => {
            let edit = lp as HWND;
            SetWindowLongPtrW(edit, GWLP_USERDATA, 0);
            let status = if GetWindowTextLengthW(edit) == 0 {
                w!("路径留空，保存后将自动识别。")
            } else {
                w!("自定义路径 · 保存后优先使用指定文件。")
            };
            SetWindowTextW(GetDlgItem(hwnd, SDK_INFO), status);
            return 1;
        }
        WM_COMMAND if control == SEARCH && code == EN_CHANGE as usize => SEARCH,
        WM_COMMAND if control == RESULTS && code == LBN_SELCHANGE as usize => RESULTS,
        WM_ERASEBKGND => {
            theme::background(hwnd, wp as _);
            SetWindowLongPtrW(hwnd, 0, 1);
            return 1;
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => return theme::colors(wp as _, lp as _),
        WM_NOTIFY if wp == jump::LIST as usize => return jump::notify(hwnd, lp),
        WM_NOTIFY if matches!(wp as i32, about::REPO_LINK | about::ORIGINAL_LINK) => {
            if !matches!((*(lp as *const NMHDR)).code, NM_CLICK | NM_RETURN) {
                return 0;
            }
            if wp as i32 == about::REPO_LINK {
                about::GITHUB
            } else {
                about::ORIGINAL
            }
        }
        WM_NOTIFY => return theme::button(hwnd, lp),
        WM_DRAWITEM if matches!(wp as i32, theme::BRAND | theme::SECTION) => {
            return theme::heading(hwnd, lp)
        }
        WM_COMMAND if wp as u16 as i32 == widgets::FONT && wp >> 16 == CBN_EDITCHANGE as usize => {
            widgets::complete_font(lp as HWND);
            return 1;
        }
        WM_COMMAND
            if wp >> 16 == EN_CHANGE as usize
                && (widgets::COLOR..widgets::PICK).contains(&(wp as u16 as i32)) =>
        {
            let button = GetDlgItem(hwnd, wp as u16 as i32 - widgets::COLOR + widgets::PICK);
            if !button.is_null() {
                InvalidateRect(button, null(), 0);
            }
            return 1;
        }
        WM_CLOSE => IDCANCEL,
        WM_COMMAND if wp >> 16 == BN_CLICKED as usize && wp != 0 => wp as i32,
        _ => return 0,
    };
    PostMessageW(hwnd, ACTION, id as usize, 0);
    1
}

pub fn show(cfg: Config, entry: SettingsEntry, link: &SettingsLink) -> Result<Exit> {
    unsafe {
        let _controls = widgets::Controls::load()?;
        let template = Template {
            header: DLGTEMPLATE {
                style: STYLE,
                ..Default::default()
            },
            strings: [0; 3],
        };
        let instance = GetModuleHandleW(null());
        let standalone = matches!(entry, SettingsEntry::Probe);
        let hwnd = if standalone {
            diagnostics::prompt(instance)
        } else {
            CreateDialogIndirectParamW(instance, &template.header, null_mut(), Some(dialog), 0)
        };
        if hwnd.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        let _icons = crate::icon::WindowIcons::attach(hwnd);
        let mut ui = Form {
            hwnd,
            font: null_mut(),
            heading_font: null_mut(),
            scale: 96,
            page: match entry {
                SettingsEntry::About => Page::About,
                SettingsEntry::Donate => Page::Donate,
                _ => Page::General,
            },
            group: 0,
            fields: Vec::new(),
            children: Vec::new(),
            permanent: 0,
            widgets: widgets::Widgets::default(),
            preview: None,
            menu_preview: None,
            quick: quick::Editor::default(),
            slide: None,
            search: search::Search::default(),
            edits: edits::History::default(),
            update: about::Update::default(),
            codes: Box::default(),
            layout: Rc::new(layout::Layout::default()),
        };
        SetWindowTextW(hwnd, wide(TITLE).as_ptr());
        ui.position(link.monitor as HMONITOR, false)?;
        link.opened(hwnd);
        if standalone {
            PostMessageW(hwnd, ACTION, PICK_DIAGNOSE as usize, 0);
            return ui.run(cfg, link, true);
        }
        ui.layout.attach(hwnd);
        ui.frame()?;
        ui.render(&cfg)?;
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        let tab = PAGES.iter().position(|(page, _)| *page == ui.page).unwrap();
        SetFocus(GetDlgItem(hwnd, NAV + tab as i32));
        ui.run(cfg, link, false)
    }
}

struct Form {
    hwnd: HWND,
    font: HFONT,
    heading_font: HFONT,
    scale: i32,
    page: Page,
    group: usize,
    fields: Vec<Field>,
    children: Vec<HWND>,
    permanent: usize,
    widgets: widgets::Widgets,
    preview: Option<Preview>,
    menu_preview: Option<MenuPreview>,
    quick: quick::Editor,
    slide: Option<appearance::Slide>,
    layout: Rc<layout::Layout>,
    search: search::Search,
    edits: edits::History,
    update: about::Update,
    codes: Box<[donation::Image]>,
}

impl Drop for Form {
    fn drop(&mut self) {
        unsafe {
            self.preview.take();
            self.menu_preview.take();
            layout::detach(self.hwnd);
            theme::select(self.hwnd, palette::DEFAULT);
            DestroyWindow(self.hwnd);
            for font in [self.font, self.heading_font] {
                if !font.is_null() {
                    DeleteObject(font);
                }
            }
        }
    }
}

struct Field {
    hwnd: HWND,
    key: &'static str,
    kind: Kind,
}
#[derive(Clone, Copy)]
enum Kind {
    Check { default: bool, numeric: bool },
    Value(&'static str, Rule),
    AutoJump,
    JumpMode,
    Lines,
    Ini,
}
#[derive(Clone, Copy)]
enum Rule {
    Text,
    Sdk,
    Color,
    Number(i32, i32),
    Hotkey,
    Query,
}

impl Form {
    fn px(&self, value: i32) -> i32 {
        (value * self.scale + 48) / 96
    }

    unsafe fn position(&mut self, monitor: HMONITOR, existing: bool) -> Result<()> {
        let current = MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST);
        if existing && (monitor.is_null() || current == monitor) {
            return Ok(());
        }
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // Displays can disappear between a shell callback and this UI message.
        let monitor = if !monitor.is_null() && GetMonitorInfoW(monitor, &mut mi) != 0 {
            monitor
        } else if existing {
            return Ok(());
        } else if GetMonitorInfoW(current, &mut mi) != 0 {
            current
        } else {
            return Err(io::Error::last_os_error().into());
        };
        let work = mi.rcWork;
        let (w, h) = (work.right - work.left, work.bottom - work.top);
        let maximized = existing && IsZoomed(self.hwnd) != 0;
        if maximized {
            ShowWindow(self.hwnd, SW_RESTORE);
        }
        let old_dpi = GetDpiForWindow(self.hwnd);
        let (mut dpi, mut y_dpi) = (0, 0);
        if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut y_dpi) != 0 {
            dpi = old_dpi;
        }
        let mut border = Default::default();
        if AdjustWindowRectExForDpi(&mut border, STYLE, 0, WS_EX_DLGMODALFRAME, dpi) == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let (dx, dy) = (border.right - border.left, border.bottom - border.top);
        self.scale = form_scale(dpi, w - dx, h - dy);
        let (mut width, mut height) = (self.px(WIDTH) + dx, self.px(HEIGHT) + dy);
        if existing {
            let mut client = RECT::default();
            if GetClientRect(self.hwnd, &mut client) != 0 {
                let scale = |n: i32| (n * dpi as i32 + old_dpi as i32 / 2) / old_dpi as i32;
                width = width.max(scale(client.right) + dx);
                height = height.max(scale(client.bottom) + dy);
            }
        }
        width = width.min(w);
        height = height.min(h);
        SetWindowPos(
            self.hwnd,
            null_mut(),
            work.left + (w - width) / 2,
            work.top + (h - height) / 2,
            width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
        if maximized {
            ShowWindow(self.hwnd, SW_MAXIMIZE);
        }
        SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, self.scale as isize);
        self.update_fonts()
    }

    unsafe fn update_fonts(&mut self) -> Result<()> {
        let old = [self.font, self.heading_font];
        (self.font, self.heading_font) = (ui_font(self.px(14), 400), ui_font(self.px(15), 600));
        if self.font.is_null() || self.heading_font.is_null() {
            bail!("无法创建设置窗口字体。");
        }
        for &child in &self.children {
            let font = if matches!(GetDlgCtrlID(child), theme::BRAND | theme::SECTION) {
                self.heading_font
            } else {
                self.font
            };
            SendMessageW(child, WM_SETFONT, font as usize, 1);
        }
        for font in old {
            if !font.is_null() {
                DeleteObject(font);
            }
        }
        Ok(())
    }

    unsafe fn control(
        &mut self,
        class: *const u16,
        text: &str,
        style: u32,
        id: i32,
        [x, y, w, h]: [i32; 4],
    ) -> Result<HWND> {
        let hwnd = child(
            self.hwnd,
            class,
            text,
            style,
            id,
            [x, y, w, h].map(|n| self.px(n)),
        )?;
        self.children.push(hwnd);
        self.layout.add(hwnd, id, [x, y, w, h]);
        let font = if matches!(id, theme::SECTION | theme::BRAND) {
            self.heading_font
        } else {
            self.font
        };
        SendMessageW(hwnd, WM_SETFONT, font as usize, 1);
        Ok(hwnd)
    }

    unsafe fn frame(&mut self) -> Result<()> {
        self.control(
            w!("STATIC"),
            "快速跳转",
            SS_OWNERDRAW,
            theme::BRAND,
            [20, 10, 126, 32],
        )?;
        let step = (HEIGHT - 54 - 46) / PAGES.len() as i32;
        for (i, &(_, name)) in PAGES.iter().enumerate() {
            self.tab(
                name,
                NAV + i as i32,
                i == 0,
                [10, 46 + i as i32 * step, 134, step - 2],
            )?;
        }
        let search = self.control(
            w!("EDIT"),
            "",
            WS_TABSTOP | WS_GROUP | WS_BORDER | ES_AUTOHSCROLL as u32,
            SEARCH,
            [16, 423, 197, 28],
        )?;
        SendMessageW(search, EM_SETCUEBANNER, 1, w!("搜索设置…  Ctrl+F") as isize);
        let margin = self.px(7) as isize;
        SendMessageW(search, EM_SETMARGINS, 3, margin | (margin << 16));
        self.button("本页默认", RESET, [229, 422, 88, 30])?;
        self.button("全部默认", RESET_ALL, [325, 422, 88, 30])?;
        self.button("应用", APPLY, [429, 422, 66, 30])?;
        self.button("撤销", UNDO, [503, 422, 66, 30])?;
        self.control(
            w!("BUTTON"),
            "保存(&S)",
            WS_TABSTOP | WS_GROUP | BS_DEFPUSHBUTTON as u32,
            IDOK,
            [585, 422, 74, 30],
        )?;
        SendMessageW(self.hwnd, DM_SETDEFID, IDOK as usize, 0);
        self.button("取消", IDCANCEL, [667, 422, 64, 30])?;
        self.footer_tips()?;
        self.permanent = self.children.len();
        Ok(())
    }

    unsafe fn tab(&mut self, label: &str, id: i32, first: bool, rect: [i32; 4]) -> Result<()> {
        let style = (BS_AUTORADIOBUTTON | BS_PUSHLIKE) as u32
            | if first { WS_GROUP | WS_TABSTOP } else { 0 };
        self.control(w!("BUTTON"), label, style, id, rect)?;
        Ok(())
    }
    unsafe fn button(&mut self, label: &str, id: i32, rect: [i32; 4]) -> Result<()> {
        self.control(w!("BUTTON"), label, WS_TABSTOP, id, rect)?;
        Ok(())
    }
    unsafe fn label(&mut self, text: &str, rect: [i32; 4]) -> Result<()> {
        self.control(w!("STATIC"), text, 0, theme::NOTE, rect)?;
        Ok(())
    }
    unsafe fn section(&mut self, title: &str, y: i32) -> Result<()> {
        self.control(
            w!("STATIC"),
            title,
            SS_OWNERDRAW | WS_GROUP,
            theme::SECTION,
            [176, y, 551, 24],
        )?;
        Ok(())
    }
    unsafe fn caption(&mut self, label: &str, x: i32, y: i32, w: i32) -> Result<()> {
        self.control(w!("STATIC"), label, 0, 0, [x, y + 4, w, 22])?;
        Ok(())
    }
    unsafe fn check(
        &mut self,
        cfg: &Config,
        key: &'static str,
        label: &str,
        default: bool,
        [x, y, w]: [i32; 3],
    ) -> Result<()> {
        let hwnd = self.control(
            w!("BUTTON"),
            label,
            BS_AUTOCHECKBOX as u32 | WS_TABSTOP,
            0,
            [x, y, w, 26],
        )?;
        SendMessageW(hwnd, BM_SETCHECK, cfg.on(key, default) as usize, 0);
        let numeric =
            key.starts_with("自定义_") || key.starts_with("常用路径开关") || key == "悬停提示状态";
        self.fields.push(Field {
            hwnd,
            key,
            kind: Kind::Check { default, numeric },
        });
        Ok(())
    }
    unsafe fn edit(
        &mut self,
        key: &'static str,
        value: &str,
        kind: Kind,
        rect: [i32; 4],
    ) -> Result<()> {
        let mut style = WS_TABSTOP | WS_BORDER | ES_AUTOHSCROLL as u32;
        let multiline = matches!(kind, Kind::Lines | Kind::Ini | Kind::Value(_, Rule::Query));
        if multiline {
            style |= (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32 | WS_VSCROLL;
            if matches!(kind, Kind::Value(_, Rule::Query)) {
                style &= !(ES_AUTOHSCROLL as u32);
            } else {
                style |= WS_HSCROLL;
            }
        }
        if matches!(kind, Kind::Value(_, Rule::Number(0.., _))) {
            style |= ES_NUMBER as u32;
        }
        let class = if multiline {
            w!("RICHEDIT50W")
        } else {
            w!("EDIT")
        };
        let hwnd = self.control(class, "", style, 0, rect)?;
        if multiline {
            // EM_SETTEXTMODE / TM_PLAINTEXT: keep INI and path pastes free of formatting.
            SendMessageW(hwnd, WM_USER + 89, 1, 0);
            // Rich Edit does not emit EN_CHANGE without EM_SETEVENTMASK.
            SendMessageW(hwnd, WM_USER + 69, 0, 1);
        }
        let margin = self.px(5) as isize;
        SendMessageW(hwnd, EM_SETMARGINS, 3, margin | (margin << 16));
        SendMessageW(hwnd, EM_LIMITTEXT, 0, 0);
        if let Kind::Value(_, Rule::Number(low, high)) = kind {
            self.spin(hwnd, low, high, value)?;
        } else if SetWindowTextW(hwnd, wide(value).as_ptr()) == 0 {
            bail!("无法载入编辑内容：{key}");
        }
        self.fields.push(Field { hwnd, key, kind });
        Ok(())
    }
    unsafe fn field(
        &mut self,
        cfg: &Config,
        key: &'static str,
        label: &str,
        default: &'static str,
        rule: Rule,
        [x, y, w]: [i32; 3],
    ) -> Result<()> {
        self.caption(label, x, y, 112)?;
        self.edit(
            key,
            cfg.get(key, default),
            Kind::Value(default, rule),
            [x + 112, y, w - 112, 26],
        )
    }
    unsafe fn combo(
        &mut self,
        items: &[&str],
        style: u32,
        id: i32,
        [x, y, w]: [i32; 3],
    ) -> Result<HWND> {
        let hwnd = self.control(
            w!("COMBOBOX"),
            "",
            style | WS_TABSTOP | WS_VSCROLL,
            id,
            [x, y, w, 210],
        )?;
        for item in items {
            SendMessageW(hwnd, CB_ADDSTRING, 0, wide(item).as_ptr() as isize);
        }
        Ok(hwnd)
    }
    unsafe fn choice(
        &mut self,
        cfg: &Config,
        key: &'static str,
        label: &str,
        items: &[&'static str],
        [x, y, w]: [i32; 3],
    ) -> Result<()> {
        let offset = if label.is_empty() {
            0
        } else {
            self.caption(label, x, y, 112)?;
            112
        };
        let current = cfg.get(key, items[0]);
        let style = if key == "初始文本框内容" {
            CBS_DROPDOWN | CBS_AUTOHSCROLL
        } else {
            CBS_DROPDOWNLIST
        };
        let hwnd = self.combo(items, style as u32, 0, [x + offset, y, w - offset])?;
        let pos = items.iter().position(|s| *s == current).unwrap_or_else(|| {
            SendMessageW(hwnd, CB_ADDSTRING, 0, wide(current).as_ptr() as isize) as usize
        });
        SendMessageW(hwnd, CB_SETCURSEL, pos, 0);
        self.fields.push(Field {
            hwnd,
            key,
            kind: Kind::Value(items[0], Rule::Text),
        });
        Ok(())
    }
    unsafe fn lines(&mut self, cfg: &Config, key: &'static str, rect: [i32; 4]) -> Result<()> {
        self.edit(
            key,
            &cfg.lines(key).collect::<Vec<_>>().join("\r\n"),
            Kind::Lines,
            rect,
        )
    }
    unsafe fn shortcut(&mut self, cfg: &Config, index: usize, label: &str, y: i32) -> Result<()> {
        let default = if index == 5 { "^+{F12}" } else { "" };
        let key = SHORTCUTS[index];
        self.caption(label, 176, y, 112)?;
        self.edit(
            key,
            cfg.value(key).unwrap_or(default),
            Kind::Value(default, Rule::Hotkey),
            [288, y, 341, 26],
        )?;
        self.button("录制", RECORD + index as i32, [639, y, 88, 26])
    }

    unsafe fn render(&mut self, cfg: &Config) -> Result<()> {
        let visible = IsWindowVisible(self.hwnd) != 0;
        let positions = self.take_switch_positions();
        if visible {
            SendMessageW(self.hwnd, WM_SETREDRAW, 0, 0);
        }
        self.preview.take();
        self.menu_preview.take();
        self.layout.page(self.page, self.permanent);
        for child in self.children.drain(self.permanent..) {
            DestroyWindow(child);
        }
        self.codes = Box::default();
        self.fields.clear();
        theme::select(self.hwnd, cfg.get(palette::KEY, palette::DEFAULT));
        self.sync_tabs();
        let editable = !self.search.active() && !matches!(self.page, Page::About | Page::Donate);
        for id in [RESET, APPLY] {
            EnableWindow(GetDlgItem(self.hwnd, id), editable as i32);
        }
        self.edits.boundary();
        self.sync_undo();
        let result = if self.search.active() {
            self.draw_results()
        } else {
            self.draw_page(cfg)
        };
        if visible {
            SendMessageW(self.hwnd, WM_SETREDRAW, 1, 0);
        }
        result?;
        if !self.search.active() {
            match self.page {
                Page::Quick => {
                    self.menu_preview =
                        Some(MenuPreview::new(self.hwnd, cfg, self.quick.selected())?);
                }
                Page::Menu | Page::Appearance => {
                    // A collapsed toolbar would hide the rows whose appearance is being edited.
                    let mut sample = cfg.clone();
                    sample.set("窗口位置", "两侧");
                    self.preview = Some(Preview::new(self.hwnd, &sample)?);
                }
                Page::Buttons | Page::Panel => {
                    self.preview = Some(Preview::new(self.hwnd, cfg)?);
                }
                _ => {}
            }
            if matches!(self.page, Page::Appearance | Page::Menu) {
                self.menu_preview = Some(MenuPreview::new(self.hwnd, cfg, None)?);
            }
        }
        layout::resize(self.hwnd);
        if self.page == Page::Appearance && !self.search.active() {
            self.start_slide(positions);
        }
        if visible {
            RedrawWindow(
                self.hwnd,
                null(),
                null_mut(),
                RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_FRAME,
            );
        }
        Ok(())
    }
    unsafe fn update_menu_preview(&self, draft: &Config) {
        if let Some(preview) = &self.menu_preview {
            let old = preview_inset(self.hwnd);
            preview.update(
                draft,
                if self.page == Page::Quick {
                    self.quick.selected()
                } else {
                    None
                },
            );
            if old != preview_inset(self.hwnd) {
                layout::resize(self.hwnd);
            }
        }
    }

    unsafe fn sync_tabs(&self) {
        for (i, &(page, _)) in PAGES.iter().enumerate() {
            SendMessageW(
                GetDlgItem(self.hwnd, NAV + i as i32),
                BM_SETCHECK,
                (page == self.page && !self.search.active()) as usize,
                0,
            );
        }
        if self.page == Page::Favorites {
            for i in 0..6 {
                let tab = GetDlgItem(self.hwnd, GROUP + i);
                if !tab.is_null() {
                    SendMessageW(tab, BM_SETCHECK, (self.group == i as usize) as usize, 0);
                }
            }
        }
    }
    unsafe fn reset(&self, draft: &mut Config, original: &Config, all: bool) -> bool {
        let raw = self.page == Page::Advanced;
        let prompt = if all {
            "将所有页面恢复为初始设置？自定义常用路径、分组和窗口规则也会重置。\r\n将先把磁盘上的个人配置.ini 备份到程序目录的 backups 文件夹。\r\n跳转历史和使用统计保留。「保存」写入全部页面，「应用」只写入当前页。"
        } else if raw {
            "高级配置包含整份 INI。将整份配置恢复为默认值？保留使用统计，写入前可以撤销。"
        } else {
            "将本页（当前分组）恢复为默认值？其他页面不变，应用或保存后生效。"
        };
        if MessageBoxW(
            self.hwnd,
            wide(prompt).as_ptr(),
            wide(TITLE).as_ptr(),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        ) != IDYES
        {
            return false;
        }
        if all || raw {
            match persistence::reset(crate::home(), original) {
                Ok((defaults, path)) => {
                    *draft = defaults;
                    let text = format!(
                        "原配置已备份到：\r\n{}\r\n\r\n点击「保存」写入全部页面，或点击「应用」只写入当前页。",
                        path.display()
                    );
                    MessageBoxW(
                        self.hwnd,
                        wide(&text).as_ptr(),
                        wide(TITLE).as_ptr(),
                        MB_OK | MB_ICONINFORMATION,
                    );
                }
                Err(e) => {
                    self.error(&format!(
                        "未恢复默认设置。无法将个人配置.ini 备份到 {}：\r\n{e}",
                        crate::home().join("backups").display()
                    ));
                    return false;
                }
            }
        } else {
            let mut defaults = Config::from_text(include_str!("../assets/default.ini"));
            if self.page == Page::Appearance {
                self.widgets.scope.select(draft);
                self.widgets.scope.select(&mut defaults);
            }
            for field in &self.fields {
                let key = field.key;
                match field.kind {
                    Kind::Lines if key == quick_menu::SECTION => {
                        quick_menu::Layout::defaults(&defaults).save(draft)
                    }
                    Kind::Lines => draft.set_lines(
                        key,
                        &defaults.lines(key).map(str::to_owned).collect::<Vec<_>>(),
                    ),
                    Kind::Check { default, numeric } => {
                        draft.set(key, switch(defaults.on(key, default), numeric))
                    }
                    Kind::AutoJump => field.copy_to(&defaults, draft),
                    Kind::Value(..) | Kind::JumpMode => draft.set(key, defaults.get(key, "")),
                    Kind::Ini => unreachable!(),
                }
            }
        }
        true
    }

    // Do not round-trip untouched values through their controls: missing keys, legacy
    // switch spellings, section comments and unknown options must survive editing.
    unsafe fn collect(&self, draft: &mut Config) -> bool {
        // An untouched legacy menu is displayed through a resolved copy. The
        // first edit materializes its independent values in record_field.
        if self.page == Page::Appearance
            && self.widgets.scope == palette::Scope::Menu
            && draft.value(palette::SCOPE).is_none()
        {
            return true;
        }
        if self.page == Page::Quick && !self.search.active() {
            if let Err(err) = quick_menu::Layout::checked(draft) {
                self.error(&format!("{err:#}"));
                self.sync_tabs();
                SetFocus(self.input(quick_menu::SECTION));
                return false;
            }
        }
        for field in &self.fields {
            if let Err(e) = field.apply(draft, &self.widgets) {
                self.sync_tabs();
                self.error(&e.to_string());
                SetFocus(field.hwnd);
                return false;
            }
        }
        true
    }
    unsafe fn error(&self, text: &str) {
        MessageBoxW(
            self.hwnd,
            wide(text).as_ptr(),
            wide(TITLE).as_ptr(),
            MB_OK | MB_ICONWARNING,
        );
    }
    fn input(&self, key: &str) -> HWND {
        self.fields
            .iter()
            .find(|f| f.key == key)
            .map_or(null_mut(), |f| f.hwnd)
    }
    unsafe fn browse(&self, button: i32) -> Result<()> {
        if let Some(path) = choose_path(self.hwnd, button == SDK_BROWSE)? {
            let hwnd = self.input(match button {
                ADD => pages::FAVORITES[self.group].0,
                SDK_BROWSE => sdk::KEY,
                _ => "默认路径",
            });
            if button == ADD {
                append_line(hwnd, &path);
            } else {
                SetWindowTextW(hwnd, wide(&path).as_ptr());
            }
            SetFocus(hwnd);
        }
        Ok(())
    }

    unsafe fn run(
        &mut self,
        mut saved: Config,
        link: &SettingsLink,
        standalone: bool,
    ) -> Result<Exit> {
        let mut draft = saved.clone();
        let original = &mut saved;
        let mut recording: Option<(HWND, HWND)> = None;
        let mut picking = None;
        let mut report = None;
        let mut msg = MSG::default();
        while IsWindow(self.hwnd) != 0 {
            match GetMessageW(&mut msg, null_mut(), 0, 0) {
                -1 => return Err(io::Error::last_os_error().into()),
                0 => {
                    PostQuitMessage(msg.wParam as i32);
                    return Ok(Exit::Cancelled);
                }
                _ => {}
            }
            if self.page == Page::Quick && !self.search.active() {
                match self.quick_event(&msg, &mut draft) {
                    Ok(true) => {
                        self.update_menu_preview(&draft);
                        continue;
                    }
                    Err(error) => {
                        self.error(&format!("{error:#}"));
                        continue;
                    }
                    Ok(false) => {}
                }
            }
            if diagnostics::dispatch(&mut report, &msg) {
                if standalone && report.is_none() && msg.wParam as i32 == IDCANCEL {
                    return Ok(Exit::Cancelled);
                }
                continue;
            }
            if msg.hwnd == self.hwnd {
                if msg.message == SETTINGS_REQUEST
                    && !standalone
                    && report.is_none()
                    && picking.is_none()
                {
                    self.position(msg.lParam as HMONITOR, true)?;
                    if msg.wParam == SettingsEntry::Probe as usize {
                        PostMessageW(self.hwnd, ACTION, PICK_DIAGNOSE as usize, 0);
                    } else if (msg.wParam == SettingsEntry::About as usize
                        || msg.wParam == SettingsEntry::Donate as usize)
                        && self.collect(&mut draft)
                    {
                        self.clear_search();
                        self.page = if msg.wParam == SettingsEntry::Donate as usize {
                            Page::Donate
                        } else {
                            Page::About
                        };
                        self.render(&draft)?;
                    }
                    continue;
                }
                if msg.message == WM_TIMER && msg.wParam == appearance::SLIDE_TIMER {
                    self.tick_slide();
                    continue;
                }
                if msg.message == WM_TIMER && msg.wParam == about::TIMER {
                    match self.update.poll(self.hwnd) {
                        Ok(Some(package)) => {
                            if !self.collect(&mut draft) || draft.text() != original.text() {
                                self.update
                                    .message(self.hwnd, "设置尚未保存，未安装。请先保存再更新。");
                            } else if let Err(e) = package.launch() {
                                self.update
                                    .message(self.hwnd, "更新助手启动失败，当前版本未改变。");
                                self.error(&format!("{e:#}"));
                            } else {
                                return Ok(Exit::Updating);
                            }
                        }
                        Ok(None) => {}
                        Err(e) => self.error(&format!("更新失败，当前版本未改变。\r\n{e:#}")),
                    }
                    continue;
                }
                if msg.message == FIELD_CHANGED {
                    let changed = self
                        .fields
                        .iter()
                        .position(|f| f.hwnd == msg.lParam as HWND);
                    let key = changed.map_or("", |i| self.fields[i].key);
                    let look = self.widgets.scope.fields();
                    if changed.is_none() && msg.lParam != 0 {
                        // A notification from the previous page can still be queued.
                        continue;
                    }
                    if self.page == Page::Appearance
                        && self.preview.is_some()
                        && [look.theme, look.mode, look.style, ""].contains(&key)
                    {
                        self.fill_palette(Some(key));
                    }
                    if let Some(i) = changed {
                        self.record_field(&mut draft, i, msg.wParam);
                    }
                    let visual_edit = self.page == Page::Appearance && changed.is_some();
                    if self.menu_preview.is_some()
                        && (!visual_edit || self.widgets.scope != palette::Scope::Panel)
                    {
                        self.update_menu_preview(&draft);
                    }
                    if let Some(preview) = &self.preview {
                        match key {
                            "界面风格" => self.sync_opacity(),
                            "彩虹外框" => self.sync_marquee(),
                            "窗口位置" => self.sync_panel_fields(),
                            "只显示文件夹名" => self.sync_path_labels(),
                            _ => {}
                        }
                        if self.page == Page::Appearance && key == look.theme {
                            theme::select(self.hwnd, &window_text(msg.lParam as HWND));
                            RedrawWindow(
                                self.hwnd,
                                null(),
                                null_mut(),
                                RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN,
                            );
                        }
                        if visual_edit && self.widgets.scope == palette::Scope::Menu {
                            continue;
                        }
                        let old = preview_inset(self.hwnd);
                        preview.update(key, |cfg| {
                            // Incomplete values during typing keep the last valid preview.
                            if self.page == Page::Appearance
                                && [look.theme, look.mode, look.style].contains(&key)
                            {
                                for name in look.keys() {
                                    cfg.copy_setting(&draft, name, false);
                                }
                            } else if let Some(i) = changed {
                                let _ = self.fields[i].apply(cfg, &self.widgets);
                            }
                        });
                        if old != preview_inset(self.hwnd) {
                            layout::resize(self.hwnd);
                        }
                    }
                    continue;
                }
                if msg.message == SCALE_CHANGED {
                    self.scale = msg.wParam as i32;
                    self.update_fonts()?;
                    layout::resize(self.hwnd);
                    continue;
                }
            }
            if msg.message == WM_MOUSEWHEEL && self.spin_wheel(&msg) {
                self.edits.boundary();
                continue;
            }
            let keydown = matches!(msg.message, WM_KEYDOWN | WM_SYSKEYDOWN);
            let key = msg.wParam as u16;
            if let Some(picker) = picking {
                let clicked = msg.message == WM_LBUTTONDOWN && msg.hwnd == self.hwnd;
                if clicked
                    || GetCapture() != self.hwnd
                    || (keydown && key == VK_ESCAPE)
                    || msg.message == WM_RBUTTONDOWN
                {
                    picking = None;
                    if GetCapture() == self.hwnd {
                        ReleaseCapture();
                    }
                    if !standalone {
                        SetWindowTextW(self.hwnd, wide(TITLE).as_ptr());
                    } else if !clicked {
                        return Ok(Exit::Cancelled);
                    }
                    if clicked {
                        let selected = window_target(msg.pt, self.hwnd, picker);
                        if standalone {
                            ShowWindow(self.hwnd, SW_HIDE);
                            // Centre the report instead of using the prompt's top edge.
                            self.position(
                                MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST),
                                false,
                            )?;
                        }
                        match selected {
                            Ok(target) if picker == PICK_DIAGNOSE => {
                                match diagnostics::Report::open(self, target, &draft) {
                                    Ok(dialog) => report = Some(dialog),
                                    Err(e) => self.error(&format!("无法打开窗口诊断：{e:#}")),
                                }
                            }
                            Ok(target) if picker == jump::PICK => {
                                if let Err(e) = self.jump_action(&mut draft, picker, Some(target)) {
                                    self.error(&e.to_string());
                                }
                            }
                            Ok(target) => {
                                let edit = self.input(if picker == PICK_ALLOW {
                                    "窗口列表1"
                                } else {
                                    "窗口列表2"
                                });
                                append_line(edit, &target.rule());
                                SetFocus(edit);
                            }
                            Err(e) => self.error(&e.to_string()),
                        }
                        if standalone && report.is_none() {
                            return Ok(Exit::Cancelled);
                        }
                        continue;
                    }
                    if (keydown && key == VK_ESCAPE) || msg.message == WM_RBUTTONDOWN {
                        continue;
                    }
                } else if msg.message == WM_MOUSEMOVE {
                    SetCursor(LoadCursorW(null_mut(), IDC_CROSS));
                    continue;
                } else if keydown {
                    continue;
                }
            }
            if let Some((button, edit)) = recording {
                if GetFocus() != button || msg.message == ACTION && msg.hwnd == self.hwnd {
                    recording = None;
                    SetWindowTextW(button, w!("录制"));
                } else if keydown {
                    if key != VK_ESCAPE {
                        let Some(shortcut) = record_key(key) else {
                            continue;
                        };
                        SetWindowTextW(edit, wide(&shortcut).as_ptr());
                    }
                    recording = None;
                    SetWindowTextW(button, w!("录制"));
                    SetFocus(edit);
                    continue;
                }
            }
            if self.search_key(&msg, &draft)? {
                continue;
            }
            let id = if msg.hwnd == self.hwnd && msg.message == ACTION {
                msg.wParam as i32
            } else if keydown
                && key == VK_RETURN
                && self.page == Page::Donate
                && donation::is_card(GetDlgCtrlID(msg.hwnd))
            {
                GetDlgCtrlID(msg.hwnd)
            } else if keydown
                && key == VK_RETURN
                && msg.hwnd == GetDlgItem(self.hwnd, jump::LIST)
                && !msg.hwnd.is_null()
            {
                jump::EDIT
            } else if keydown
                && IsChild(self.hwnd, msg.hwnd) != 0
                && GetKeyState(VK_CONTROL as i32) < 0
                && (key == VK_S || (key == VK_Z && msg.hwnd != GetDlgItem(self.hwnd, SEARCH)))
            {
                if key == VK_S {
                    IDOK
                } else {
                    UNDO
                }
            } else {
                if keydown
                    && key == VK_A
                    && GetKeyState(VK_CONTROL as i32) < 0
                    && self.fields.iter().any(|f| {
                        f.hwnd == msg.hwnd
                            && f.key != xyjump::target::JUMP_RULES
                            && f.key != quick_menu::SECTION
                            && matches!(f.kind, Kind::Value(..) | Kind::Lines | Kind::Ini)
                    })
                {
                    SendMessageW(msg.hwnd, EM_SETSEL, 0, -1);
                    continue;
                }
                if IsDialogMessageW(self.hwnd, &msg) == 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                continue;
            };
            match id {
                IDCANCEL => return Ok(Exit::Cancelled),
                _ if self.page == Page::Donate && donation::is_card(id) => {
                    if let Err(err) = self.enlarge(id) {
                        self.error(&format!("无法放大图片：{err:#}"));
                    }
                }
                APPLY
                    if !self.search.active()
                        && !matches!(self.page, Page::About | Page::Donate) =>
                {
                    if self.collect(&mut draft) {
                        let page = if self.page == Page::Appearance {
                            appearance::project(original, &draft)
                        } else {
                            edits::project(original, &draft, &self.fields)
                        };
                        match persistence::save(original, &page) {
                            Ok(()) => {
                                *original = page;
                                self.edits.boundary();
                                if let Err(e) = link.applied() {
                                    self.error(&format!("本页已写入，但刷新运行设置失败：{e:#}"));
                                }
                            }
                            Err(e) => self.error(&format!("无法应用当前页：{e:#}")),
                        }
                    }
                }
                UNDO => self.undo(&mut draft)?,
                IDOK => {
                    if self.collect(&mut draft) {
                        match persistence::save(original, &draft) {
                            Ok(()) => return Ok(Exit::Saved),
                            Err(e) => self.error(&format!("无法保存个人配置.ini：{e:#}")),
                        }
                    }
                }
                _ if LOOKS.contains(&id) && self.page == Page::Appearance => {
                    let scope = [
                        palette::Scope::Panel,
                        palette::Scope::Menu,
                        palette::Scope::Linked,
                    ][(id - LOOK) as usize];
                    self.switch_look(&mut draft, scope)?;
                }
                appearance::EDIT_MENU if self.page == Page::Quick => {
                    let scope = if palette::Scope::read(&draft) == palette::Scope::Linked {
                        palette::Scope::Linked
                    } else {
                        palette::Scope::Menu
                    };
                    self.switch_look(&mut draft, scope)?;
                }
                _ if SWATCHES.contains(&id) => {
                    let combo = self.input(self.widgets.scope.fields().theme);
                    SendMessageW(combo, CB_SETCURSEL, (id - SWATCH + 1) as usize, 0);
                    PostMessageW(
                        self.hwnd,
                        FIELD_CHANGED,
                        CBN_SELCHANGE as usize,
                        combo as isize,
                    );
                }
                SEARCH => self.filter_settings(&mut draft)?,
                RESULTS => self.open_result(&draft)?,
                RESET | RESET_ALL => {
                    let before = draft.text();
                    if self.reset(&mut draft, original, id == RESET_ALL) {
                        self.edits.checkpoint(self.page, self.group, before, &draft);
                        self.clear_search();
                        self.render(&draft)?;
                    }
                }
                _ if (widgets::PICK..widgets::PICK + 4).contains(&id) => self.pick_color(id),
                SDK_AUTO => self.detect_sdk(),
                about::GITHUB | about::ORIGINAL | about::INSTALL | about::CHECK => {
                    if id == about::INSTALL && draft.text() != original.text() {
                        self.update
                            .message(self.hwnd, "设置尚未保存。请先保存后再更新。");
                        continue;
                    }
                    if let Err(e) = self.update.action(self.hwnd, id) {
                        if id == about::CHECK {
                            self.update.message(self.hwnd, "无法检查更新，请稍后重试。");
                        } else {
                            self.error(&format!("{e:#}"));
                        }
                    }
                }
                BROWSE | ADD | SDK_BROWSE => {
                    if let Err(e) = self.browse(id) {
                        self.error(&format!("无法选择路径：{e}"));
                    }
                }
                jump::ADD | jump::EDIT | jump::DELETE | jump::TOGGLE => {
                    if let Err(e) = self.jump_action(&mut draft, id, None) {
                        self.error(&e.to_string());
                    }
                }
                PICK_ALLOW | PICK_BLOCK | jump::PICK | PICK_DIAGNOSE => {
                    let hint = if id == PICK_DIAGNOSE {
                        if !standalone && !self.collect(&mut draft) {
                            continue;
                        }
                        w!("窗口探测 · 单击文件或文件夹选择窗口，按 Esc 或右键取消")
                    } else {
                        w!("单击目标窗口以添加规则，按 Esc 或右键取消")
                    };
                    SetWindowTextW(self.hwnd, hint);
                    if standalone {
                        diagnostics::show_prompt(self)?;
                    }
                    SetCapture(self.hwnd);
                    if GetCapture() != self.hwnd {
                        if standalone {
                            bail!("无法开始点选，请重试。");
                        }
                        SetWindowTextW(self.hwnd, wide(TITLE).as_ptr());
                        self.error("无法开始点选，请重试。");
                        continue;
                    }
                    picking = Some(id);
                    SetCursor(LoadCursorW(null_mut(), IDC_CROSS));
                }
                _ if (RECORD..RECORD + SHORTCUTS.len() as i32).contains(&id) => {
                    let button = GetDlgItem(self.hwnd, id);
                    SetFocus(button);
                    SetWindowTextW(button, w!("请按组合键…"));
                    recording = Some((button, self.input(SHORTCUTS[(id - RECORD) as usize])));
                }
                _ if (NAV..NAV + PAGES.len() as i32).contains(&id) => {
                    let page = PAGES[(id - NAV) as usize].0;
                    if (page != self.page || self.search.active()) && self.collect(&mut draft) {
                        self.clear_search();
                        self.page = page;
                        self.render(&draft)?;
                    }
                }
                _ if (GROUP..GROUP + 6).contains(&id) => {
                    let group = (id - GROUP) as usize;
                    if self.group != group && self.collect(&mut draft) {
                        self.group = group;
                        self.render(&draft)?;
                        SetFocus(GetDlgItem(self.hwnd, id));
                    }
                }
                _ => {}
            }
        }
        Ok(Exit::Cancelled)
    }
}

fn switch(enabled: bool, numeric: bool) -> &'static str {
    let values = if numeric {
        ["0", "1"]
    } else {
        ["关闭", "开启"]
    };
    values[enabled as usize]
}

fn header(line: &str) -> Option<&str> {
    line.trim()
        .strip_prefix('[')?
        .strip_suffix(']')
        .map(str::trim)
}

impl Field {
    fn copy_to(&self, from: &Config, to: &mut Config) {
        if matches!(self.kind, Kind::AutoJump) {
            for key in jump::AUTO_KEYS {
                to.copy_setting(from, key, false);
            }
        } else {
            to.copy_setting(from, self.key, matches!(self.kind, Kind::Lines));
        }
    }

    unsafe fn apply(&self, cfg: &mut Config, widgets: &widgets::Widgets) -> Result<()> {
        let key = self.key;
        match self.kind {
            Kind::Check { default, numeric } => {
                let checked = SendMessageW(self.hwnd, BM_GETCHECK, 0, 0) != 0;
                if checked != cfg.on(key, default) {
                    cfg.set(key, switch(checked, numeric));
                }
            }
            Kind::AutoJump => {
                let index = SendMessageW(self.hwnd, CB_GETCURSEL, 0, 0) as usize;
                jump::set_auto_mode(cfg, index)?;
            }
            Kind::JumpMode => {
                let mode = jump::selected_mode(self.hwnd)?;
                if mode != xyjump::target::JumpRule::global_mode(cfg) {
                    cfg.set(key, &mode.to_string());
                }
            }
            Kind::Value(default, rule) => {
                let text = window_text(self.hwnd);
                // An auto-filled path is a live hint, not a machine-specific override.
                let value = if matches!(rule, Rule::Sdk) {
                    if GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) != 0 {
                        ""
                    } else {
                        text.trim().trim_matches('"').trim()
                    }
                } else {
                    text.trim()
                };
                // Keep inherited colors dynamic when Windows switches light/dark.
                let value = if widgets.inherited(key, value) {
                    ""
                } else {
                    value
                };
                let current = if matches!(rule, Rule::Hotkey) {
                    cfg.value(key).unwrap_or(default)
                } else {
                    cfg.get(key, default)
                };
                if value == current {
                    return Ok(());
                }
                match rule {
                    Rule::Number(min, max) => {
                        if !widgets::accept_number(
                            key,
                            value,
                            min,
                            max,
                            IsWindowEnabled(self.hwnd) != 0,
                        )? {
                            return Ok(());
                        }
                    }
                    _ if value.is_empty() => {}
                    Rule::Sdk => ensure!(
                        sdk::local_sdk(std::path::Path::new(value)),
                        "请选择本机上已存在的 Everything64.dll 文件，或点击「自动识别」。"
                    ),
                    Rule::Hotkey => ensure!(
                        hotkey(value).is_some(),
                        "「{key}」格式有误。请录制组合键，或输入 ^g、!F2 等格式。"
                    ),
                    Rule::Query => {
                        cfg.set(
                            key,
                            &value.lines().map(str::trim).collect::<Vec<_>>().join(" "),
                        );
                        return Ok(());
                    }
                    Rule::Color => ensure!(
                        crate::colorref(value).is_some(),
                        "「{key}」请使用六位十六进制颜色，或点击选色。"
                    ),
                    Rule::Text => {}
                }
                cfg.set(key, value);
            }
            Kind::Lines | Kind::Ini => {
                // The native rule list projects the draft; accepted row operations
                // already update the section and history together.
                if matches!(key, xyjump::target::JUMP_RULES | quick_menu::SECTION)
                    || SendMessageW(self.hwnd, EM_GETMODIFY, 0, 0) == 0
                {
                    return Ok(());
                }
                let text = window_text(self.hwnd);
                if matches!(self.kind, Kind::Ini) {
                    ensure!(
                        text.lines().any(|line| header(line) == Some("基础配置")),
                        "配置中缺少 [基础配置] 节，请检查后重试。"
                    );
                    let edited = Config::from_text(&text);
                    for section in ["窗口列表1", "窗口列表2"] {
                        validate_rules(section, edited.lines(section))?;
                    }
                    jump::validate(&edited, &text)?;
                    quick_menu::Layout::checked(&edited).map_err(|e| anyhow::anyhow!("{e:#}"))?;
                    *cfg = edited;
                } else {
                    let mut lines = Vec::new();
                    for line in text.lines().map(str::trim).filter(|s| !s.is_empty()) {
                        ensure!(
                            header(line).is_none(),
                            "列表中不能插入 INI 节名。请在「高级配置」页编辑完整配置。"
                        );
                        lines.push(line.to_owned());
                    }
                    if matches!(key, "窗口列表1" | "窗口列表2") {
                        validate_rules(key, lines.iter().map(String::as_str))?;
                    }
                    cfg.set_lines(key, &lines);
                }
                SendMessageW(self.hwnd, EM_SETMODIFY, 0, 0);
            }
        }
        Ok(())
    }
}

unsafe fn window_text(hwnd: HWND) -> String {
    let mut buf = vec![0; GetWindowTextLengthW(hwnd) as usize + 1];
    let len = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
    String::from_utf16_lossy(&buf[..len as usize])
}
unsafe fn append_line(hwnd: HWND, line: &str) {
    let old = window_text(hwnd);
    if old.lines().any(|s| s.trim().eq_ignore_ascii_case(line)) {
        return;
    }
    let sep = if old.is_empty() || old.ends_with('\n') {
        ""
    } else {
        "\r\n"
    };
    let end = GetWindowTextLengthW(hwnd);
    SendMessageW(hwnd, EM_SETSEL, end as usize, end as isize);
    SendMessageW(
        hwnd,
        EM_REPLACESEL,
        1,
        wide(&format!("{sep}{line}")).as_ptr() as isize,
    );
    SendMessageW(hwnd, EM_SCROLLCARET, 0, 0);
}

unsafe fn choose_path(owner: HWND, dll: bool) -> Result<Option<String>> {
    use windows::Win32::{
        Foundation::{ERROR_CANCELLED, HWND as Owner},
        System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER},
        UI::Shell::{
            Common::COMDLG_FILTERSPEC, FileOpenDialog, IFileOpenDialog, FOS_FILEMUSTEXIST,
            FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
        },
    };
    let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
    let options = dlg.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST;
    if dll {
        dlg.SetOptions(options | FOS_FILEMUSTEXIST)?;
        dlg.SetTitle(windows::core::w!("选择 Everything64.dll"))?;
        dlg.SetFileTypes(&[COMDLG_FILTERSPEC {
            pszName: windows::core::w!("Everything 64 位 SDK (Everything64.dll)"),
            pszSpec: windows::core::w!("Everything64.dll"),
        }])?;
    } else {
        dlg.SetOptions(options | FOS_PICKFOLDERS)?;
    }
    if let Err(e) = dlg.Show(Some(Owner(owner))) {
        if e.code() == ERROR_CANCELLED.to_hresult() {
            return Ok(None);
        }
        return Err(e.into());
    }
    let value = dlg.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
    let path = value.to_string();
    CoTaskMemFree(Some(value.0.cast()));
    Ok(Some(path?))
}

fn validate_rules<'a>(section: &str, lines: impl Iterator<Item = &'a str>) -> Result<()> {
    let group = if section == "窗口列表1" {
        "白名单"
    } else {
        "黑名单"
    };
    for (i, line) in lines.enumerate() {
        xyjump::target::validate_window_rule(line)
            .map_err(|e| anyhow::anyhow!("{group}第 {} 条规则：{e}\n{line}", i + 1))?;
    }
    Ok(())
}

unsafe fn window_target(point: POINT, settings: HWND, picker: i32) -> Result<crate::Target> {
    let hwnd = GetAncestor(WindowFromPoint(point), GA_ROOT);
    ensure!(
        !hwnd.is_null() && hwnd != settings,
        "请先将设置窗口移开，再点选目标窗口。"
    );
    let target =
        crate::Target::read(hwnd).ok_or_else(|| anyhow::anyhow!("请点选其他程序的窗口。"))?;
    ensure!(
        picker == PICK_DIAGNOSE || (!target.exe.is_empty() && !target.class.is_empty()),
        "无法读取窗口类名或进程名，请检查访问权限。"
    );
    Ok(target)
}

unsafe fn record_key(key: u16) -> Option<String> {
    let mut s = String::new();
    let down = |vk: u16| GetKeyState(vk as i32) < 0;
    if down(VK_CONTROL) {
        s.push('^');
    }
    if down(VK_MENU) {
        s.push('!');
    }
    if down(VK_SHIFT) {
        s.push('+');
    }
    if down(VK_LWIN) || down(VK_RWIN) {
        s.push('#');
    }
    let name = match key {
        VK_A..=VK_Z | VK_0..=VK_9 => (key as u8 as char).to_ascii_lowercase().to_string(),
        VK_F1..=VK_F24 => format!("F{}", key - VK_F1 + 1),
        VK_NUMPAD0..=VK_NUMPAD9 => format!("Numpad{}", key - VK_NUMPAD0),
        _ => match key {
            VK_SPACE => "Space",
            VK_TAB => "Tab",
            VK_RETURN => "Enter",
            VK_HOME => "Home",
            VK_END => "End",
            VK_PRIOR => "PgUp",
            VK_NEXT => "PgDn",
            VK_INSERT => "Insert",
            VK_DELETE => "Delete",
            VK_UP => "Up",
            VK_DOWN => "Down",
            VK_LEFT => "Left",
            VK_RIGHT => "Right",
            VK_BACK => "Backspace",
            VK_APPS => "AppsKey",
            _ => return None,
        }
        .to_owned(),
    };
    s.push_str(&name);
    Some(s)
}
