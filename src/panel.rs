mod composite;
mod dropdown;
mod model;
mod position;
pub(crate) mod preview;
mod view;
pub use preview::Preview;

use crate::{
    config::{Config, Entry},
    items::{custom_slots, Change, Item, Source},
    wide, Groups,
};
use anyhow::{ensure, Result};
use model::{Command, Model};
pub use position::coordinate;
use position::Follow;
use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::VecDeque,
    io,
    mem::size_of,
    ptr::{null, null_mut},
    rc::Rc,
    time::{Duration, Instant},
};
use view::{Hit, Style, View};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        Graphics::{
            Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE},
            Gdi::*,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::{
                InitCommonControlsEx, SetWindowTheme, EM_GETSEL, EM_SETCUEBANNER, EM_SETSEL,
                ICC_WIN95_CLASSES, INITCOMMONCONTROLSEX, TOOLTIPS_CLASSW, TTF_ABSOLUTE, TTF_TRACK,
                TTF_TRANSPARENT, TTM_ADDTOOLW, TTM_SETMAXTIPWIDTH, TTM_TRACKACTIVATE,
                TTM_TRACKPOSITION, TTM_UPDATETIPTEXTW, TTS_ALWAYSTIP, TTS_NOPREFIX, TTTOOLINFOW,
                WM_MOUSELEAVE,
            },
            HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow},
            Input::KeyboardAndMouse::*,
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
};

const BORDER_TIMER: usize = 0x584a;

#[derive(Debug)]
pub enum Action {
    Close,
    Failed(String),
    Execute(String),
    Copy(String),
    Paste(String),
    Open(String),
    Create(Source),
    Manage(Item, Change),
    Default(String),
    Block,
    Exclude,
    Include,
    Settings,
    Search(String),
    Refresh,
    More,
    HoverMore,
}

pub struct Panel {
    ui: Rc<Ui>,
    _movement: Option<position::MovementHook>,
    tip: Option<Tooltip>,
    _icons: crate::icon::WindowIcons,
}

// The procedure never receives &mut Panel. GWLP_USERDATA points to this stable
// allocation, and a dispatch holds its own Rc across nested modal message loops.
// Mutable borrows end before any call that can synchronously send window messages.
struct Ui {
    hwnd: HWND,
    edit: HWND,
    target: HWND,
    hover_enter: Cell<bool>,
    keyboard_cursor: Cell<Option<(i32, i32)>>,
    global: bool,
    preview: Option<preview::Dock>,
    data: RefCell<Model>,
    view: RefCell<View>,
    dropdown: OnceCell<dropdown::Dropdown>,
    hover_enabled: Cell<bool>,
    hover_button: Cell<Hit>,
    pending_hover: Cell<Option<Instant>>,
    pressed_paste: Cell<Option<usize>>,
    hover_refresh: Cell<bool>,
    open_search: Cell<bool>,
    events: RefCell<VecDeque<Action>>,
    closed: Cell<bool>,
    failure: Cell<Option<String>>,
    destroyed: Cell<bool>,
    theme_changed: Cell<bool>,
    tip_changed: Cell<bool>,
    manual_layout: Cell<bool>,
    target_drag: Cell<bool>,
    deferred_paint: Cell<bool>,
    animating: Cell<bool>,
    per_pixel: Cell<bool>,
    caret: Cell<bool>,
    follow: Cell<Option<Follow>>,
}

fn hover_mode(cfg: &Config) -> bool {
    cfg.get("按钮展开方式", "点击展开") == "划过展开"
}

fn main_view(style: Style, toolbar: bool) -> View {
    if toolbar {
        View::toolbar(style)
    } else {
        View::new(style)
    }
}

impl Panel {
    pub fn new(target: HWND, global: bool, cfg: &Config, groups: Groups) -> Result<Self> {
        Self::create(target, global, cfg, groups, false)
    }

