use super::*;
use windows_sys::Win32::Foundation::{RECT, SIZE};
use windows_sys::Win32::UI::Controls::{
    CDDS_PREPAINT, CDIS_DISABLED, CDIS_FOCUS, CDIS_HOT, CDIS_SELECTED, CDRF_SKIPDEFAULT,
    DRAWITEMSTRUCT, NMCUSTOMDRAW, NMHDR, NM_CUSTOMDRAW,
};

pub(super) const BRAND: i32 = 60;
pub(super) const SECTION: i32 = 61;
pub(super) const NOTE: i32 = 62;
const SIDEBAR: i32 = 154;

// Colors are specified as RGB here; Win32 COLORREF stores them in BGR order.
const fn rgb(value: u32) -> u32 {
    value.swap_bytes() >> 8
}
const WHITE: u32 = rgb(0xffffff);
const RAIL: u32 = rgb(0xf3f6fb);
const FOOT: u32 = rgb(0xf8fafc);
const TEXT: u32 = rgb(0x1c304a);
const MUTED: u32 = rgb(0x596b80);
const LINE: u32 = rgb(0xdce4ee);
const PALETTE_ID: *const u16 = w!("XYJump.SettingsPalette");

pub(super) unsafe fn select(hwnd: HWND, name: &str) {
    let index = palette::index(name);
    if index == 0 {
        RemovePropW(hwnd, PALETTE_ID);
    } else {
        SetPropW(hwnd, PALETTE_ID, index as _);
    }
}

// Swatches belong to the appearance page, not the light settings shell.
// The control owns this small value for the lifetime of the page.
pub(super) unsafe fn swatches(hwnd: HWND, dark: bool, style: palette::Interface) {
    for id in SWATCHES {
        let button = GetDlgItem(hwnd, id);
        let mode = (dark as isize) | (((style == palette::Interface::Fluent) as isize) << 1);
        SetWindowLongPtrW(button, GWLP_USERDATA, mode);
        InvalidateRect(button, null(), 0);
    }
}

unsafe fn active(hwnd: HWND) -> usize {
    GetPropW(hwnd, PALETTE_ID) as usize
}

fn accent(index: usize) -> u32 {
    if index == 0 {
        rgb(0x195cc7)
    } else {
        PALETTES[index].light.accent
    }
}

fn rail(index: usize) -> u32 {
    if index == 0 {
        RAIL
    } else {
        PALETTES[index].light.background
    }
}

unsafe fn px(hwnd: HWND, n: i32) -> i32 {
    let scale = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as i32;
    (n * scale + 48) / 96
}

unsafe fn fill(dc: HDC, rect: RECT, color: u32) {
    SetDCBrushColor(dc, color);
    FillRect(dc, &rect, GetStockObject(DC_BRUSH));
}

pub(super) unsafe fn background(hwnd: HWND, dc: HDC) {
    let mut r = RECT::default();
    GetClientRect(hwnd, &mut r);
    let offset = Preview::left_inset(hwnd);
    let sidebar = offset + px(hwnd, SIDEBAR);
    let footer = r.bottom - px(hwnd, 54);
    fill(dc, r, WHITE);
    fill(
        dc,
        RECT {
            left: offset,
            right: sidebar,
            ..r
        },
        rail(active(hwnd)),
    );
    fill(
        dc,
        RECT {
            left: sidebar,
            right: sidebar + 1,
            ..r
        },
        LINE,
    );
    fill(dc, RECT { top: footer, ..r }, FOOT);
    fill(
        dc,
        RECT {
            top: footer,
            bottom: footer + 1,
            ..r
        },
        LINE,
    );
}

pub(super) unsafe fn colors(dc: HDC, child: HWND) -> isize {
    let id = GetDlgCtrlID(child);
    let disabled = IsWindowEnabled(child) == 0;
    let bg = if disabled { rgb(0xf2f4f7) } else { WHITE };
    SetTextColor(
        dc,
        if matches!(id, NOTE | SDK_INFO) {
            MUTED
        } else {
            TEXT
        },
    );
    SetBkColor(dc, bg);
    SetDCBrushColor(dc, bg);
    GetStockObject(DC_BRUSH) as isize
}

unsafe fn text(dc: HDC, child: HWND, mut r: RECT, color: u32, align: u32) -> i32 {
    let mut label = [0u16; 96];
    let len = GetWindowTextW(child, label.as_mut_ptr(), label.len() as i32);
    let font = SendMessageW(child, WM_GETFONT, 0, 0);
    let old = SelectObject(dc, font as _);
    SetTextColor(dc, color);
    SetBkMode(dc, TRANSPARENT as i32);
    DrawTextW(
        dc,
        label.as_ptr(),
        len,
        &mut r,
        align | DT_VCENTER | DT_SINGLELINE | DT_HIDEPREFIX,
    );
    let mut size = SIZE::default();
    GetTextExtentPoint32W(dc, label.as_ptr(), len, &mut size);
    SelectObject(dc, old);
    size.cx
}

