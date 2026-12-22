//! USER32 owns navigation, scrolling and selection. The editor and each HMENU
//! use the same measured, immutable page; painting never reads live settings.
use super::{Command, Row};
use crate::{config::Config, palette, wide};
use std::{
    cell::RefCell,
    mem::size_of,
    ptr::{null, null_mut},
    rc::Rc,
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    UI::{
        Controls::{DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODS_SELECTED, ODT_MENU},
        HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI},
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

struct Style {
    colors: palette::MenuColors,
    dpi: i32,
    font: HFONT,
}

impl Style {
    fn px(&self, n: i32) -> i32 {
        (n * self.dpi + 48) / 96
    }
}

impl Drop for Style {
    fn drop(&mut self) {
        unsafe { DeleteObject(self.font) };
    }
}

// One measurement DC and font for the whole tree, not one per submenu.
struct Measure {
    style: Rc<Style>,
    dc: HDC,
    line: i32,
    key_width: i32,
    max_name: i32,
    max_width: i32,
}

impl Measure {
    fn new(cfg: &Config, dpi: u32, max_width: i32) -> Self {
        let scheme = palette::selected(cfg);
        let points = cfg.num("窗口字体大小", scheme.points).clamp(6, 36);
        let face = cfg.get("窗口字体名称", scheme.font);
        let dpi = dpi as i32;
        unsafe {
            let font = CreateFontW(
                -(points * dpi + 36) / 72,
                0,
                0,
                0,
                FW_NORMAL as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                OUT_DEFAULT_PRECIS as u32,
                CLIP_DEFAULT_PRECIS as u32,
                CLEARTYPE_QUALITY as u32,
                DEFAULT_PITCH as u32,
                wide(if face.is_empty() { scheme.font } else { face }).as_ptr(),
            );
            let style = Rc::new(Style {
                colors: palette::menu_colors(cfg),
                dpi,
                font,
            });
            let dc = CreateCompatibleDC(null_mut());
            SelectObject(dc, font);
            let mut tm = TEXTMETRICW::default();
            GetTextMetricsW(dc, &mut tm);
            Self {
                dc,
                line: tm.tmHeight.max(style.px(18)),
                key_width: style.px(20).max(width(dc, &[b'W' as u16]) + style.px(8)),
                max_name: style.px(cfg.num("名称列最大宽度", 200).clamp(1, 4096)),
                max_width: max_width.max(1),
                style,
            }
        }
    }
}

impl Drop for Measure {
    fn drop(&mut self) {
        unsafe { DeleteDC(self.dc) };
    }
}

fn width(dc: HDC, text: &[u16]) -> i32 {
    let mut size = SIZE::default();
    if !text.is_empty() {
        unsafe { GetTextExtentPoint32W(dc, text.as_ptr(), text.len() as i32, &mut size) };
    }
    size.cx
}

#[derive(PartialEq, Eq)]
enum Kind {
    Action,
    Submenu,
    Hint,
    Divider,
}

struct Item {
    top: i32,
    height: i32,
    source: usize,
    kind: Kind,
    key: Option<char>,
    icon: bool,
    checked: bool,
    // Label and optional path share a buffer. Neither contains mnemonic markup.
    text: Vec<u16>,
    split: usize,
}

impl Item {
    fn native_text(&self, buf: &mut Vec<u16>) {
        buf.clear();
        if let Some(c) = self.key {
            buf.extend("(&".encode_utf16());
            buf.extend_from_slice(c.encode_utf16(&mut [0; 2]));
            buf.extend(") ".encode_utf16());
        }
        for (i, &ch) in self.text.iter().enumerate() {
            if i == self.split {
                buf.extend("   ".encode_utf16());
            }
            if ch == b'&' as u16 {
                buf.push(ch);
            }
            buf.push(ch);
        }
        buf.push(0);
    }
}

pub(crate) struct Page {
    style: Rc<Style>,
    items: Vec<Item>,
    size: SIZE,
    key_width: i32,
    key_height: i32,
    label_left: i32,
    path_left: i32,
    right_pad: i32,
}

impl Page {
    pub(crate) fn new(cfg: &Config, rows: &[Row], dpi: u32, max_width: i32) -> Self {
        Self::measure(&Measure::new(cfg, dpi, max_width), rows)
    }

    fn measure(m: &Measure, rows: &[Row]) -> Self {
        let px = |n| m.style.px(n);
        let mut items = Vec::with_capacity(rows.len());
        let (mut name, mut path, mut single, mut hint) = (0, 0, 0, 0);
        let (mut keys, mut icons, mut arrows) = (false, false, false);
        let mut top = 0;
        for row in rows {
            let kind = if row.divider {
                Kind::Divider
            } else if !row.children.is_empty() {
                arrows = true;
                Kind::Submenu
            } else if row.action.is_some() {
                Kind::Action
            } else {
                Kind::Hint
            };
            let height = if row.divider { px(9) } else { m.line + px(10) };
            let tail = row.path.as_deref().unwrap_or_default();
            let mut text = Vec::with_capacity(row.label.len() + tail.len());
            text.extend(row.label.encode_utf16());
            let split = text.len();
            let w = width(m.dc, &text);
            let key = match kind {
                Kind::Divider | Kind::Hint => {
                    hint = hint.max(w);
                    None
                }
                _ => {
                    keys |= row.key.is_some();
                    icons |= row.icon || row.checked;
                    if tail.is_empty() {
                        single = single.max(w);
                    } else {
                        name = name.max(w);
                        text.extend(tail.encode_utf16());
                        if path < m.max_width {
                            path = path.max(width(m.dc, &text[split..]));
                        }
                    }
                    row.key
                }
            };
            items.push(Item {
                top,
                height,
                source: row.source,
                kind,
                key,
                icon: row.icon,
                checked: row.checked,
                text,
                split,
            });
            top += height;
        }
        let key_width = if keys { m.key_width } else { 0 };
        let label_left =
            px(11) + if keys { key_width + px(9) } else { 0 } + if icons { px(23) } else { 0 };
        let right_pad = if arrows { px(26) } else { px(12) };
        let gap = if path > 0 { px(16) } else { 0 };
        let name = name.min(m.max_name);
        let content = single.max(name + gap + path);
        let cx = (label_left + content + right_pad)
            .max(hint + px(24))
            .max(px(168))
            .min(m.max_width);
        // Reserve room for the path even when an alias is exceptionally long.
        // This origin is per page, never recomputed from a particular row.
        let available = (cx - label_left - right_pad - gap).max(0);
        let column = name.min((available - path).max(available * 2 / 5));
        Self {
            style: Rc::clone(&m.style),
            items,
            size: SIZE { cx, cy: top },
            key_width,
            key_height: m.line + px(2),
            label_left,
            path_left: label_left + column + gap,
            right_pad,
        }
    }

    pub(crate) fn size(&self) -> SIZE {
        self.size
    }

    pub(crate) fn offset(&self, source: usize) -> Option<i32> {
        self.items
            .iter()
            .find(|i| i.source == source)
            .map(|i| i.top)
    }

    // USER32 does not clip an owner-draw DC to rcItem. In particular, don't
    // overwrite the scroll arrows or the previous item during keyboard travel.
    unsafe fn paint(&self, dc: HDC, r: RECT, body: impl FnOnce()) {
        let saved = SaveDC(dc);
        if saved == 0 {
            return;
        }
        IntersectClipRect(dc, r.left, r.top, r.right, r.bottom);
        SelectObject(dc, self.style.font);
        SelectObject(dc, GetStockObject(DC_BRUSH));
        SelectObject(dc, GetStockObject(NULL_PEN));
        SetBkMode(dc, TRANSPARENT as i32);
        fill(dc, r, self.style.colors.bg, 0);
        body();
        RestoreDC(dc, saved);
    }

    pub(crate) unsafe fn draw(&self, dc: HDC, rect: RECT, selected: Option<usize>, scroll: i32) {
        let selected = selected.and_then(|source| self.offset(source));
        let first = self.items.partition_point(|i| i.top + i.height <= scroll);
        self.paint(dc, rect, || {
            for item in &self.items[first..] {
                let top = rect.top + item.top - scroll;
                if top >= rect.bottom {
                    break;
                }
                let r = RECT {
                    top,
                    bottom: top + item.height,
                    ..rect
                };
                self.row(dc, r, item, selected == Some(item.top), true);
            }
        });
    }

    unsafe fn row(&self, dc: HDC, r: RECT, item: &Item, selected: bool, preview: bool) {
        let px = |n| self.style.px(n);
        let c = &self.style.colors;
        let mid = r.top + (r.bottom - r.top) / 2;
        let pad = r.left + px(11);
        let bg = if selected {
            fill(dc, inset(r, px(3), px(1)), c.hover, px(9));
            c.hover
        } else {
            c.bg
        };
        if item.kind == Kind::Divider {
            let ink = if selected { c.accent } else { c.divider };
            fill(
                dc,
                RECT {
                    left: pad,
                    top: mid,
                    right: r.right - px(11),
                    bottom: mid + 1,
                },
                ink,
                0,
            );
            return;
        }
        if item.kind == Kind::Hint {
            label(
                dc,
                inset(r, px(12), 0),
                &item.text,
                c.muted,
                DT_END_ELLIPSIS,
            );
            return;
        }
        if let Some(key) = item.key {
            let top = mid - self.key_height / 2;
            let cap = RECT {
                left: pad,
                right: pad + self.key_width,
                top,
                bottom: top + self.key_height,
            };
            let (paper, ink) = if selected {
                (c.accent, c.bg)
            } else {
                (c.key_bg, c.accent)
            };
            fill(dc, cap, paper, px(7));
            label(dc, cap, key.encode_utf16(&mut [0; 2]), ink, DT_CENTER);
        }
        let left = r.left + self.label_left;
        let x = left - px(23);
        if item.checked {
            glyph(
                dc,
                c.accent,
                &[
                    (x, mid),
                    (x + px(2), mid - px(2)),
                    (x + px(6), mid + px(2)),
                    (x + px(14), mid - px(6)),
                    (x + px(16), mid - px(4)),
                    (x + px(6), mid + px(6)),
                ],
            );
        } else if item.icon {
            // The same lightweight outlined folder as the jump panel. No shell
            // queries for offline folders, and no per-item icon/bitmap handles.
            let top = mid - px(6);
            fill(
                dc,
                RECT {
                    left: x,
                    top,
                    right: x + px(7),
                    bottom: top + px(5),
                },
                c.accent,
                px(2),
            );
            let body = RECT {
                left: x,
                top: top + px(2),
                right: x + px(16),
                bottom: top + px(13),
            };
            fill(dc, body, c.accent, px(4));
            fill(dc, inset(body, px(2), px(2)), bg, px(2));
        }
        let right = r.right - self.right_pad;
        if item.split < item.text.len() {
            let path = r.left + self.path_left;
            let name = RECT {
                left,
                right: path - px(16),
                ..r
            };
            label(dc, name, &item.text[..item.split], c.fg, DT_END_ELLIPSIS);
            label(
                dc,
                RECT {
                    left: path,
                    right,
                    ..r
                },
                &item.text[item.split..],
                c.muted,
                DT_PATH_ELLIPSIS | DT_END_ELLIPSIS,
            );
        } else {
            label(
                dc,
                RECT { left, right, ..r },
                &item.text,
                c.fg,
                DT_PATH_ELLIPSIS | DT_END_ELLIPSIS,
            );
        }
        // USER32 draws an unthemed system arrow after WM_DRAWITEM. Give it
        // a contrasting chip when the menu and the system ink are both dark.
        if item.kind == Kind::Submenu {
            let ink = GetSysColor(COLOR_MENUTEXT);
            let light =
                |v: u32| (v & 255) * 299 + ((v >> 8) & 255) * 587 + (v >> 16) * 114 > 145000;
            let chip = light(bg) == light(ink);
            if chip {
                let center = r.right - px(10);
                fill(
                    dc,
                    RECT {
                        left: center - px(8),
                        right: center + px(8),
                        top: mid - px(8),
                        bottom: mid + px(8),
                    },
                    if light(ink) {
                        0x303030
                    } else {
                        palette::mix(c.accent, 0xffffff, 6)
                    },
                    px(8),
                );
            }
            if preview {
                let x = r.right - px(12);
                glyph(
                    dc,
                    if chip { ink } else { c.muted },
                    &[(x, mid - px(4)), (x + px(4), mid), (x, mid + px(4))],
                );
            }
        }
    }
}

fn inset(r: RECT, dx: i32, dy: i32) -> RECT {
    RECT {
        left: r.left + dx,
        right: r.right - dx,
        top: r.top + dy,
        bottom: r.bottom - dy,
    }
}

unsafe fn fill(dc: HDC, r: RECT, color: u32, diameter: i32) {
    SetDCBrushColor(dc, color);
    if diameter == 0 {
        FillRect(dc, &r, GetStockObject(DC_BRUSH));
    } else {
        RoundRect(
            dc,
            r.left,
            r.top,
            r.right + 1,
            r.bottom + 1,
            diameter,
            diameter,
        );
    }
}

unsafe fn glyph<const N: usize>(dc: HDC, color: u32, points: &[(i32, i32); N]) {
    let points = points.map(|(x, y)| POINT { x, y });
    SetDCBrushColor(dc, color);
    Polygon(dc, points.as_ptr(), N as i32);
}

unsafe fn label(dc: HDC, mut r: RECT, text: &[u16], ink: u32, flags: u32) {
    if r.left < r.right && !text.is_empty() {
        SetTextColor(dc, ink);
        DrawTextW(
            dc,
            text.as_ptr(),
            text.len() as i32,
            &mut r,
            flags | DT_NOPREFIX | DT_SINGLELINE | DT_VCENTER,
        );
    }
}

struct Level {
    handle: HMENU,
    first: u32,
    page: Page,
}

impl Level {
    fn mnemonic(&self, key: char) -> LRESULT {
        // outline assigns unique keys per level. WM_MENUCHAR needs the local
        // position (including disabled items), NOT our tree-wide command ID.
        self.page
            .items
            .iter()
            .position(|i| i.key.is_some_and(|c| c.eq_ignore_ascii_case(&key)))
            .and_then(|pos| u16::try_from(pos).ok())
            .map_or(0, |pos| ((MNC_EXECUTE << 16) | pos as u32) as LRESULT)
    }
}

struct Popup {
    owner: HWND,
    root: HMENU,
    brush: HBRUSH,
    levels: Vec<Level>,
}

impl Drop for Popup {
    fn drop(&mut self) {
        unsafe {
            DestroyMenu(self.root); // also owns every successfully attached submenu
            DeleteObject(self.brush);
        }
    }
}

impl Popup {
    unsafe fn build(
        owner: HWND,
        cfg: &Config,
        rows: Vec<Row>,
        dpi: u32,
        limit: SIZE,
    ) -> Option<(Self, Vec<Option<Command>>)> {
        let m = Measure::new(cfg, dpi, limit.cx);
        let mut popup = Self {
            owner,
            root: CreatePopupMenu(),
            brush: CreateSolidBrush(m.style.colors.bg),
            levels: Vec::new(),
        };
        if popup.root.is_null() || popup.brush.is_null() {
            return None;
        }
        let mut commands = Vec::with_capacity(rows.len());
        popup.add(popup.root, rows, &m, &mut commands, &mut Vec::new())?;
        let info = MENUINFO {
            cbSize: size_of::<MENUINFO>() as u32,
            fMask: MIM_STYLE | MIM_BACKGROUND | MIM_MAXHEIGHT | MIM_APPLYTOSUBMENUS,
            dwStyle: MNS_NOCHECK,
            cyMax: limit.cy as u32,
            hbrBack: popup.brush,
            ..Default::default()
        };
        (SetMenuInfo(popup.root, &info) != 0).then_some((popup, commands))
    }

    unsafe fn add(
        &mut self,
        handle: HMENU,
        mut rows: Vec<Row>,
        m: &Measure,
        commands: &mut Vec<Option<Command>>,
        buf: &mut Vec<u16>,
    ) -> Option<()> {
        let first = commands.len() as u32 + 1;
        let level = self.levels.len();
        self.levels.push(Level {
            handle,
            first,
            page: Page::measure(m, &rows),
        });
        // Allocate a contiguous ID range per page, including non-command items.
        commands.extend(rows.iter_mut().map(|row| row.action.take()));
        for (pos, row) in rows.into_iter().enumerate() {
            let item = &self.levels[level].page.items[pos];
            let mut info = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_FTYPE | MIIM_DATA | MIIM_ID | MIIM_STATE,
                fType: MFT_OWNERDRAW,
                fState: if item.checked {
                    MFS_CHECKED
                } else {
                    MFS_ENABLED
                },
                wID: first + pos as u32,
                // WM_MEASUREITEM lacks hwndItem. Use the HMENU itself as an
                // opaque cookie, not a pointer into our command or page data.
                dwItemData: handle as usize,
                ..Default::default()
            };
            if item.kind == Kind::Divider {
                info.fType |= MFT_SEPARATOR;
                info.fState = MFS_DISABLED;
            } else {
                item.native_text(buf);
                info.fMask |= MIIM_STRING;
                info.dwTypeData = buf.as_mut_ptr();
                info.cch = (buf.len() - 1) as u32;
                if item.kind == Kind::Hint {
                    info.fState = MFS_DISABLED;
                } else if item.kind == Kind::Submenu {
                    info.fMask |= MIIM_SUBMENU;
                    info.hSubMenu = CreatePopupMenu();
                    if info.hSubMenu.is_null() {
                        return None;
                    }
                }
            }
            if InsertMenuItemW(handle, pos as u32, 1, &info) == 0 {
                if !info.hSubMenu.is_null() {
                    DestroyMenu(info.hSubMenu);
                }
                return None;
            }
            if !info.hSubMenu.is_null() {
                self.add(info.hSubMenu, row.children, m, commands, buf)?;
            }
        }
        Some(())
    }

    fn item(&self, cookie: usize, id: u32) -> Option<(&Page, &Item)> {
        let n = self.levels.partition_point(|level| level.first <= id);
        let level = self.levels.get(n.checked_sub(1)?)?;
        if level.handle as usize != cookie {
            return None;
        }
        let item = level.page.items.get((id - level.first) as usize)?;
        Some((&level.page, item))
    }

    unsafe fn message(&self, msg: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_MEASUREITEM if w == 0 && l != 0 => {
                let mi = &mut *(l as *mut MEASUREITEMSTRUCT);
                if mi.CtlType != ODT_MENU {
                    return None;
                }
                let (page, item) = self.item(mi.itemData, mi.itemID)?;
                mi.itemWidth = page.size.cx as u32;
                mi.itemHeight = item.height as u32;
                Some(1)
            }
            WM_DRAWITEM if w == 0 && l != 0 => {
                let di = &*(l as *const DRAWITEMSTRUCT);
                if di.CtlType != ODT_MENU || di.hwndItem as usize != di.itemData || di.hDC.is_null()
                {
                    return None;
                }
                let (page, item) = self.item(di.itemData, di.itemID)?;
                let selected = di.itemState & ODS_SELECTED != 0;
                page.paint(di.hDC, di.rcItem, || {
                    page.row(di.hDC, di.rcItem, item, selected, false)
                });
                Some(1)
            }
            WM_MENUCHAR => {
                let level = self
                    .levels
                    .iter()
                    .find(|level| level.handle == l as HMENU)?;
                Some(level.mnemonic(char::from_u32(w as u16 as u32)?))
            }
            _ => None,
        }
    }
}