    fn create(
        target: HWND,
        global: bool,
        cfg: &Config,
        groups: Groups,
        preview: bool,
    ) -> Result<Self> {
        let follow = Follow::new(target, cfg);
        unsafe {
            let instance = GetModuleHandleW(null());
            let class = WNDCLASSW {
                style: CS_DBLCLKS,
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                lpszClassName: w!("XYJump.Panel"),
                ..Default::default()
            };
            ensure!(
                RegisterClassW(&class) != 0 || GetLastError() == ERROR_CLASS_ALREADY_EXISTS,
                "注册常驻窗口失败：{}",
                io::Error::last_os_error()
            );
            InitCommonControlsEx(&INITCOMMONCONTROLSEX {
                dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
                dwICC: ICC_WIN95_CLASSES,
            });
            let title = if preview {
                w!("快速跳转 · 样式预览")
            } else if global {
                w!("快速跳转 · 全局")
            } else {
                w!("常用路径跳转")
            };
            let ex = if preview {
                WS_EX_NOACTIVATE | WS_EX_TRANSPARENT
            } else {
                0
            };
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | ex,
                class.lpszClassName,
                title,
                WS_POPUP | WS_CLIPCHILDREN | if preview { WS_DISABLED } else { 0 },
                follow.origin.x,
                follow.origin.y,
                1,
                1,
                // WS_POPUP uses this as its owner, not as a child coordinate
                // space. Windows keeps the panel above the picker even while
                // the GUI thread is waiting for the shell to finish navigating.
                if global { null_mut() } else { target },
                null_mut(),
                instance,
                null(),
            );
            ensure!(
                !hwnd.is_null(),
                "创建常驻窗口失败：{}",
                io::Error::last_os_error()
            );
            let edit = CreateWindowExW(
                0,
                w!("EDIT"),
                w!(""),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | ES_AUTOHSCROLL as u32,
                0,
                0,
                1,
                1,
                hwnd,
                null_mut(),
                instance,
                null(),
            );
            if edit.is_null() {
                let e = io::Error::last_os_error();
                DestroyWindow(hwnd);
                return Err(e.into());
            }
            SendMessageW(edit, EM_SETCUEBANNER, 1, w!("搜索路径…") as isize);
            let style = Style::read(cfg, GetDpiForWindow(hwnd));
            let ui = Rc::new(Ui {
                hwnd,
                edit,
                target,
                hover_enter: Cell::new(false),
                keyboard_cursor: Cell::new(None),
                global,
                preview: preview.then_some(preview::Dock {
                    owner: target,
                    size: Cell::new(SIZE {
                        cx: follow.width,
                        cy: follow.height,
                    }),
                }),
                data: RefCell::new(if preview {
                    Model::new(cfg, groups)
                } else {
                    Model::loading(cfg, groups)
                }),
                view: RefCell::new(main_view(
                    style,
                    !global && cfg.get("窗口位置", "两侧") == "上下",
                )),
                dropdown: OnceCell::new(),
                hover_enabled: Cell::new(!global && !preview && hover_mode(cfg)),
                hover_button: Cell::new(Hit::Empty),
                pending_hover: Cell::new(None),
                pressed_paste: Cell::new(None),
                hover_refresh: Cell::new(false),
                open_search: Cell::new(false),
                events: RefCell::new(VecDeque::new()),
                closed: Cell::new(false),
                failure: Cell::new(None),
                destroyed: Cell::new(false),
                theme_changed: Cell::new(false),
                tip_changed: Cell::new(false),
                manual_layout: Cell::new(false),
                target_drag: Cell::new(false),
                deferred_paint: Cell::new(false),
                animating: Cell::new(false),
                per_pixel: Cell::new(false),
                caret: Cell::new(false),
                follow: Cell::new(Some(follow)),
            });
            let tip = (!preview).then(|| Tooltip::new(hwnd));
            let mut panel = Self {
                _movement: if preview {
                    None
                } else {
                    position::MovementHook::new(&ui)
                },
                ui,
                tip,
                _icons: crate::icon::WindowIcons::attach(hwnd),
            };
            let raw = Rc::into_raw(panel.ui.clone());
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize);
            if GetWindowLongPtrW(hwnd, GWLP_USERDATA) != raw as isize {
                drop(Rc::from_raw(raw));
                anyhow::bail!("初始化常驻窗口失败：{}", io::Error::last_os_error());
            }
            panel.ui.apply_style();
            if !preview {
                panel.place();
            }
            panel.ui.refresh(true);
            if !preview {
                UpdateWindow(hwnd);
            }
            Ok(panel)
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.ui.hwnd
    }

    pub(crate) fn hover_more(&self, cfg: &Config) -> crate::menu::Command {
        let ui = &self.ui;
        let hit = ui.hover_button.get();
        if !ui.hover_enabled.get() || ui.cursor_hit() != hit || !ui.is_more(hit) {
            return crate::menu::Command::Close;
        }
        let Some(button) = ui.menu_anchor(hit) else {
            return crate::menu::Command::Close;
        };
        let chosen = crate::menu::more(ui.hwnd, cfg, !ui.global, Some(button));
        ui.menu_closed(hit);
        chosen
    }

    pub fn contains_live(&self, source: Source, path: &str) -> bool {
        self.ui.data.borrow().has_live_path(source, path)
    }

    pub fn focus(&self) {
        unsafe {
            SetForegroundWindow(self.ui.hwnd);
            SetFocus(self.ui.edit);
            SendMessageW(self.ui.edit, EM_SETSEL, 0, -1);
        }
    }

    fn place(&mut self) {
        self.ui.manual_layout.set(false);
        self.ui.sync_position(false);
        self.ui.resize();
    }

    pub(crate) fn finish_initial(&mut self, entries: &[Entry]) {
        if self.ui.data.borrow_mut().finish_initial(entries) {
            self.ui.refresh(true);
        }
    }

    pub(crate) fn update_current(&mut self, entries: &[Entry]) {
        if self.ui.data.borrow_mut().update_current(entries) {
            self.ui.refresh(false);
        }
    }

    pub fn update(&mut self, cfg: &Config, groups: Groups) {
        let reposition = {
            let data = self.ui.data.borrow();
            [
                "窗口位置",
                "窗口初始坐标x",
                "窗口初始坐标y",
                "工具栏水平偏移",
                "工具栏垂直偏移",
                "窗口初始宽度",
                "窗口初始高度",
                "界面风格",
                "隐藏标题栏",
                "彩虹外框",
            ]
            .iter()
            .any(|key| data.cfg.get(key, "") != cfg.get(key, ""))
        };
        let hover = !self.ui.global && self.ui.preview.is_none() && hover_mode(cfg);
        if self.ui.hover_enabled.replace(hover) != hover || reposition {
            self.ui.hover_button.set(Hit::Empty);
            self.ui.pending_hover.set(None);
        }
        let previous_group = self.ui.data.borrow().active;
        self.ui.data.borrow_mut().update(cfg, groups);
        self.ui.restyle(unsafe { GetDpiForWindow(self.ui.hwnd) });
        if reposition {
            self.ui.follow.set(Some(Follow::new(self.ui.target, cfg)));
            self.place();
        }
        let group_changed = previous_group != self.ui.data.borrow().active;
        self.ui.refresh(group_changed);
    }

    pub fn sample_drag(&self) -> bool {
        self.ui.target_drag.get() && self.ui.sync_position(true)
    }

    // Keep the regular host timer as a watchdog for cancelled native drags.
    pub fn still_dragging(&self) -> bool {
        let ui = &self.ui;
        if !ui.target_drag.get() {
            return false;
        }
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let tid = unsafe { GetWindowThreadProcessId(ui.target, null_mut()) };
        if tid != 0
            && unsafe { GetGUIThreadInfo(tid, &mut info) != 0 }
            && info.hwndMoveSize == ui.target
        {
            return true;
        }
        ui.finish_drag();
        false
    }

    pub fn tick(&mut self) -> Option<Action> {
        if self.ui.closed.get() || !self.ui.sync_position(false) {
            return Some(self.ui.failure.take().map_or(Action::Close, Action::Failed));
        }
        if self.ui.theme_changed.replace(false) {
            self.ui.restyle(unsafe { GetDpiForWindow(self.ui.hwnd) });
        }
        self.ui.search(false);
        self.ui.tick_list();
        self.ui.sync_hover_enter();
        if let Some(tip) = &mut self.tip {
            tip.tick(&self.ui);
        }
        // A sweep requests at most the last group's refresh. Never discard
        // an explicit F5 or click when crossing another button before this tick.
        let action = self.ui.events.borrow_mut().pop_front();
        if matches!(action, None | Some(Action::Refresh)) && self.ui.hover_refresh.replace(false) {
            return Some(Action::Refresh);
        }
        action
    }

    pub fn results(
        &mut self,
        query: &str,
        rows: Vec<Entry>,
        status: crate::sources::everything::Status,
        elapsed: Duration,
    ) {
        let accepted = self
            .ui
            .data
            .borrow_mut()
            .results(query, rows, status, elapsed);
        if accepted {
            self.ui.refresh(false);
        }
    }

    pub fn message(&mut self, msg: &MSG) -> bool {
        let ui = &self.ui;
        if ui.closed.get() {
            return false;
        }
        if msg.hwnd != ui.hwnd
            && msg.hwnd != ui.edit
            && !ui.dropdown.get().is_some_and(|d| msg.hwnd == d.hwnd)
        {
            return false;
        }
        if msg.message == WM_MOUSEWHEEL || msg.message == WM_MOUSEHWHEEL {
            ui.wheel(msg.message, msg.wParam, msg.lParam);
            return true;
        }
        if msg.hwnd == ui.edit
            && msg.message == WM_LBUTTONDOWN
            && !ui.expanded()
            && ui.view.borrow().is_toolbar()
            && !ui.data.borrow().query.is_empty()
        {
            ui.expand();
            ui.refresh(false);
        }
        if msg.message != WM_KEYDOWN {
            return false;
        }
        let key = msg.wParam as u16;
        let ctrl = pressed(VK_CONTROL);
        let shift = pressed(VK_SHIFT);
        match key {
            VK_ESCAPE if ui.expanded() || ui.open_search.get() => ui.collapse(),
            VK_ESCAPE => ui.closed.set(true),
            VK_RETURN => {
                if msg.lParam & (1 << 30) == 0 {
                    // Activating the owned panel may queue the key before the
                    // corresponding mouse move. Preserve explicit arrow-key selection.
                    if ui.keyboard_cursor.get().is_none() {
                        let hit = ui.cursor_hit();
                        ui.rows().borrow_mut().hover = hit;
                    }
                    ui.enter();
                }
            }
            VK_TAB => ui.cycle(shift),
            VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT => ui.navigate(key),
            VK_HOME | VK_END if ctrl || ui.data.borrow().query.is_empty() => ui.navigate(key),
            VK_APPS => ui.context(None),
            VK_F10 if shift => ui.context(None),
            VK_F5 => ui.push(Action::Refresh),
            VK_F if ctrl => self.focus(),
            VK_A if ctrl => unsafe {
                SendMessageW(ui.edit, EM_SETSEL, 0, -1);
            },
            VK_C if ctrl => {
                let selection = unsafe { SendMessageW(ui.edit, EM_GETSEL, 0, 0) as u32 };
                if selection >> 16 != selection & 0xffff {
                    return false;
                }
                ui.with_path(Action::Copy);
            }
            _ => return false,
        }
        true
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        if !self.ui.destroyed.get() {
            unsafe {
                DestroyWindow(self.ui.hwnd);
            }
        }
    }
}