pub(super) unsafe fn heading(hwnd: HWND, l: LPARAM) -> isize {
    let item = &*(l as *const DRAWITEMSTRUCT);
    let dc = item.hDC;
    let mut r = item.rcItem;
    let saved = SaveDC(dc);
    if item.CtlID == BRAND as u32 {
        fill(dc, r, rail(active(hwnd)));
        let icon = SendMessageW(hwnd, WM_GETICON, ICON_BIG as usize, 0);
        let size = px(hwnd, 28);
        DrawIconEx(
            dc,
            0,
            (r.bottom - size) / 2,
            icon as _,
            size,
            size,
            0,
            null_mut(),
            DI_NORMAL,
        );
        r.left += px(hwnd, 37);
        text(dc, item.hwndItem, r, TEXT, DT_LEFT);
    } else {
        fill(dc, r, WHITE);
        let width = text(dc, item.hwndItem, r, accent(active(hwnd)), DT_LEFT);
        r.left += width + px(hwnd, 12);
        r.top = (r.top + r.bottom) / 2;
        r.bottom = r.top + 1;
        fill(dc, r, LINE);
    }
    RestoreDC(dc, saved);
    1
}

unsafe fn look_switch(hwnd: HWND, draw: &NMCUSTOMDRAW, checked: bool, accent: u32, ink: u32) {
    let dc = draw.hdc;
    let state = draw.uItemState;
    let width = px(hwnd, 36);
    let height = px(hwnd, 20);
    let gap = px(hwnd, 10);
    // Center the track and caption as one unit, even when the page stretches.
    let mut label = draw.rc;
    label.left += width + gap;
    let caption = text(dc, draw.hdr.hwndFrom, label, ink, DT_CENTER);
    let right = (label.left + label.right - caption) / 2 - gap;
    let left = right - width;
    let top = (label.top + label.bottom - height) / 2;

    let track = if checked { accent } else { rgb(0x8998ab) };
    let track = if state & CDIS_DISABLED != 0 {
        palette::mix(track, WHITE, 8)
    } else if state & CDIS_SELECTED != 0 {
        palette::mix(track, 0, 4)
    } else if state & CDIS_HOT != 0 {
        palette::mix(track, 0, 2)
    } else {
        track
    };
    SetDCPenColor(dc, track);
    SetDCBrushColor(dc, track);
    RoundRect(dc, left, top, right, top + height, height, height);

    let inset = px(hwnd, if state & CDIS_SELECTED != 0 { 2 } else { 3 });
    let diameter = height - 2 * inset;
    let x = if checked {
        right - inset - diameter
    } else {
        left + inset
    };
    let y = top + inset;
    SetDCPenColor(dc, WHITE);
    SetDCBrushColor(dc, WHITE);
    Ellipse(dc, x, y, x + diameter, y + diameter);
}