// Keep a strong owner across nested message dispatch without storing any Rust
// pointer in USER32. Release the RefCell borrow *before* drawing or forwarding.
thread_local! {
    static ACTIVE: RefCell<Vec<Rc<Popup>>> = const { RefCell::new(Vec::new()) };
}

unsafe extern "system" fn subclass(
    owner: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    if msg == WM_NCDESTROY {
        RemoveWindowSubclass(owner, Some(subclass), id);
    } else if matches!(msg, WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR) {
        let popup = ACTIVE.with_borrow(|stack| {
            stack
                .iter()
                .rev()
                .find(|p| p.owner == owner && p.root as usize == id)
                .cloned()
        });
        if let Some(result) = popup.and_then(|p| p.message(msg, w, l)) {
            return result;
        }
    }
    DefSubclassProc(owner, msg, w, l)
}

struct Hook {
    owner: HWND,
    root: HMENU,
}

impl Hook {
    unsafe fn install(popup: Popup) -> Option<Self> {
        let (owner, root) = (popup.owner, popup.root);
        if SetWindowSubclass(owner, Some(subclass), root as usize, 0) == 0 {
            return None;
        }
        ACTIVE.with_borrow_mut(|stack| stack.push(Rc::new(popup)));
        Some(Self { owner, root })
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        unsafe { RemoveWindowSubclass(self.owner, Some(subclass), self.root as usize) };
        ACTIVE.with_borrow_mut(|stack| {
            let pos = stack.iter().rposition(|p| p.root == self.root).unwrap();
            stack.swap_remove(pos)
        });
    }
}