fn pressed(key: u16) -> bool {
    unsafe { GetKeyState(key as i32) < 0 }
}
fn point(l: LPARAM) -> POINT {
    POINT {
        x: l as i16 as i32,
        y: (l >> 16) as i16 as i32,
    }
}
fn client(hwnd: HWND, mut p: POINT) -> POINT {
    unsafe {
        ScreenToClient(hwnd, &mut p);
    }
    p
}

impl Ui {
    // Never unwind into a Win32 callback. Retire only this panel, and report
    // the fault from the host timer rather than reentering a window procedure.
    fn callback<T: Default>(&self, work: impl FnOnce() -> T) -> T {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)) {
            Ok(value) => value,
            Err(payload) => {
                self.closed.set(true);
                self.target_drag.set(false);
                let detail = payload
                    .downcast_ref::<String>()
                    .map(String::as_str)
                    .or_else(|| payload.downcast_ref::<&str>().copied())
                    .unwrap_or("未知异常");
                self.failure
                    .set(Some(format!("跳转窗口异常，已关闭该面板：{detail}")));
                T::default()
            }
        }
    }

    unsafe fn sync_animation(&self, visible: bool) {
        let enabled = visible && self.view.borrow().style.marquee;
        if enabled == self.animating.get() {
            return;
        }
        if enabled {
            self.animating
                .set(SetTimer(self.hwnd, BORDER_TIMER, 33, None) != 0);
        } else {
            KillTimer(self.hwnd, BORDER_TIMER);
            self.animating.set(false);
        }
    }

    unsafe fn animate(&self) {
        if !self.animating.get() || self.target_drag.get() {
            return;
        }
        if IsWindowVisible(self.hwnd) == 0 {
            self.sync_animation(false);
            return;
        }
        if self.per_pixel.get() {
            self.present(self.hwnd, null_mut(), false, null());
        } else {
            let dc = GetDC(self.hwnd);
            if !dc.is_null() {
                self.present(self.hwnd, dc, false, null());
                ReleaseDC(self.hwnd, dc);
            }
        }
        if let Some(list) = self.visible_list() {
            self.present(list.hwnd, null_mut(), false, null());
        }
    }

    unsafe fn paint(&self, hwnd: HWND) {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        // Pair BeginPaint/EndPaint even if rendering fails mid-frame.
        self.callback(|| {
            let surface = self.surface(hwnd);
            let editing = hwnd == self.hwnd && GetFocus() == self.edit;
            if !surface.borrow_mut().render(
                &self.data.borrow(),
                editing,
                self.global,
                self.preview.is_some(),
            ) {
                return;
            }
            if hwnd == self.hwnd && self.per_pixel.get() {
                surface
                    .borrow()
                    .print_edit(self.edit, editing && self.caret.get());
            }
            self.present(hwnd, dc, true, null());
        });
        EndPaint(hwnd, &ps);
    }

    fn push(&self, action: Action) {
        // A hover-opened list deliberately leaves focus in the picker. Once
        // the user commits a row, use the same focus handoff as a button click:
        // releasing the hover hotkey must not leave Enter in the filename edit.
        if matches!(action, Action::Execute(_)) && self.view.borrow().is_toolbar() {
            unsafe {
                if GetForegroundWindow() == self.target {
                    SetForegroundWindow(self.hwnd);
                }
            }
        }
        if matches!(
            action,
            Action::Execute(_)
                | Action::Paste(_)
                | Action::Open(_)
                | Action::More
                | Action::HoverMore
                | Action::Settings
                | Action::Create(_)
                | Action::Manage(_, Change::Edit)
        ) {
            self.collapse();
        }
        self.events.borrow_mut().push_back(action);
    }
    fn redraw(&self) {
        unsafe {
            InvalidateRect(self.hwnd, null(), 0);
            if let Some(list) = self.visible_list() {
                InvalidateRect(list.hwnd, null(), 0);
            }
        }
    }

    fn finish_drag(&self) {
        self.target_drag.set(false);
        if self.deferred_paint.replace(false) && !self.destroyed.get() {
            unsafe {
                RedrawWindow(
                    self.hwnd,
                    null(),
                    null_mut(),
                    RDW_INVALIDATE | RDW_FRAME | RDW_ALLCHILDREN,
                );
            }
        }
    }

    fn sync_position(&self, event: bool) -> bool {
        // SetWindowPos may deliver nested WinEvents. Leave no mutable borrow
        // across Win32 calls; the next notification reads the latest rectangle.
        let Some(mut follow) = self.follow.take() else {
            return true;
        };
        let keep = !self.closed.get() && follow.sync(self, event);
        self.follow.set(Some(follow));
        keep
    }

    fn apply_style(&self) {
        let (flags, alpha, dark, font, rounded, cue) = {
            let v = self.view.borrow();
            (
                if v.is_toolbar() {
                    WS_POPUP | WS_CLIPCHILDREN
                } else {
                    v.style.flags()
                },
                v.style.alpha,
                v.style.dark as i32,
                v.font(),
                v.style.frame_diameter() > 0,
                v.style.cue_color(),
            )
        };
        unsafe {
            let old = GetWindowLongW(self.hwnd, GWL_STYLE) as u32;
            SetWindowLongW(
                self.hwnd,
                GWL_STYLE,
                (flags | (old & (WS_VISIBLE | WS_DISABLED))) as i32,
            );
            self.configure_layer(rounded, alpha);
            DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                (&dark as *const i32).cast(),
                4,
            );
            SetWindowTheme(
                self.edit,
                if dark != 0 {
                    w!("DarkMode_Explorer")
                } else {
                    w!("Explorer")
                },
                null(),
            );
            if let Some(color) = cue {
                SetWindowSubclass(self.edit, Some(search_cue), 1, color as usize);
            } else {
                RemoveWindowSubclass(self.edit, Some(search_cue), 1);
            }
            SendMessageW(self.edit, WM_SETFONT, font as usize, 1);
            SetWindowPos(
                self.hwnd,
                null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE
                    | SWP_NOSIZE
                    | SWP_NOZORDER
                    | SWP_NOOWNERZORDER
                    | SWP_NOACTIVATE
                    | SWP_FRAMECHANGED,
            );
            self.sync_animation(IsWindowVisible(self.hwnd) != 0);
        }
    }

    fn restyle(&self, dpi: u32) {
        let toolbar = !self.global && self.data.borrow().cfg.get("窗口位置", "两侧") == "上下";
        let next = Style::read(&self.data.borrow().cfg, dpi);
        if self.view.borrow().style == next && self.view.borrow().is_toolbar() == toolbar {
            return;
        }
        self.collapse();
        let old = self.view.replace(main_view(next, toolbar));
        if let Some(list) = self.dropdown.get() {
            list.view
                .replace(View::dropdown(Style::read(&self.data.borrow().cfg, dpi)));
        }
        self.apply_style();
        drop(old);
        self.resize();
        self.refresh(false);
    }

    fn resize(&self) {
        let mut r = RECT::default();
        unsafe {
            GetClientRect(self.hwnd, &mut r);
        }
        self.view.borrow_mut().resize(r.right, r.bottom);
        self.position_edit();
        self.place_list(false);
        self.tip_changed.set(true);
        self.redraw();
    }

    fn position_edit(&self) {
        let edit = self.view.borrow().edit();
        unsafe {
            SetWindowPos(
                self.edit,
                null_mut(),
                edit.x,
                edit.y,
                edit.w,
                edit.h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    fn refresh(&self, reset: bool) {
        // The tab strip gains or loses a row when the visible categories change.
        let hovered = matches!(self.rows().borrow().hover, Hit::Row(_));
        self.view.borrow_mut().measure(&self.data.borrow(), reset);
        self.position_edit();
        if let Some(list) = self.visible_list() {
            list.view.borrow_mut().measure(&self.data.borrow(), reset);
            self.place_list(false);
        }
        if hovered {
            let hit = self.cursor_hit();
            self.rows().borrow_mut().hover = hit;
        }
        self.sync_hover_enter();
        self.tip_changed.set(true);
        self.redraw();
    }

    fn input(&self) {
        self.data.borrow_mut().cancel_initial();
        let text = unsafe {
            let length = GetWindowTextLengthW(self.edit) + 1;
            let mut buf = vec![0u16; length as usize];
            let n = GetWindowTextW(self.edit, buf.as_mut_ptr(), length);
            String::from_utf16_lossy(&buf[..n as usize])
        };
        if text.is_empty() && self.view.borrow().style.cue_color().is_some() {
            unsafe { InvalidateRect(self.edit, null(), 0) };
        }
        let text = text.trim();
        if self.data.borrow().query == text {
            return;
        }
        self.data.borrow_mut().changed(text.to_owned());
        if self.view.borrow().is_toolbar() {
            if text.is_empty() {
                self.collapse();
            } else {
                self.open_search.set(true);
            }
        }
        self.events
            .borrow_mut()
            .retain(|a| !matches!(a, Action::Search(_)));
        self.search(false);
        self.redraw();
    }

    fn search(&self, immediate: bool) {
        {
            let mut data = self.data.borrow_mut();
            let Some(deadline) = data.deadline else {
                return;
            };
            if !immediate && Instant::now() < deadline {
                return;
            }
            data.search();
            if data.awaiting {
                self.push(Action::Search(data.query.clone()));
            }
        }
        if self.open_search.replace(false) {
            self.expand();
        }
        self.refresh(true);
    }

    fn with_path(&self, action: fn(String) -> Action) {
        if let Some(path) = self.data.borrow().path() {
            self.push(action(path.to_owned()));
        }
    }

    // Passive hit testing must never arm, highlight or display a tooltip for
    // Paste in hover mode. Actual clicks use the unfiltered geometry.
    fn passive_hit(&self, hit: Hit) -> Hit {
        if self.hover_enabled.get() {
            if let Hit::Button(i) = hit {
                if self
                    .data
                    .borrow()
                    .buttons
                    .get(i)
                    .is_some_and(|b| b.command == Command::Paste)
                {
                    return Hit::Empty;
                }
            }
        }
        hit
    }

    fn cursor_hit(&self) -> Hit {
        let mut point = POINT::default();
        let hwnd = unsafe {
            if GetCursorPos(&mut point) == 0 {
                return Hit::Empty;
            }
            WindowFromPoint(point)
        };
        if hwnd != self.hwnd && !self.visible_list().is_some_and(|d| d.hwnd == hwnd) {
            return Hit::Empty;
        }
        self.passive_hit(self.surface(hwnd).borrow().hit(client(hwnd, point)))
    }

    // An automatically shown panel does not take focus from the dialog. Only
    // reserve plain Enter while the related dialog is active and a row is hot.
    fn sync_hover_enter(&self) {
        let bind = !self.global
            && self.preview.is_none()
            && matches!(self.rows().borrow().hover, Hit::Row(_))
            && unsafe { GetForegroundWindow() == self.target && IsWindowVisible(self.hwnd) != 0 };
        if self.hover_enter.get() == bind {
            return;
        }
        unsafe {
            if bind {
                self.hover_enter
                    .set(RegisterHotKey(self.hwnd, 1, MOD_NOREPEAT, VK_RETURN as u32) != 0);
            } else {
                UnregisterHotKey(self.hwnd, 1);
                self.hover_enter.set(false);
            }
        }
    }

    fn enter(&self) {
        self.search(true);
        if self.view.borrow().is_toolbar() && !self.expanded() {
            if self.data.borrow().query.is_empty() {
                self.jump_active();
            } else {
                self.expand();
                self.refresh(false);
            }
            return;
        }
        let hover = self.rows().borrow().hover;
        if let Hit::Row(i) = hover {
            self.select(i);
        }
        self.activate();
    }

    fn jump_active(&self) {
        if let Some(path) = self.data.borrow().active_path() {
            self.push(Action::Execute(path.to_owned()));
        }
    }

    fn activate(&self) {
        let action = if pressed(VK_SHIFT) {
            Action::Copy
        } else if pressed(VK_CONTROL) {
            Action::Open
        } else if !self.global {
            Action::Execute
        } else if self
            .data
            .borrow()
            .cfg
            .get("全局性菜单项功能", "复制到剪切板")
            == "直接打开"
        {
            Action::Open
        } else {
            Action::Copy
        };
        self.with_path(action);
    }

    fn navigate(&self, key: u16) {
        self.data.borrow_mut().cancel_initial();
        self.search(true);
        if self.view.borrow().is_toolbar() && !self.expanded() {
            self.expand();
            self.refresh(false);
        }
        let page = self.rows().borrow().page() as usize;
        let next = {
            let data = self.data.borrow();
            let n = data.len();
            if n == 0 {
                return;
            }
            let row = data.selected.unwrap_or(0);
            match key {
                VK_UP => {
                    if row == 0 {
                        n - 1
                    } else {
                        row - 1
                    }
                }
                VK_DOWN => data.selected.map_or(0, |i| (i + 1) % n),
                VK_PRIOR => row.saturating_sub(page),
                VK_NEXT => (row + page).min(n - 1),
                VK_END => n - 1,
                _ => 0,
            }
        };
        // Windows can send WM_MOUSEMOVE after a repaint without any physical
        // movement. A stationary pointer must not undo a keyboard selection.
        let mut cursor = POINT::default();
        let known = unsafe { GetCursorPos(&mut cursor) != 0 };
        self.keyboard_cursor
            .set(known.then_some((cursor.x, cursor.y)));
        self.select(next);
    }

    fn select(&self, index: usize) {
        {
            let mut data = self.data.borrow_mut();
            data.cancel_initial();
            data.selected = Some(index);
        }
        let mut view = self.rows().borrow_mut();
        view.reveal(index);
        view.hover = Hit::Empty;
        drop(view);
        self.sync_hover_enter();
        self.tip_changed.set(true);
        self.redraw();
    }

    fn cycle(&self, reverse: bool) {
        let next = {
            let data = self.data.borrow();
            let n = data.buttons.len();
            let current = data
                .buttons
                .iter()
                .position(|b| b.command == Command::Group(data.active))
                .unwrap_or(if reverse { 0 } else { n.saturating_sub(1) });
            (1..=n).find_map(|step| {
                let i = if reverse {
                    (current + n - step) % n
                } else {
                    (current + step) % n
                };
                match data.buttons[i].command {
                    Command::Group(g) => Some(g),
                    _ => None,
                }
            })
        };
        if let Some(g) = next {
            self.group(g, true);
        }
    }

    fn group(&self, group: usize, focus: bool) {
        let toolbar = self.view.borrow().is_toolbar();
        let (changed, hover_refresh) = {
            let mut data = self.data.borrow_mut();
            data.cancel_initial();
            let changed = data.active != group || !data.query.is_empty();
            // Re-entering a visible group must not disturb a selection or scroll.
            if !changed && !focus && (!toolbar || self.expanded()) {
                return;
            }
            if changed {
                data.active = group;
                data.query.clear();
                data.search();
            }
            // The folder watcher already maintains Current and its union.
            let hover_refresh = !focus
                && (group == 4 || (matches!(group, 0 | 3) && !data.cfg.on("列表自动刷新", true)));
            (changed, hover_refresh)
        };
        self.open_search.set(false);
        self.pending_hover.set(None);
        self.keyboard_cursor.set(None);
        self.hover_refresh.set(hover_refresh);
        self.events.borrow_mut().retain(|a| match a {
            Action::Search(_) => false,
            Action::Refresh => !focus,
            _ => true,
        });
        unsafe {
            if GetWindowTextLengthW(self.edit) != 0 {
                SetWindowTextW(self.edit, w!(""));
            }
            if focus {
                SetFocus(self.edit);
            }
        }
        // Group changes don't alter the toolbar's controls or the edit bounds.
        // Only measure the surface that actually displays the new rows.
        if toolbar {
            self.expand();
            if let Some(list) = self.visible_list() {
                list.view.borrow_mut().measure(&self.data.borrow(), changed);
                self.place_list(true);
            }
        } else if changed {
            self.view.borrow_mut().measure(&self.data.borrow(), true);
            if !focus {
                let hit = self.cursor_hit();
                self.view.borrow_mut().hover = hit;
            }
        }
        self.sync_hover_enter();
        self.tip_changed.set(true);
        unsafe {
            InvalidateRect(self.hwnd, null(), 0);
            if !focus {
                UpdateWindow(self.hwnd);
            }
        }
        if focus {
            self.push(Action::Refresh);
        }
    }

    fn click(&self, hwnd: HWND, p: POINT, double: bool) {
        let hit = self.surface(hwnd).borrow().hit(p);
        self.pending_hover.set(None);
        if self.hover_enabled.get() && hwnd == self.hwnd {
            self.hover_button.set(hit);
        }
        self.tip_changed.set(true);
        match hit {
            Hit::Close => self.closed.set(true),
            Hit::More => self.push(Action::More),
            Hit::Clear => unsafe {
                SetWindowTextW(self.edit, w!(""));
                SetFocus(self.edit);
            },
            Hit::Edit => unsafe {
                SetFocus(self.edit);
            },
            Hit::Arrow(dir) => {
                let mut view = self.view.borrow_mut();
                let by = view.style.px(80) * dir;
                view.shift_tabs(by);
                drop(view);
                self.redraw();
            }
            Hit::ActivePath => self.jump_active(),
            Hit::Overflow => self.overflow(false),
            Hit::Button(i) if self.data.borrow().buttons[i].command == Command::Paste => {
                if !double {
                    unsafe {
                        SetCapture(hwnd);
                    }
                    self.pressed_paste.set(Some(i));
                }
            }
            Hit::Button(i) => self.button(i),
            Hit::Empty => self.collapse(),
            Hit::Scroll(horizontal) => {
                self.surface(hwnd)
                    .borrow_mut()
                    .drag_bar(horizontal, p, true);
                unsafe {
                    SetCapture(hwnd);
                }
                self.redraw();
            }
            Hit::Row(i) => {
                if self.data.borrow().deadline.is_some() {
                    self.search(true);
                    return;
                }
                let single = self.expanded()
                    || (!self.global && self.data.borrow().cfg.on("单击运行跳转", false));
                let was_selected = self.data.borrow().selected == Some(i);
                self.select(i);
                if (single && !double) || (!single && double && was_selected) {
                    self.activate();
                }
                if hwnd == self.hwnd {
                    unsafe {
                        SetFocus(self.edit);
                    }
                }
            }
            _ => {}
        }
    }

    fn middle_click(&self, hwnd: HWND, p: POINT) {
        // Resolve the row from the button message, not the last hover or selection.
        let hit = self.surface(hwnd).borrow().hit(p);
        if hit == Hit::ActivePath {
            self.jump_active();
            return;
        }
        let Hit::Row(i) = hit else {
            return;
        };
        if self.data.borrow().deadline.is_some() {
            self.search(true);
            return;
        }
        self.select(i);
        self.activate();
    }

    fn mouse_move(&self, hwnd: HWND, p: POINT) {
        if self.pressed_paste.get().is_some() {
            return;
        }
        if let Some(last) = self.keyboard_cursor.get() {
            let mut screen = p;
            unsafe {
                ClientToScreen(hwnd, &mut screen);
            }
            if (screen.x, screen.y) == last {
                return;
            }
            self.keyboard_cursor.set(None);
        }
        let hover = self.hover_enabled.get() && hwnd == self.hwnd;
        let hit = {
            let mut v = self.surface(hwnd).borrow_mut();
            if let Some((horizontal, _)) = v.drag {
                v.drag_bar(horizontal, p, false);
                Hit::Empty
            } else {
                let hit = self.passive_hit(v.hit(p));
                if v.hover == hit && (!hover || self.hover_button.get() == hit) {
                    return;
                }
                v.hover = hit;
                hit
            }
        };
        self.sync_hover_enter();
        unsafe {
            TrackMouseEvent(&mut TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            });
            InvalidateRect(hwnd, null(), 0);
        }
        self.tip_changed.set(true);
        if hover {
            self.hover_move(hit);
        }
    }

    fn wheel(&self, message: u32, w: WPARAM, l: LPARAM) {
        self.keyboard_cursor.set(None);
        let hwnd = self.visible_list().map_or(self.hwnd, |d| d.hwnd);
        let p = client(hwnd, point(l));
        let mut v = self.surface(hwnd).borrow_mut();
        v.wheel += (w >> 16) as i16 as i32;
        let steps = v.wheel / WHEEL_DELTA as i32;
        v.wheel %= WHEEL_DELTA as i32;
        if steps == 0 {
            return;
        }
        let dx = steps * v.style.px(50);
        if matches!(v.hit(p), Hit::Button(_) | Hit::Arrow(_)) {
            v.shift_tabs(if message == WM_MOUSEHWHEEL { dx } else { -dx });
        } else if message == WM_MOUSEHWHEEL || w & 4 != 0 {
            v.scroll(if message == WM_MOUSEHWHEEL { dx } else { -dx }, 0);
        } else {
            v.scroll(0, -3 * steps);
        }
        v.hover = self.passive_hit(v.hit(p));
        drop(v);
        self.sync_hover_enter();
        self.tip_changed.set(true);
        self.redraw();
    }

    unsafe fn pointer_message(&self, hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        match msg {
            WM_MOUSEMOVE => self.mouse_move(hwnd, point(l)),
            WM_MOUSELEAVE => {
                self.keyboard_cursor.set(None);
                if self.hover_enabled.get() && hwnd == self.hwnd {
                    self.hover_leave();
                }
                let mut view = self.surface(hwnd).borrow_mut();
                if view.hover != Hit::Empty {
                    view.hover = Hit::Empty;
                    drop(view);
                    self.sync_hover_enter();
                    self.tip_changed.set(true);
                    InvalidateRect(hwnd, null(), 0);
                }
            }
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => self.wheel(msg, w, l),
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                self.click(hwnd, point(l), msg == WM_LBUTTONDBLCLK)
            }
            WM_MBUTTONDOWN | WM_MBUTTONDBLCLK => self.middle_click(hwnd, point(l)),
            WM_LBUTTONUP => {
                if GetCapture() == hwnd {
                    let paste = self.pressed_paste.take();
                    ReleaseCapture();
                    if let Some(i) = paste {
                        if self.view.borrow().hit(point(l)) == Hit::Button(i)
                            && self
                                .data
                                .borrow()
                                .buttons
                                .get(i)
                                .is_some_and(|b| b.command == Command::Paste)
                        {
                            self.with_path(Action::Paste);
                        }
                    }
                }
            }
            WM_CAPTURECHANGED => {
                self.pressed_paste.set(None);
                self.surface(hwnd).borrow_mut().drag = None;
                self.redraw();
            }
            WM_CONTEXTMENU if w as HWND == hwnd => self.context((l != -1).then(|| point(l))),
            _ => return DefWindowProcW(hwnd, msg, w, l),
        }
        0
    }

    fn context(&self, screen: Option<POINT>) {
        const COPY: usize = 100;
        const MOVE: usize = 200;
        let (pos, row) = if let Some(p) = screen {
            let hwnd = unsafe { WindowFromPoint(p) };
            let local = client(hwnd, p);
            let hit = self.surface(hwnd).borrow().hit(local);
            let selected = if let Hit::Row(row) = hit {
                self.select(row);
                Some(row)
            } else {
                None
            };
            (p, selected)
        } else {
            let e = self.view.borrow().edit();
            let mut p = POINT {
                x: e.x,
                y: e.y + e.h,
            };
            unsafe {
                ClientToScreen(self.hwnd, &mut p);
            }
            (p, self.data.borrow().selected.or(Some(0)))
        };
        let item = row.and_then(|i| self.data.borrow().item(i));
        let source = item
            .as_ref()
            .map(|item| item.source)
            .filter(|s| *s != Source::Live("Everything"))
            .or_else(|| {
                let data = self.data.borrow();
                Source::from_index(&data.cfg, data.active, data.groups.len())
            });
        let menu = unsafe { CreatePopupMenu() };
        if menu.is_null() {
            return;
        }
        let add = |id: usize, label: &str| unsafe {
            AppendMenuW(
                menu,
                if id == 0 { MF_SEPARATOR } else { MF_STRING },
                id,
                wide(label).as_ptr(),
            );
        };
        if item.is_some() {
            add(1, "打开(&O)");
            add(2, "打开所在路径");
            add(3, "复制到剪贴板(&C)\tCtrl+C");
            add(4, "直接复制粘贴(&V)");
            add(0, "");
            add(5, "设为默认路径(&D)");
            add(0, "");
        }
        if source.is_some() {
            add(15, "增加(&A)");
        }
        if let Some(selected) = &item {
            add(7, "编辑(&E)");
            let data = self.data.borrow();
            for (base, title) in [(COPY, "复制到分组"), (MOVE, "移动到分组")] {
                unsafe {
                    let sub = CreatePopupMenu();
                    if sub.is_null() {
                        continue;
                    }
                    for slot in std::iter::once(0).chain(custom_slots(&data.cfg)) {
                        let group = Source::Favorite(slot);
                        let label = group.name(&data.cfg).replace('&', "&&");
                        let flags = if group == selected.source {
                            MF_GRAYED | MF_CHECKED
                        } else {
                            MF_STRING
                        };
                        AppendMenuW(sub, flags, base + slot, wide(&label).as_ptr());
                    }
                    if AppendMenuW(menu, MF_POPUP, sub as usize, wide(title).as_ptr()) == 0 {
                        DestroyMenu(sub);
                    }
                }
            }
            add(6, "本分组移除(&R)");
        }
        if source.is_some() {
            add(0, "");
        }
        if !self.global {
            add(8, "允许当前窗口自动弹出");
            add(9, "禁止当前窗口自动弹出");
            add(10, "在该程序中禁用快速跳转");
            add(0, "");
        }
        add(11, "刷新\tF5");
        add(12, "设置(&S)");
        add(13, "更多功能");
        add(14, "关闭\tEsc");
        self.pending_hover.set(None);
        let command = unsafe {
            SetForegroundWindow(self.hwnd);
            self.sync_hover_enter();
            if let Some(list) = self.visible_list() {
                list.bind_escape(self.hwnd, false);
            }
            let id = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                pos.x,
                pos.y,
                0,
                self.hwnd,
                null(),
            );
            DestroyMenu(menu);
            id
        };
        let action = match command {
            1..=5 => {
                let Some(Item {
                    shown: Entry { path, .. },
                    ..
                }) = item
                else {
                    return;
                };
                match command {
                    1 | 2 => Action::Open(path),
                    3 => Action::Copy(path),
                    4 => Action::Paste(path),
                    _ => Action::Default(path),
                }
            }
            6 | 7 | 100..=105 | 200..=205 => {
                let Some(item) = item else { return };
                let op = match command as usize {
                    6 => Change::Remove,
                    7 => Change::Edit,
                    n if n >= MOVE => Change::Move(n - MOVE),
                    n => Change::Copy(n - COPY),
                };
                Action::Manage(item, op)
            }
            8 => Action::Include,
            9 => Action::Exclude,
            10 => Action::Block,
            11 => Action::Refresh,
            12 => Action::Settings,
            13 => Action::More,
            14 => Action::Close,
            15 => {
                let Some(source) = source else { return };
                Action::Create(source)
            }
            _ => return,
        };
        self.push(action);
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let raw = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Ui;
    if raw.is_null() {
        return DefWindowProcW(hwnd, msg, w, l);
    }
    Rc::increment_strong_count(raw);
    let ui = Rc::from_raw(raw);
    if msg == WM_NCDESTROY {
        ui.sync_animation(false);
        if ui.hover_enter.replace(false) {
            UnregisterHotKey(hwnd, 1);
        }
        if ui.dropdown.get().is_some() {
            UnregisterHotKey(hwnd, 2);
        }
        ui.destroyed.set(true);
        ui.closed.set(true);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        drop(Rc::from_raw(raw));
        return DefWindowProcW(hwnd, msg, w, l);
    }
    if ui.closed.get() {
        return DefWindowProcW(hwnd, msg, w, l);
    }
    if msg == WM_PAINT {
        ui.paint(hwnd);
        return 0;
    }
    ui.callback(|| panel_message(&ui, hwnd, msg, w, l))
}

