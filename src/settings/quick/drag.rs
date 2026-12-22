use super::*;
use windows_sys::Win32::UI::Controls::{
    CDDS_POSTPAINT, CDDS_PREPAINT, CDRF_NOTIFYPOSTPAINT, LVM_GETITEMRECT, LVM_GETTOPINDEX,
    LVM_SCROLL, NMCUSTOMDRAW,
};

// Capture belongs to the dialog, not to a Rust object behind a window pointer.
// The property stores the original row + 1 until capture ends.
const FROM: *const u16 = w!("XYJump.QuickDrag");
const SCROLL: usize = (WM_APP + 62) as usize;

pub(super) unsafe fn begin(hwnd: HWND, index: i32) {
    if index < 0 || SetPropW(hwnd, FROM, (index + 1) as _) == 0 {
        return;
    }
    SetCapture(hwnd);
    if GetCapture() != hwnd {
        RemovePropW(hwnd, FROM);
        return;
    }
    SetTimer(hwnd, SCROLL, 80, None);
    gap(hwnd, false);
}

pub(super) unsafe fn cancel(hwnd: HWND) -> bool {
    if RemovePropW(hwnd, FROM).is_null() {
        return false;
    }
    KillTimer(hwnd, SCROLL);
    let list = GetDlgItem(hwnd, LIST);
    if !list.is_null() {
        SetWindowLongPtrW(list, GWLP_USERDATA, 0);
        InvalidateRect(list, null(), 0);
    }
    if GetCapture() == hwnd {
        ReleaseCapture();
    }
    true
}

pub(super) unsafe fn dialog(hwnd: HWND, msg: u32, wp: WPARAM) -> Option<isize> {
    match msg {
        WM_MOUSEMOVE | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_CANCELMODE | WM_CAPTURECHANGED => {}
        WM_TIMER if wp == SCROLL => {}
        WM_PARENTNOTIFY if wp as u16 as u32 == WM_DESTROY && (wp >> 16) as i32 == LIST => {}
        _ => return None,
    }
    let source = GetPropW(hwnd, FROM) as usize;
    if source == 0 {
        return None;
    }
    match msg {
        WM_MOUSEMOVE | WM_TIMER => {
            gap(hwnd, msg == WM_TIMER);
        }
        WM_LBUTTONUP => {
            let before = gap(hwnd, false);
            cancel(hwnd);
            if before > 0 {
                PostMessageW(hwnd, DROP_ROW, source - 1, before - 1);
            }
        }
        _ => {
            cancel(hwnd);
        }
    }
    Some(1)
}

unsafe fn row_rect(list: HWND, index: usize) -> RECT {
    let mut rect = RECT::default(); // LVIR_BOUNDS
    SendMessageW(list, LVM_GETITEMRECT, index, &mut rect as *mut _ as isize);
    rect
}

// Report view has fixed-height rows. Work from the first visible row rather
// than the client origin, so the header and the current scroll offset count.
unsafe fn gap(hwnd: HWND, scroll: bool) -> isize {
    let list = GetDlgItem(hwnd, LIST);
    let mut point = POINT::default();
    GetCursorPos(&mut point);
    ScreenToClient(list, &mut point);
    let mut client = RECT::default();
    GetClientRect(list, &mut client);
    let top = SendMessageW(list, LVM_GETTOPINDEX, 0, 0) as usize;
    let first = row_rect(list, top);
    let height = first.bottom - first.top;
    let mut mark = 0;
    if (0..client.right).contains(&point.x)
        && (-height..client.bottom + height).contains(&point.y)
        && height > 0
        && client.bottom > first.top
    {
        let mut start = top;
        if scroll {
            let dy = if point.y < first.top + height / 2 {
                -height
            } else if point.y >= client.bottom - height / 2 {
                height
            } else {
                0
            };
            if dy != 0 {
                SendMessageW(list, LVM_SCROLL, 0, dy as isize);
                start = SendMessageW(list, LVM_GETTOPINDEX, 0, 0) as usize;
            }
        }
        let y = point.y.clamp(first.top, client.bottom) - first.top;
        let before = start + ((y + height / 2) / height) as usize;
        let count = SendMessageW(list, LVM_GETITEMCOUNT, 0, 0) as usize;
        mark = before.min(count) as isize + 1;
    }
    SetCursor(LoadCursorW(
        null_mut(),
        if mark > 0 { IDC_SIZEALL } else { IDC_NO },
    ));
    if GetWindowLongPtrW(list, GWLP_USERDATA) != mark {
        SetWindowLongPtrW(list, GWLP_USERDATA, mark);
        InvalidateRect(list, null(), 0);
    }
    mark
}

// A report-view list does not reliably draw LVM_SETINSERTMARK. Paint the gap
// in the list's own post-paint pass so double buffering and scrolling retain it.
pub(super) unsafe fn paint(hwnd: HWND, lp: LPARAM, before: isize) -> isize {
    let draw = &*(lp as *const NMCUSTOMDRAW);
    match draw.dwDrawStage {
        CDDS_PREPAINT => {
            SetWindowLongPtrW(hwnd, 0, CDRF_NOTIFYPOSTPAINT as isize);
            1
        }
        CDDS_POSTPAINT => {
            let list = draw.hdr.hwndFrom;
            let y = if before == 0 {
                row_rect(list, 0).top
            } else {
                row_rect(list, before as usize - 1).bottom
            };
            let mut line = RECT::default();
            GetClientRect(list, &mut line);
            let dpi = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as i32;
            let thickness = ((3 * dpi + 48) / 96).max(1);
            line.top = (y - thickness / 2).min(line.bottom - thickness);
            line.bottom = line.top + thickness;
            FillRect(draw.hdc, &line, GetSysColorBrush(COLOR_HIGHLIGHT));
            0
        }
        _ => 0,
    }
}
