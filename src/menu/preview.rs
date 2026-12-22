//! Owned, non-activating preview. Never enumerate live folders or run a command.
use super::{outline, paint::Page, Row};
use crate::{
    config::{Config, Entry},
    items::custom_slots,
    panel::preview::{
        layout, menu_layout, split_layout, Surface, DOCK, INSET, LEFT_INSET, MENU, PROPERTY,
    },
    Groups,
};
use anyhow::{ensure, Result};
use std::{
    cell::RefCell,
    ptr::{null, null_mut},
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        UI::{
            HiDpi::GetDpiForWindow,
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
};

fn sample(cfg: &Config) -> Groups {
    let paths = |paths: &[&str]| {
        paths
            .iter()
            .map(|p| Entry::plain((*p).into()))
            .collect::<Vec<_>>()
    };
    let mut groups: Groups = vec![
        (
            String::new(),
            paths(&[r"D:\项目\年度报告", r"C:\Users\Public\Documents"]),
        ),
        (
            String::new(),
            paths(&[r"D:\设计\图标素材", r"E:\资料\参考文档", r"D:\开发\Rust"]),
        ),
        (
            String::new(),
            paths(&[r"C:\Users\Public\Downloads", r"E:\资料\会议纪要"]),
        ),
        (String::new(), vec![]),
        (
            String::new(),
            if cfg.on("DO的收藏夹", true) {
                paths(&[r"D:\工作\归档"])
            } else {
                vec![]
            },
        ),
    ];
    for _ in custom_slots(cfg) {
        groups.push((String::new(), paths(&[r"D:\工作\合同", r"D:\工作\图纸"])));
    }
    groups
}

// Show the selected item's level. A path submenu has no editable descendants,
// so selecting its source previews its rows directly.
fn select_level(rows: &mut Vec<Row>, selected: usize, path: &mut Vec<String>) -> bool {
    if let Some(row) = rows.iter_mut().find(|r| r.source == selected) {
        if row.children.first().is_some_and(|r| r.source == selected) {
            path.push(row.label.clone());
            *rows = std::mem::take(&mut row.children);
        }
        return true;
    }
    for row in rows.iter_mut().filter(|r| !r.children.is_empty()) {
        if select_level(&mut row.children, selected, path) {
            path.push(row.label.clone());
            *rows = std::mem::take(&mut row.children);
            return true;
        }
    }
    false
}

struct Content {
    cfg: Config,
    rows: Vec<Row>,
    selected: Option<usize>,
    page: Option<Page>,
    dpi: u32,
    limit: i32,
    scroll: i32,
}
impl Content {
    fn new(cfg: &Config, selected: Option<usize>) -> Self {
        let mut rows = outline::build(cfg, &sample(cfg), false, None);
        if let Some(i) = selected {
            let mut path = Vec::new();
            if select_level(&mut rows, i, &mut path) && !path.is_empty() {
                path.reverse();
                rows.insert(
                    0,
                    Row {
                        label: path.join("  ›  "),
                        source: usize::MAX,
                        ..Row::default()
                    },
                );
            }
        }
        Self {
            cfg: cfg.clone(),
            rows,
            selected,
            page: None,
            dpi: 0,
            limit: 0,
            scroll: 0,
        }
    }
    fn measure(&mut self, dpi: u32, limit: i32) -> SIZE {
        if self.dpi != dpi || self.limit != limit {
            self.dpi = dpi;
            self.limit = limit;
            self.page = Some(Page::new(&self.cfg, &self.rows, dpi, limit));
        }
        self.page.as_ref().unwrap().size()
    }
    fn max_scroll(&self, height: i32) -> i32 {
        self.page
            .as_ref()
            .map_or(0, |p| (p.size().cy - height).max(0))
    }
    unsafe fn paint(&self, hwnd: HWND, dc: HDC) {
        let mut rect = RECT::default();
        GetClientRect(hwnd, &mut rect);
        if let Some(page) = &self.page {
            page.draw(dc, rect, self.selected, self.scroll);
        }
    }
}

// On the appearance and source pages keep the menu beside the panel, never
// over it. Use the opposite side when there is not enough height to stack.
fn companion(work: RECT, owner: RECT, panel: RECT, mut r: RECT, gap: i32) -> Option<RECT> {
    if r.right <= panel.left
        || r.left >= panel.right
        || r.bottom <= panel.top
        || r.top >= panel.bottom
    {
        return Some(r);
    }
    let w = r.right - r.left;
    let h = r.bottom - r.top;
    let below = work.bottom - panel.bottom - gap;
    let above = panel.top - work.top - gap;
    if below < h && above < h {
        if owner.left - gap - work.left >= w && owner.left <= panel.left {
            r.right = owner.left - gap;
            r.left = r.right - w;
            return Some(r);
        }
        if work.right - owner.right - gap >= w && owner.right >= panel.right {
            r.left = owner.right + gap;
            r.right = r.left + w;
            return Some(r);
        }
    }
    if below.max(above) < gap * 4 {
        return None;
    }
    if below >= h || below >= above {
        r.top = panel.bottom + gap;
        r.bottom = r.top + h.min(below);
    } else {
        r.bottom = panel.top - gap;
        r.top = r.bottom - h.min(above);
    }
    Some(r)
}

struct State {
    owner: HWND,
    content: RefCell<Content>,
}
impl State {
    unsafe fn dock(&self, hwnd: HWND) {
        let owner = self.owner;
        if IsIconic(owner) != 0 {
            return;
        }
        let mut monitor = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mut window = RECT::default();
        let mut client = RECT::default();
        let mut at = POINT::default();
        if GetMonitorInfoW(
            MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST),
            &mut monitor,
        ) == 0
            || GetWindowRect(owner, &mut window) == 0
            || GetClientRect(owner, &mut client) == 0
            || ClientToScreen(owner, &mut at) == 0
        {
            return;
        }
        OffsetRect(&mut client, at.x, at.y);
        let work = monitor.rcWork;
        let dpi = GetDpiForWindow(owner);
        let scale = GetWindowLongPtrW(owner, GWLP_USERDATA) as u32;
        let panel = GetPropW(owner, PROPERTY);
        let mut other = RECT::default();
        let paired = !panel.is_null()
            && IsWindowVisible(panel) != 0
            && GetWindowRect(panel, &mut other) != 0;
        let maximized = IsZoomed(owner) != 0;
        let place = |size| {
            if !paired {
                return menu_layout(work, window, client, size, dpi, scale, maximized);
            }
            if let Some(pair) = split_layout(work, window, client, size, dpi, scale, Surface::Menu)
            {
                return Some(pair);
            }
            // A stacked menu may use only the width already reserved by the panel.
            if GetPropW(owner, INSET) as i32 > 0 {
                let width = size.cx.min(other.right - other.left);
                return Some((
                    RECT {
                        left: other.right - width,
                        bottom: other.top + size.cy,
                        ..other
                    },
                    0,
                ));
            }
            layout(work, window, client, size, dpi, scale, maximized).map(|(r, _)| (r, 0))
        };
        let limit = ((dpi as i32 * 570 + 48) / 96).min(work.right - work.left);
        let Some((bounds, _)) = place(SIZE {
            cx: limit,
            cy: window.bottom - window.top,
        }) else {
            RemovePropW(owner, LEFT_INSET);
            ShowWindow(hwnd, SW_HIDE);
            return;
        };
        let Ok(mut content) = self.content.try_borrow_mut() else {
            return;
        };
        let size = content.measure(dpi, bounds.right - bounds.left);
        let Some((r, inset)) = place(size) else {
            RemovePropW(owner, LEFT_INSET);
            ShowWindow(hwnd, SW_HIDE);
            return;
        };
        let r = if paired {
            let Some(r) = companion(work, window, other, r, (dpi as i32 * 8 + 48) / 96) else {
                drop(content);
                RemovePropW(owner, LEFT_INSET);
                ShowWindow(hwnd, SW_HIDE);
                return;
            };
            r
        } else {
            r
        };
        let height = r.bottom - r.top;
        let max = content.max_scroll(height);
        let focus = content
            .selected
            .and_then(|i| content.page.as_ref()?.offset(i))
            .unwrap_or(0);
        content.scroll = (focus - height / 2).clamp(0, max);
        drop(content);
        if inset > 0 {
            SetPropW(owner, LEFT_INSET, inset as _);
        } else {
            RemovePropW(owner, LEFT_INSET);
        }
        SetWindowPos(
            hwnd,
            null_mut(),
            r.left,
            r.top,
            r.right - r.left,
            height,
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_SHOWWINDOW,
        );
        InvalidateRect(hwnd, null(), 0);
    }
}