// Native cue banners use COLOR_GRAYTEXT, which can disappear on dark cards.
// Keep the edit's accessibility hint and delegate all actual input to Windows.
unsafe extern "system" fn search_cue(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    color: usize,
) -> LRESULT {
    if msg == WM_NCDESTROY {
        RemoveWindowSubclass(hwnd, Some(search_cue), 1);
    }
    if !matches!(msg, WM_PAINT | WM_PRINTCLIENT) || GetWindowTextLengthW(hwnd) != 0 {
        return DefSubclassProc(hwnd, msg, w, l);
    }
    let mut ps = PAINTSTRUCT::default();
    let dc = if w == 0 {
        BeginPaint(hwnd, &mut ps)
    } else {
        w as HDC
    };
    let saved = SaveDC(dc);
    let mut rect = RECT::default();
    GetClientRect(hwnd, &mut rect);
    let brush = SendMessageW(GetParent(hwnd), WM_CTLCOLOREDIT, dc as usize, hwnd as isize);
    FillRect(dc, &rect, brush as HBRUSH);
    SelectObject(dc, SendMessageW(hwnd, WM_GETFONT, 0, 0) as HFONT);
    SetTextColor(dc, color as u32);
    SetBkMode(dc, TRANSPARENT as i32);
    DrawTextW(
        dc,
        w!("搜索路径…"),
        -1,
        &mut rect,
        DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
    );
    RestoreDC(dc, saved);
    if w == 0 {
        EndPaint(hwnd, &ps);
    }
    0
}

