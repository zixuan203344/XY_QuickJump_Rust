use super::*;
use windows_sys::Win32::Foundation::{RECT, SIZE};
use windows_sys::Win32::UI::Controls::{
    CDDS_PREPAINT, CDIS_DISABLED, CDIS_FOCUS, CDIS_HOT, CDIS_SELECTED, CDRF_SKIPDEFAULT,
    DRAWITEMSTRUCT, NMCUSTOMDRAW, NMHDR, NM_CUSTOMDRAW,
};

pub(super) const BRAND: i32 = 60;
pub(super) const SECTION: i32 = 61;
pub(super) const NOTE: i32 = 62;
pub(super) const FOOTNOTE: i32 = 63;
const SIDEBAR: i32 = 154;
const FOOTER: i32 = 410;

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
const BLUE: u32 = rgb(0x195cc7);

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
    let sidebar = px(hwnd, SIDEBAR);
    let footer = px(hwnd, FOOTER);
    fill(dc, r, WHITE);
    fill(
        dc,
        RECT {
            right: sidebar,
            ..r
        },
        RAIL,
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
    let bg = if id == FOOTNOTE { FOOT } else { WHITE };
    SetTextColor(
        dc,
        if matches!(id, NOTE | FOOTNOTE) {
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
        fill(dc, r, RAIL);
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
        let width = text(dc, item.hwndItem, r, BLUE, DT_LEFT);
        r.left += width + px(hwnd, 12);
        r.top = (r.top + r.bottom) / 2;
        r.bottom = r.top + 1;
        fill(dc, r, LINE);
    }
    RestoreDC(dc, saved);
    1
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
    let foot = matches!(id, IDOK | IDCANCEL | RESET);
    let color = (widgets::PICK..widgets::PICK + 4).contains(&id);
    if !(nav
        || group
        || foot
        || color
        || matches!(id, BROWSE | ADD | PICK_ALLOW | PICK_BLOCK)
        || (RECORD..RECORD + 6).contains(&id))
    {
        return 0;
    }
    let dc = draw.hdc;
    let state = draw.uItemState;
    let child = draw.hdr.hwndFrom;
    let selected = (nav || group) && SendMessageW(child, BM_GETCHECK, 0, 0) != 0;
    let hot = state & CDIS_HOT != 0;
    let pressed = state & CDIS_SELECTED != 0;
    let base = if nav {
        RAIL
    } else if foot {
        FOOT
    } else {
        WHITE
    };
    let (bg, border, ink) = if state & CDIS_DISABLED != 0 {
        (base, LINE, rgb(0x96a2b1))
    } else if id == IDOK {
        let c = if pressed {
            rgb(0x114895)
        } else if hot {
            rgb(0x2572e9)
        } else {
            BLUE
        };
        (c, c, WHITE)
    } else if selected {
        (rgb(0xdceaff), rgb(0xdceaff), BLUE)
    } else if pressed || hot {
        (rgb(0xeaf2ff), rgb(0x9dbded), BLUE)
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
            fill(dc, marker, BLUE);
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
    text(dc, child, r, ink, if nav { DT_LEFT } else { DT_CENTER });
    if state & CDIS_FOCUS != 0
        && SendMessageW(child, WM_QUERYUISTATE, 0, 0) & UISF_HIDEFOCUS as isize == 0
    {
        let mut focus = draw.rc;
        InflateRect(&mut focus, -3, -3);
        DrawFocusRect(dc, &focus);
    }
    RestoreDC(dc, saved);
    SetWindowLongPtrW(hwnd, 0, CDRF_SKIPDEFAULT as isize);
    1
}
