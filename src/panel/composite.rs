//! A window region is binary: it cannot represent the partly covered pixels
//! along a curve. Present the existing back buffer with premultiplied alpha.
use super::*;

pub(super) const CARET_TIMER: usize = BORDER_TIMER + 1;

impl Ui {
    pub(super) unsafe fn configure_layer(&self, per_pixel: bool, alpha: u8) {
        let hwnd = self.hwnd;
        let mut ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let was_pixel = self.per_pixel.replace(per_pixel);
        // After SetLayeredWindowAttributes, USER32 rejects UpdateLayeredWindow
        // until WS_EX_LAYERED is cleared. Reset it only on a change of backend.
        if ex & WS_EX_LAYERED != 0 && was_pixel != per_pixel {
            ex &= !WS_EX_LAYERED;
            SetWindowLongW(hwnd, GWL_EXSTYLE, ex as i32);
        }
        let layered = per_pixel || alpha < 255 || self.preview.is_some();
        if layered != (ex & WS_EX_LAYERED != 0) {
            SetWindowLongW(hwnd, GWL_EXSTYLE, (ex ^ WS_EX_LAYERED) as i32);
        }
        if layered && !per_pixel {
            SetLayeredWindowAttributes(hwnd, 0, alpha, LWA_ALPHA);
        }
        if per_pixel != was_pixel {
            if per_pixel {
                SetWindowSubclass(self.edit, Some(edit_input), 2, 0);
            } else {
                RemoveWindowSubclass(self.edit, Some(edit_input), 2);
            }
            self.sync_caret();
        }
    }

    pub(super) unsafe fn sync_caret(&self) {
        KillTimer(self.hwnd, CARET_TIMER);
        let focused =
            self.per_pixel.get() && GetFocus() == self.edit && IsWindowVisible(self.hwnd) != 0;
        self.caret.set(focused);
        if focused {
            let period = GetCaretBlinkTime();
            if period != 0 && period != u32::MAX {
                SetTimer(self.hwnd, CARET_TIMER, period, None);
            }
        }
    }

    pub(super) unsafe fn present(&self, hwnd: HWND, target: HDC, fresh: bool, at: *const POINT) {
        // No RefCell borrow across UpdateLayeredWindow: it can send position
        // notifications synchronously, including during an interactive resize.
        let surface = self.surface(hwnd);
        let frame = surface
            .try_borrow_mut()
            .ok()
            .and_then(|mut v| v.compose(fresh));
        let Some((src, size, alpha)) = frame else {
            return;
        };
        if let Some(alpha) = alpha {
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: alpha,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            if UpdateLayeredWindow(
                hwnd,
                null_mut(),
                at,
                &size,
                src,
                &POINT::default(),
                0,
                &blend,
                ULW_ALPHA,
            ) == 0
            {
                self.failure.set(Some(format!(
                    "更新跳转窗口画面失败：{}",
                    io::Error::last_os_error()
                )));
                self.closed.set(true);
            }
        } else {
            BitBlt(target, 0, 0, size.cx, size.cy, src, 0, 0, SRCCOPY);
        }
    }
}

// The native EDIT still owns text, IME, scrolling, selection and accessibility.
// A layered surface needs a new snapshot even if only the selection changed.
unsafe extern "system" fn edit_input(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    if msg == WM_NCDESTROY {
        RemoveWindowSubclass(hwnd, Some(edit_input), id);
    }
    let result = DefSubclassProc(hwnd, msg, w, l);
    if matches!(
        msg,
        WM_KEYDOWN
            | WM_CHAR
            | WM_LBUTTONDOWN
            | WM_LBUTTONDBLCLK
            | WM_LBUTTONUP
            | EM_SETSEL
            | WM_IME_COMPOSITION
            | WM_IME_ENDCOMPOSITION
            | WM_HSCROLL
    ) || (msg == WM_MOUSEMOVE && w & 1 != 0)
    {
        let owner = GetParent(hwnd);
        if !owner.is_null() {
            InvalidateRect(owner, null(), 0);
        }
    }
    result
}