unsafe fn panel_message(ui: &Ui, hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if let Some(dock) = &ui.preview {
        match msg {
            preview::DOCK => {
                dock.place(ui);
                return 0;
            }
            WM_NCHITTEST => return HTTRANSPARENT as isize,
            WM_MOUSEACTIVATE => return MA_NOACTIVATEANDEAT as isize,
            WM_COMMAND | WM_CONTEXTMENU | WM_SETFOCUS | WM_MOUSEFIRST..=WM_MOUSELAST => return 0,
            WM_GETMINMAXINFO => return DefWindowProcW(hwnd, msg, w, l),
            _ => {}
        }
    }
    match msg {
        WM_CLOSE => ui.closed.set(true),
        crate::menu::hover::RESUME if ui.hover_enabled.get() => {
            // During the native loop USER32 can consume a fast re-entry move.
            ui.hover_button.set(Hit::Empty);
            let hit = ui.cursor_hit();
            if !matches!(hit, Hit::Empty) {
                ui.hover_move(hit);
            }
        }
        WM_ERASEBKGND => return 1,
        WM_PRINTCLIENT => ui.view.borrow().print(w as HDC),
        WM_SIZE => ui.resize(),
        WM_MOVE => ui.place_list(false),
        WM_SHOWWINDOW => {
            if w == 0 {
                ui.collapse();
            }
            ui.sync_animation(w != 0);
            return DefWindowProcW(hwnd, msg, w, l);
        }
        WM_WINDOWPOSCHANGED => {
            let flags = (*(l as *const WINDOWPOS)).flags;
            if flags & (SWP_SHOWWINDOW | SWP_HIDEWINDOW) != 0 {
                ui.sync_animation(flags & SWP_SHOWWINDOW != 0);
                ui.sync_caret();
            }
            return DefWindowProcW(hwnd, msg, w, l);
        }
        WM_TIMER if w == BORDER_TIMER => ui.animate(),
        WM_TIMER if w == composite::CARET_TIMER && ui.per_pixel.get() => {
            ui.caret.set(!ui.caret.get());
            InvalidateRect(hwnd, null(), 0);
        }
        WM_ACTIVATE if w & 0xffff == WA_INACTIVE as usize => {
            ui.collapse();
            return DefWindowProcW(hwnd, msg, w, l);
        }
        WM_MOVING | WM_SIZING => {
            ui.manual_layout.set(true);
            return DefWindowProcW(hwnd, msg, w, l);
        }
        WM_GETMINMAXINFO => {
            if ui.view.borrow().is_toolbar() {
                return DefWindowProcW(hwnd, msg, w, l);
            }
            let work = position::work_area(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST));
            let view = ui.view.borrow();
            let (cx, cy) = view.minimum();
            let sz = position::outer_size(SIZE { cx, cy }, view.style.flags(), view.style.dpi);
            (*(l as *mut MINMAXINFO)).ptMinTrackSize = POINT {
                x: sz.cx.min(work.right - work.left),
                y: sz.cy.min(work.bottom - work.top),
            };
        }
        WM_NCHITTEST => {
            let default = DefWindowProcW(hwnd, msg, w, l);
            if default != HTCLIENT as isize {
                return default;
            }
            let p = client(hwnd, point(l));
            return ui.view.borrow().frame_hit(p).unwrap_or(HTCLIENT) as isize;
        }
        WM_DPICHANGED => ui.restyle((w & 0xffff) as u32),
        WM_SETTINGCHANGE | WM_THEMECHANGED => {
            ui.theme_changed.set(true);
            return DefWindowProcW(hwnd, msg, w, l);
        }
        // Middle-click executes directly. Keep the active picker focused;
        // unlike a left click it doesn't need to activate the search edit.
        WM_MOUSEACTIVATE
            if !ui.global
                && matches!((l >> 16) as u32, WM_MBUTTONDOWN | WM_MBUTTONDBLCLK)
                && GetForegroundWindow() == ui.target =>
        {
            return MA_NOACTIVATE as isize;
        }
        WM_SETFOCUS => {
            SetFocus(ui.edit);
        }
        WM_CTLCOLOREDIT => {
            let view = ui.view.borrow();
            let dc = w as HDC;
            SetTextColor(dc, view.style.fg);
            SetBkColor(dc, view.style.surface);
            SetDCBrushColor(dc, view.style.surface);
            return GetStockObject(DC_BRUSH) as isize;
        }
        WM_COMMAND if l as HWND == ui.edit => match (w >> 16) as u32 {
            EN_CHANGE => ui.input(),
            EN_SETFOCUS | EN_KILLFOCUS => {
                ui.sync_caret();
                ui.redraw();
            }
            _ => {}
        },
        // A Return already queued during activation still belongs to this
        // panel even if the left click has since released the hover hotkey.
        WM_HOTKEY if w == 1 && !ui.global && (l >> 16) as u16 == VK_RETURN => {
            let hit = ui.cursor_hit();
            ui.rows().borrow_mut().hover = hit;
            let foreground = GetForegroundWindow();
            if (foreground == ui.target || foreground == ui.hwnd) && matches!(hit, Hit::Row(_)) {
                ui.enter();
            }
            ui.sync_hover_enter();
        }
        WM_HOTKEY if w == 2 => ui.collapse(),
        _ => return ui.pointer_message(hwnd, msg, w, l),
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_requires_a_complete_click_on_the_same_button() {
        let cfg = Config::from_text("[基础配置]\n按钮展开方式=划过展开\n初始文本框内容=常用路径");
        let mut groups = vec![(String::new(), Vec::new()); 5];
        groups[1] = ("常用路径".into(), vec![Entry::plain(r"C:\favorite".into())]);
        let panel = Panel::create(null_mut(), false, &cfg, groups, true).unwrap();
        let ui = &panel.ui;
        ui.hover_enabled.set(true);
        ui.view.borrow_mut().resize(640, 420);
        let i = ui
            .data
            .borrow()
            .buttons
            .iter()
            .position(|b| b.command == Command::Paste)
            .unwrap();
        let r = ui.view.borrow().menu_button(Hit::Button(i)).unwrap();
        let point = POINT {
            x: r.left + 2,
            y: r.top + 2,
        };
        let pos = (point.y << 16 | point.x) as isize;
        ui.mouse_move(ui.hwnd, point);
        assert!(ui.view.borrow().hover == Hit::Empty);
        assert!(ui.pending_hover.get().is_none());
        unsafe {
            ui.pointer_message(ui.hwnd, WM_LBUTTONUP, 0, pos);
            ui.pointer_message(ui.hwnd, WM_LBUTTONDOWN, 1, pos);
            ui.pointer_message(ui.hwnd, WM_LBUTTONUP, 0, 0);
            ui.pointer_message(ui.hwnd, WM_LBUTTONDOWN, 1, pos);
            assert!(ui.events.borrow().is_empty());
            ui.pointer_message(ui.hwnd, WM_LBUTTONUP, 0, pos);
        }
        assert!(
            matches!(ui.events.borrow_mut().pop_front(),Some(Action::Paste(path)) if path==r"C:\favorite")
        );
        assert!(ui.events.borrow().is_empty());
    }

    #[test]
    fn reentrant_resize_retires_only_the_faulting_panel() {
        let cfg = Config::from_text("[基础配置]");
        let create = || Panel::create(null_mut(), false, &cfg, vec![], true).unwrap();
        let mut panel = create();
        let other = create();
        // Simulate a synchronous size notification during a layout borrow.
        let layout = panel.ui.view.borrow_mut();
        unsafe {
            SendMessageW(panel.hwnd(), WM_SIZE, 0, 0);
        }
        drop(layout);
        assert!(
            matches!(panel.tick(), Some(Action::Failed(reason)) if reason.contains("跳转窗口异常"))
        );
        drop(panel);
        unsafe {
            assert_ne!(IsWindow(other.hwnd()), 0);
            SendMessageW(other.hwnd(), WM_SIZE, 0, 0);
        }
        assert!(!other.ui.closed.get());
    }
}