unsafe extern "system" fn proc(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    data: usize,
) -> LRESULT {
    let state = &*(data as *const State);
    match msg {
        DOCK => state.dock(hwnd),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            if let Ok(content) = state.content.try_borrow() {
                content.paint(hwnd, dc);
            }
            EndPaint(hwnd, &ps);
        }
        WM_PRINTCLIENT => {
            if let Ok(content) = state.content.try_borrow() {
                content.paint(hwnd, w as HDC);
            }
        }
        WM_ERASEBKGND => return 1,
        WM_NCHITTEST => return HTCLIENT as isize,
        WM_MOUSEACTIVATE => return MA_NOACTIVATEANDEAT as isize,
        WM_MOUSEWHEEL => {
            let mut r = RECT::default();
            GetClientRect(hwnd, &mut r);
            if let Ok(mut content) = state.content.try_borrow_mut() {
                let delta = (w >> 16) as i16 as i32;
                content.scroll = (content.scroll - delta * content.dpi as i32 / 120)
                    .clamp(0, content.max_scroll(r.bottom));
                InvalidateRect(hwnd, null(), 0);
            }
        }
        WM_CLOSE | WM_CONTEXTMENU => {}
        _ => return DefSubclassProc(hwnd, msg, w, l),
    }
    0
}

pub struct MenuPreview {
    hwnd: HWND,
    state: Box<State>,
}
impl MenuPreview {
    pub unsafe fn new(owner: HWND, cfg: &Config, selected: Option<usize>) -> Result<Self> {
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("快捷菜单 · 只读预览"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            owner,
            null_mut(),
            null_mut(),
            null(),
        );
        ensure!(!hwnd.is_null(), "无法创建快捷菜单预览");
        let preview = Self {
            hwnd,
            state: Box::new(State {
                owner,
                content: RefCell::new(Content::new(cfg, selected)),
            }),
        };
        ensure!(
            SetWindowSubclass(
                hwnd,
                Some(proc),
                1,
                std::ptr::from_ref(&*preview.state) as usize
            ) != 0
                && SetPropW(owner, MENU, hwnd) != 0,
            "无法关联快捷菜单预览"
        );
        crate::panel::Preview::dock(owner);
        Ok(preview)
    }
    pub fn update(&self, cfg: &Config, selected: Option<usize>) {
        self.state.content.replace(Content::new(cfg, selected));
        unsafe {
            self.state.dock(self.hwnd);
        }
    }
}
impl Drop for MenuPreview {
    fn drop(&mut self) {
        unsafe {
            RemovePropW(self.state.owner, MENU);
            RemovePropW(self.state.owner, LEFT_INSET);
            RemoveWindowSubclass(self.hwnd, Some(proc), 1);
            DestroyWindow(self.hwnd);
        }
    }
}