pub(super) fn track(owner: HWND, point: POINT, cfg: &Config, rows: Vec<Row>) -> Command {
    if rows.is_empty() {
        return Command::Close;
    }
    unsafe {
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return Command::Close;
        }
        let (mut dpi, mut y) = (0, 0);
        if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut y) != 0 {
            dpi = GetDpiForWindow(owner);
        }
        let work = info.rcWork;
        let px = |n| (n * dpi as i32 + 48) / 96;
        let limit = SIZE {
            cx: (work.right - work.left - px(48)).min(px(720)),
            cy: (work.bottom - work.top - px(24)).max(1),
        };
        let Some((popup, mut commands)) = Popup::build(owner, cfg, rows, dpi, limit) else {
            return Command::Close;
        };
        SetForegroundWindow(owner);
        let Some(hook) = Hook::install(popup) else {
            return Command::Close;
        };
        let id = TrackPopupMenuEx(
            hook.root,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            point.x,
            point.y,
            owner,
            null(),
        );
        let command = (id as usize)
            .checked_sub(1)
            .and_then(|n| commands.get_mut(n))
            .and_then(Option::take)
            .map(super::modified)
            .unwrap_or(Command::Close);
        drop(hook);
        PostMessageW(owner, WM_NULL, 0, 0);
        command
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::core::w;

    struct Owner(HWND);

    impl Drop for Owner {
        fn drop(&mut self) {
            unsafe { DestroyWindow(self.0) };
        }
    }

    #[test]
    fn native_strings_escape_names_and_paths_and_mnemonics_use_the_active_level() {
        let paths = [r"C:\one\A&B", r"D:\two\A&B"];
        let children = paths
            .iter()
            .zip(['A', 'B'])
            .map(|(&path, key)| Row {
                label: "A&B".into(),
                path: Some(path.into()),
                key: Some(key),
                action: Some(Command::Choose(path.into())),
                ..Row::default()
            })
            .collect();
        let rows = vec![
            Row {
                label: "当前操作".into(),
                ..Row::default()
            },
            Row {
                label: "目录".into(),
                key: Some('A'),
                children,
                ..Row::default()
            },
        ];
        let cfg = Config::from_text("[基础配置]");
        unsafe {
            let owner = Owner(CreateWindowExW(
                0,
                w!("STATIC"),
                null(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                null_mut(),
                null_mut(),
                null(),
            ));
            assert!(!owner.0.is_null());
            let (popup, _commands) =
                Popup::build(owner.0, &cfg, rows, 96, SIZE { cx: 440, cy: 400 }).unwrap();
            let hook = Hook::install(popup).unwrap();
            let sub = GetSubMenu(hook.root, 1);
            assert!(!sub.is_null());
            for (pos, expected) in [r"(&A) A&&B   C:\one\A&&B", r"(&B) A&&B   D:\two\A&&B"]
                .iter()
                .enumerate()
            {
                let mut buf = [0u16; 128];
                let mut info = MENUITEMINFOW {
                    cbSize: size_of::<MENUITEMINFOW>() as u32,
                    fMask: MIIM_STRING | MIIM_FTYPE | MIIM_DATA | MIIM_ID,
                    dwTypeData: buf.as_mut_ptr(),
                    cch: buf.len() as u32,
                    ..Default::default()
                };
                assert_ne!(GetMenuItemInfoW(sub, pos as u32, 1, &mut info), 0);
                assert_ne!(info.fType & MFT_OWNERDRAW, 0);
                assert_eq!(
                    String::from_utf16_lossy(&buf[..info.cch as usize]),
                    *expected
                );

                let mut mi = MEASUREITEMSTRUCT {
                    CtlType: ODT_MENU,
                    itemData: info.dwItemData,
                    itemID: info.wID,
                    ..Default::default()
                };
                let measure = |mi: &mut MEASUREITEMSTRUCT| {
                    SendMessageW(owner.0, WM_MEASUREITEM, 0, mi as *mut _ as isize)
                };
                assert_eq!(measure(&mut mi), 1);
                assert!(mi.itemWidth > 0 && mi.itemHeight > 0);
                // An ID from this submenu does not authorize another popup
                // (or an unrelated control) to use our measurement handler.
                mi.itemWidth = 0;
                mi.itemData = hook.root as usize;
                measure(&mut mi);
                assert_eq!(mi.itemWidth, 0);
                mi.itemData = info.dwItemData;
                mi.CtlType = windows_sys::Win32::UI::Controls::ODT_LISTBOX;
                measure(&mut mi);
                assert_eq!(mi.itemWidth, 0);
            }
            let key = |menu: HMENU, c: u8| {
                let w = (MF_POPUP << 16) | c as u32;
                SendMessageW(owner.0, WM_MENUCHAR, w as usize, menu as isize)
            };
            let execute = (MNC_EXECUTE << 16) as isize;
            assert_eq!(key(hook.root, b'a'), execute | 1);
            assert_eq!(key(sub, b'a'), execute);
            assert_eq!(key(sub, b'B'), execute | 1);
            assert_eq!(key(hook.root, b'B'), 0);
        }
    }
}