struct Tooltip {
    hwnd: HWND,
    tool: TTTOOLINFOW,
    text: Vec<u16>,
    due: Option<Instant>,
    shown: bool,
}

impl Tooltip {
    unsafe fn new(owner: HWND) -> Self {
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            TOOLTIPS_CLASSW,
            null(),
            WS_POPUP | TTS_ALWAYSTIP | TTS_NOPREFIX,
            0,
            0,
            0,
            0,
            owner,
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        let tool = TTTOOLINFOW {
            cbSize: size_of::<TTTOOLINFOW>() as u32,
            hwnd: owner,
            uId: 1,
            uFlags: TTF_TRACK | TTF_ABSOLUTE | TTF_TRANSPARENT,
            lpszText: w!("") as *mut u16,
            ..Default::default()
        };
        SendMessageW(
            hwnd,
            TTM_ADDTOOLW,
            0,
            (&tool as *const TTTOOLINFOW) as isize,
        );
        SendMessageW(hwnd, TTM_SETMAXTIPWIDTH, 0, 700);
        Self {
            hwnd,
            tool,
            text: Vec::new(),
            due: None,
            shown: false,
        }
    }

    fn tick(&mut self, ui: &Ui) {
        let info = (&self.tool as *const TTTOOLINFOW) as isize;
        if ui.tip_changed.replace(false) {
            if self.shown {
                unsafe {
                    SendMessageW(self.hwnd, TTM_TRACKACTIVATE, 0, info);
                }
                self.shown = false;
            }
            self.due = None;
            if !matches!(
                ui.cursor_hit(),
                Hit::Empty | Hit::Header | Hit::Edit | Hit::Scroll(_)
            ) {
                let data = ui.data.borrow();
                if data.cfg.on("悬停提示状态", true) {
                    let delay = data.cfg.num("延迟悬停显示", 300).max(0) as u64;
                    self.due = Some(Instant::now() + Duration::from_millis(delay));
                }
            }
        }
        let Some(due) = self.due else { return };
        if due > Instant::now() {
            return;
        }
        self.due = None;
        let mut p = POINT::default();
        unsafe {
            GetCursorPos(&mut p);
        }
        let hit = ui.cursor_hit();
        {
            let data = ui.data.borrow();
            let text = match hit {
                Hit::Row(i) => data.get(i).map(|e| e.path.as_str()),
                Hit::ActivePath => data.active_path(),
                Hit::Overflow => Some("更多按钮"),
                Hit::Button(i) => data.buttons.get(i).map(|b| match b.command {
                    Command::Group(g) => data.groups[g].0.as_str(),
                    Command::Paste => "复制并粘贴到目标窗口",
                    Command::More => "更多功能",
                }),
                Hit::Close => Some("关闭 (Esc)"),
                Hit::More => Some("更多功能"),
                Hit::Clear if !data.query.is_empty() => Some("清空搜索"),
                Hit::Arrow(_) => Some("滚动分类"),
                _ => None,
            };
            let Some(text) = text else { return };
            self.text.clear();
            self.text.extend(text.encode_utf16().chain([0]));
        }
        self.tool.lpszText = self.text.as_mut_ptr();
        let pos = (p.x + 12) as u16 as isize | (((p.y + 20) as u16 as isize) << 16);
        unsafe {
            SendMessageW(self.hwnd, TTM_UPDATETIPTEXTW, 0, info);
            SendMessageW(self.hwnd, TTM_TRACKPOSITION, 0, pos);
            SendMessageW(self.hwnd, TTM_TRACKACTIVATE, 1, info);
        }
        self.shown = true;
    }
}