// Keep native button semantics (radio navigation, accelerators and focus).
// Only replace their paint pass; checkboxes and input controls stay native.
pub(super) unsafe fn button(hwnd: HWND, l: LPARAM) -> isize {
    if (*(l as *const NMHDR)).code != NM_CUSTOMDRAW {
        return 0;
    }
    let draw = &*(l as *const NMCUSTOMDRAW);
    if draw.dwDrawStage != CDDS_PREPAINT {
        return 0;
    }
    let id = draw.hdr.idFrom as i32;
    let nav = (NAV..NAV + PAGES.len() as i32).contains(&id);
    let group = (GROUP..GROUP + 6).contains(&id);
    let foot = matches!(id, IDOK | IDCANCEL | RESET | RESET_ALL | APPLY | UNDO);
    let color = (widgets::PICK..widgets::PICK + 4).contains(&id);
    let swatch = SWATCHES.contains(&id);
    let look = LOOKS.contains(&id);
    if !(nav
        || swatch
        || look
        || quick::button(id)
        || id == appearance::EDIT_MENU
        || group
        || foot
        || color
        || matches!(
            id,
            BROWSE
                | ADD
                | PICK_ALLOW
                | PICK_BLOCK
                | PICK_DIAGNOSE
                | jump::ADD
                | jump::EDIT
                | jump::DELETE
                | jump::TOGGLE
                | jump::PICK
                | SDK_AUTO
                | SDK_BROWSE
                | about::GITHUB
                | about::ORIGINAL
                | about::CHECK
                | about::INSTALL
        )
        || (RECORD..RECORD + 6).contains(&id))
    {
        return 0;
    }
    let dc = draw.hdc;
    let state = draw.uItemState;
    let child = draw.hdr.hwndFrom;
    let selected = (nav || group || look) && SendMessageW(child, BM_GETCHECK, 0, 0) != 0;
    let focused = state & CDIS_FOCUS != 0
        && SendMessageW(child, WM_QUERYUISTATE, 0, 0) & UISF_HIDEFOCUS as isize == 0;
    let hot = state & CDIS_HOT != 0;
    let pressed = state & CDIS_SELECTED != 0;
    let index = active(hwnd);
    let accent = accent(index);
    let base = if nav {
        rail(index)
    } else if foot {
        FOOT
    } else {
        WHITE
    };
    let (bg, border, ink) = if state & CDIS_DISABLED != 0 {
        (base, LINE, rgb(0x96a2b1))
    } else if look {
        let tint = if pressed {
            3
        } else if selected {
            2
        } else if hot {
            1
        } else {
            0
        };
        let border = if focused {
            accent
        } else if hot || pressed {
            palette::mix(WHITE, accent, 6)
        } else if selected {
            palette::mix(WHITE, accent, 4)
        } else {
            LINE
        };
        (
            palette::mix(WHITE, accent, tint),
            border,
            if selected { accent } else { TEXT },
        )
    } else if swatch {
        let n = (id - SWATCH + 1) as usize;
        let mode = GetWindowLongPtrW(child, GWLP_USERDATA);
        let dark = mode & 1 != 0;
        let style = if mode & 2 != 0 {
            palette::Interface::Fluent
        } else {
            palette::Interface::Modern
        };
        let colors = PALETTES[n].colors(dark, style);
        if n == index || pressed || hot {
            (
                colors.accent,
                colors.accent,
                if dark { TEXT } else { WHITE },
            )
        } else {
            (colors.background, colors.background, colors.accent)
        }
    } else if id == IDOK {
        let c = if pressed {
            palette::mix(accent, 0, 4)
        } else if hot {
            palette::mix(accent, WHITE, 1)
        } else {
            accent
        };
        (c, c, WHITE)
    } else if selected {
        let fill = palette::mix(base, accent, 2);
        (fill, fill, accent)
    } else if pressed || hot {
        (
            palette::mix(WHITE, accent, 1),
            palette::mix(WHITE, accent, 6),
            accent,
        )
    } else if nav {
        (base, base, TEXT)
    } else {
        (WHITE, rgb(0xcbd6e3), TEXT)
    };
    let saved = SaveDC(dc);
    let mut r = draw.rc;
    fill(dc, r, base);
    SelectObject(dc, GetStockObject(DC_PEN));
    SelectObject(dc, GetStockObject(DC_BRUSH));
    SetDCPenColor(dc, border);
    SetDCBrushColor(dc, bg);
    let d = px(hwnd, 10);
    RoundRect(dc, r.left, r.top, r.right, r.bottom, d, d);
    if nav {
        if selected {
            let marker = RECT {
                left: px(hwnd, 4),
                right: px(hwnd, 7),
                top: px(hwnd, 7),
                bottom: r.bottom - px(hwnd, 7),
            };
            fill(dc, marker, accent);
        }
        r.left += px(hwnd, 17);
    }
    if color {
        let edit = GetDlgItem(hwnd, id - widgets::PICK + widgets::COLOR);
        let sample = crate::colorref(&window_text(edit)).unwrap_or(WHITE);
        SetDCBrushColor(dc, sample);
        SetDCPenColor(dc, rgb(0xa2afbf));
        RoundRect(
            dc,
            px(hwnd, 5),
            px(hwnd, 6),
            px(hwnd, 20),
            px(hwnd, 21),
            4,
            4,
        );
        r.left += px(hwnd, 19);
    }
    if look {
        look_switch(hwnd, draw, selected, accent, ink);
    } else if matches!(id, about::GITHUB | about::ORIGINAL) {
        let size = px(hwnd, 22);
        let icon = LoadImageW(
            GetModuleHandleW(null()),
            2 as _,
            IMAGE_ICON,
            size,
            size,
            LR_SHARED,
        );
        DrawIconEx(
            dc,
            (r.right - size) / 2,
            (r.bottom - size) / 2,
            icon,
            size,
            size,
            0,
            null_mut(),
            DI_NORMAL,
        );
    } else {
        text(dc, child, r, ink, if nav { DT_LEFT } else { DT_CENTER });
    }
    if focused && !look {
        let mut focus = draw.rc;
        InflateRect(&mut focus, -3, -3);
        DrawFocusRect(dc, &focus);
    }
    RestoreDC(dc, saved);
    SetWindowLongPtrW(hwnd, 0, CDRF_SKIPDEFAULT as isize);
    1
}
