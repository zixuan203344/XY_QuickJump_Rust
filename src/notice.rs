//! Short-lived feedback on the caller's message loop, independent of the tray.
use std::{
    cell::RefCell,
    collections::VecDeque,
    hash::{DefaultHasher, Hash, Hasher},
    mem::size_of,
    ptr::{null, null_mut},
    sync::LazyLock,
    time::{Duration, Instant},
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
    },
};

const CLASS: *const u16 = w!("XYQuickJump.Rust.Notice");
const TEXT_FLAGS: u32 = DT_NOPREFIX | DT_WORDBREAK | DT_EDITCONTROL;
const FADE_MS: u32 = 200;
const ALPHA: u8 = 248;

static REGISTERED: LazyLock<bool> = LazyLock::new(|| unsafe {
    RegisterClassW(&WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: GetModuleHandleW(null()),
        lpszClassName: CLASS,
        ..Default::default()
    }) != 0
});

struct Notice {
    hwnd: HWND,
    font: HFONT,
    text: Vec<u16>,
    body: RECT,
    accent: u32,
    expires: Instant,
}

impl Notice {
    unsafe fn paint(&self, dc: HDC, mut area: RECT) {
        let brush = GetStockObject(DC_BRUSH);
        SetDCBrushColor(dc, 0x342b26);
        FillRect(dc, &area, brush);
        area.right = self.body.left / 4;
        SetDCBrushColor(dc, self.accent);
        FillRect(dc, &area, brush);
        let old = SelectObject(dc, self.font);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, 0xffffff);
        let mut body = self.body;
        DrawTextW(
            dc,
            self.text.as_ptr(),
            self.text.len() as i32,
            &mut body,
            TEXT_FLAGS | DT_END_ELLIPSIS,
        );
        SelectObject(dc, old);
    }
}

impl Drop for Notice {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.font);
        }
    }
}

thread_local! {
    static ACTIVE: RefCell<Option<Notice>> = const { RefCell::new(None) };
    static ERRORS: RefCell<VecDeque<(u64, Instant)>> = const { RefCell::new(VecDeque::new()) };
}

// A failing poll must neither pin the window open nor drown out another error.
// Keep only fingerprints, not a history of potentially long user paths.
fn repeated_error(text: &str) -> bool {
    let mut hash = DefaultHasher::new();
    text.hash(&mut hash);
    let key = hash.finish();
    ERRORS.with_borrow_mut(|recent| {
        let now = Instant::now();
        recent.retain(|&(_, until)| until > now);
        if recent.iter().any(|&(id, _)| id == key) {
            return true;
        }
        if recent.len() == 8 {
            recent.pop_front();
        }
        recent.push_back((key, now + Duration::from_secs(6)));
        false
    })
}

/// Show a non-activating notice on the foreground monitor. Call on the UI thread.
pub fn show(text: &str, error: bool) {
    if text.is_empty() || !*REGISTERED || (error && repeated_error(text)) {
        return;
    }
    unsafe {
        let monitor = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return;
        }
        let work = info.rcWork;
        let mut title = crate::wide(text);
        // Start hidden on the destination monitor so font metrics use its DPI.
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            CLASS,
            title.as_ptr(),
            WS_POPUP,
            work.left,
            work.top,
            1,
            1,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        if hwnd.is_null() {
            return;
        }
        let dpi = GetDpiForWindow(hwnd) as i32;
        let px = |v| (v * dpi + 48) / 96;
        let pad = px(16);
        let max_width = (work.right - work.left - 2 * pad).min(px(540));
        let max_height = (work.bottom - work.top - 2 * px(12)).min(px(96));
        if max_width <= 0 || max_height <= 0 {
            DestroyWindow(hwnd);
            return;
        }
        let dc = GetDC(hwnd);
        if dc.is_null() {
            DestroyWindow(hwnd);
            return;
        }
        // DefWindowProc keeps the full title for WM_GETTEXT. Bound only GDI layout.
        title.pop();
        if title.len() > 1024 {
            title.truncate(1023);
            if matches!(title.last().copied(), Some(0xd800..=0xdbff)) {
                title.pop();
            }
            title.push('…' as u16);
        }
        let font = CreateFontW(
            -px(16),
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
            w!("Microsoft YaHei UI"),
        );
        let old = SelectObject(dc, font);
        let mut body = RECT {
            left: pad,
            top: px(12),
            right: pad + max_width,
            bottom: px(12) + max_height,
        };
        DrawTextW(
            dc,
            title.as_ptr(),
            title.len() as i32,
            &mut body,
            TEXT_FLAGS | DT_CALCRECT,
        );
        SelectObject(dc, old);
        ReleaseDC(hwnd, dc);
        body.right = body.right.min(body.left + max_width);
        body.bottom = body.bottom.min(body.top + max_height);
        let width = body.right + pad;
        let height = body.bottom + body.top;
        let x = work.left + (work.right - work.left - width) / 2;
        let y = (work.bottom - height - px(64)).max(work.top);
        let hold = if error { 4000 } else { 2000 };
        let previous = ACTIVE.replace(Some(Notice {
            hwnd,
            font,
            text: title,
            body,
            accent: if error { 0x7777ff } else { 0xa4dc5e },
            expires: Instant::now() + Duration::from_millis((hold + FADE_MS) as u64),
        }));
        if let Some(old) = previous {
            DestroyWindow(old.hwnd);
        }
        if SetLayeredWindowAttributes(hwnd, 0, ALPHA, LWA_ALPHA) == 0
            || SetTimer(hwnd, 1, hold, None) == 0
            || SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            ) == 0
        {
            DestroyWindow(hwnd);
        }
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => return HTTRANSPARENT as isize,
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as isize,
        WM_ERASEBKGND => return 1,
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut area = RECT::default();
            GetClientRect(hwnd, &mut area);
            ACTIVE.with_borrow(|current| {
                if let Some(n) = current.as_ref().filter(|n| n.hwnd == hwnd) {
                    n.paint(dc, area);
                }
            });
            EndPaint(hwnd, &ps);
        }
        WM_TIMER if w == 1 => {
            let Some(until) = ACTIVE.with_borrow(|current| {
                current
                    .as_ref()
                    .filter(|n| n.hwnd == hwnd)
                    .map(|n| n.expires)
            }) else {
                return 0;
            };
            let left = until.saturating_duration_since(Instant::now()).as_millis() as u32;
            let alpha = (left.min(FADE_MS) * ALPHA as u32 / FADE_MS) as u8;
            if alpha == 0
                || SetLayeredWindowAttributes(hwnd, 0, alpha, LWA_ALPHA) == 0
                || SetTimer(hwnd, 1, 20, None) == 0
            {
                DestroyWindow(hwnd);
            }
        }
        WM_NCDESTROY => {
            KillTimer(hwnd, 1);
            ACTIVE.with_borrow_mut(|current| {
                current.take_if(|n| n.hwnd == hwnd);
            });
            return DefWindowProcW(hwnd, msg, w, l);
        }
        _ => return DefWindowProcW(hwnd, msg, w, l),
    }
    0
}
