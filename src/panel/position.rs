use super::*;
use windows_sys::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};

struct Coordinates {
    frame: RECT,
    client: RECT,
    mouse: POINT,
}

impl Coordinates {
    fn read(target: HWND) -> Self {
        let mut frame = RECT::default();
        let mut client = RECT::default();
        let mut mouse = POINT::default();
        unsafe {
            GetCursorPos(&mut mouse);
            if !target.is_null() {
                GetWindowRect(target, &mut frame);
                GetClientRect(target, &mut client);
            }
        }
        Self {
            frame,
            client,
            mouse,
        }
    }

    fn evaluate(&self, expr: &str) -> Option<i32> {
        let mut rest = expr;
        let value = self.expression(&mut rest, 0, 0)?.round();
        (rest.trim().is_empty() && (i32::MIN as f64..=i32::MAX as f64).contains(&value))
            .then_some(value as i32)
    }

    // A small arithmetic grammar, not a script evaluator. Limit nesting for hand-edited INIs.
    fn expression(&self, rest: &mut &str, min: u8, depth: u8) -> Option<f64> {
        if depth > 32 {
            return None;
        }
        *rest = rest.trim_start();
        let mut a = match rest.as_bytes().first()? {
            b'(' => {
                *rest = &rest[1..];
                let n = self.expression(rest, 0, depth + 1)?;
                *rest = rest.trim_start().strip_prefix(')')?;
                n
            }
            sign @ (b'-' | b'+') => {
                let negative = *sign == b'-';
                *rest = &rest[1..];
                let n = self.expression(rest, 3, depth + 1)?;
                if negative {
                    -n
                } else {
                    n
                }
            }
            b'0'..=b'9' | b'.' => {
                let n = rest
                    .bytes()
                    .take_while(|c| c.is_ascii_digit() || *c == b'.')
                    .count();
                let number = rest[..n].parse().ok()?;
                *rest = &rest[n..];
                number
            }
            _ => {
                let (name, value) = [
                    ("父窗口X", self.frame.left),
                    ("父窗口Y", self.frame.top),
                    ("父窗口W", self.client.right),
                    ("父窗口H", self.client.bottom),
                    ("鼠标位置X", self.mouse.x),
                    ("鼠标位置Y", self.mouse.y),
                ]
                .into_iter()
                .find(|(name, _)| rest.starts_with(name))?;
                *rest = &rest[name.len()..];
                f64::from(value)
            }
        };
        loop {
            *rest = rest.trim_start();
            let Some(&op) = rest.as_bytes().first() else {
                break;
            };
            let precedence = match op {
                b'+' | b'-' => 1,
                b'*' | b'/' => 2,
                _ => break,
            };
            if precedence < min {
                break;
            }
            *rest = &rest[1..];
            let b = self.expression(rest, precedence + 1, depth + 1)?;
            a = match op {
                b'+' => a + b,
                b'-' => a - b,
                b'*' => a * b,
                _ if b != 0.0 => a / b,
                _ => return None,
            };
        }
        Some(a)
    }
}

pub fn coordinate(expr: &str, target: HWND) -> Option<i32> {
    Coordinates::read(target).evaluate(expr)
}

fn bounds(target: HWND) -> RECT {
    let mut r = RECT::default();
    unsafe {
        if DwmGetWindowAttribute(
            target,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&mut r as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        ) != 0
            || r.right <= r.left
        {
            GetWindowRect(target, &mut r);
        }
    }
    r
}

pub(super) fn work_area(monitor: HMONITOR) -> RECT {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        GetMonitorInfoW(monitor, &mut info);
    }
    info.rcWork
}

pub(super) struct Follow {
    target: HWND,
    thread: u32,
    dock: bool,
    offset: POINT,
    last: POINT,
    pub origin: POINT,
    pub width: i32,
    pub height: i32,
}

impl Follow {
    pub fn target(&self) -> HWND {
        self.target
    }
    pub fn new(target: HWND, cfg: &Config) -> Self {
        let c = Coordinates::read(target);
        let r = if target.is_null() {
            c.frame
        } else {
            bounds(target)
        };
        let x = cfg.get("窗口初始坐标x", "父窗口X + 父窗口W");
        let y = cfg.get("窗口初始坐标y", "父窗口Y + 20");
        let dock =
            !target.is_null() && x.split_whitespace().collect::<String>() == "父窗口X+父窗口W";
        let mut origin = POINT {
            x: if dock {
                r.left
            } else {
                c.evaluate(x).unwrap_or(r.left)
            },
            y: if dock && y.split_whitespace().collect::<String>() == "父窗口Y+20" {
                r.top + 20
            } else {
                c.evaluate(y).unwrap_or(r.top + 20)
            },
        };
        if target.is_null() || (!dock && origin.x == 0 && origin.y == 0) {
            origin = c.mouse;
        }
        // The provisional position determines the DPI assigned at CreateWindowEx.
        let monitor = unsafe {
            if dock {
                MonitorFromWindow(target, MONITOR_DEFAULTTONEAREST)
            } else {
                MonitorFromPoint(origin, MONITOR_DEFAULTTONEAREST)
            }
        };
        let work = work_area(monitor);
        origin.x = origin.x.clamp(work.left, (work.right - 1).max(work.left));
        origin.y = origin.y.clamp(work.top, (work.bottom - 1).max(work.top));
        Self {
            target,
            thread: if target.is_null() {
                0
            } else {
                unsafe { GetWindowThreadProcessId(target, null_mut()) }
            },
            dock,
            offset: POINT {
                x: if dock { 0 } else { origin.x - r.left },
                y: origin.y - r.top,
            },
            last: origin,
            origin,
            width: c
                .evaluate(cfg.get("窗口初始宽度", "300"))
                .unwrap_or(300)
                .clamp(220, 16384),
            height: c
                .evaluate(cfg.get("窗口初始高度", "360"))
                .unwrap_or(360)
                .clamp(160, 16384),
        }
    }

    pub fn place(&mut self, hwnd: HWND, width: i32, height: i32) {
        unsafe {
            let work = work_area(MonitorFromPoint(self.origin, MONITOR_DEFAULTTONEAREST));
            let width = width.min(work.right - work.left);
            let height = height.min(work.bottom - work.top);
            if self.target.is_null() {
                self.last.x = self.origin.x.min(work.right - width);
                self.last.y = self.origin.y.min(work.bottom - height);
            }
            SetWindowPos(
                hwnd,
                null_mut(),
                self.last.x,
                self.last.y,
                width,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
            self.sync(hwnd);
        }
    }

    pub fn sync(&mut self, hwnd: HWND) -> bool {
        let parent = self.target;
        unsafe {
            if parent.is_null() {
                if IsWindowVisible(hwnd) == 0 {
                    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                }
                return true;
            }
            if self.thread == 0
                || GetWindowThreadProcessId(parent, null_mut()) != self.thread
                || IsWindowVisible(parent) == 0
            {
                return false;
            }
            let mut cloaked = 0u32;
            DwmGetWindowAttribute(
                parent,
                DWMWA_CLOAKED as u32,
                (&mut cloaked as *mut u32).cast(),
                4,
            );
            if IsIconic(parent) != 0 || cloaked != 0 {
                if IsWindowVisible(hwnd) != 0 {
                    ShowWindow(hwnd, SW_HIDE);
                }
                return true;
            }
            let mut now = RECT::default();
            GetWindowRect(hwnd, &mut now);
            // Measure manual movement against the last requested position, not against
            // the parent's edge. Otherwise clamping on one monitor causes permanent drift.
            self.offset.x += now.left - self.last.x;
            self.offset.y += now.top - self.last.y;
            let r = bounds(parent);
            let w = now.right - now.left;
            let h = now.bottom - now.top;
            let mut pos = POINT {
                x: r.left + self.offset.x,
                y: r.top + self.offset.y,
            };
            let monitor = if self.dock {
                MonitorFromWindow(parent, MONITOR_DEFAULTTONEAREST)
            } else {
                MonitorFromPoint(pos, MONITOR_DEFAULTTONEAREST)
            };
            let area = work_area(monitor);
            let max_x = (area.right - w).max(area.left);
            let max_y = (area.bottom - h).max(area.top);
            if self.dock {
                let edge = if r.right > max_x && r.left - w >= area.left {
                    r.left - w
                } else {
                    r.right.min(max_x)
                };
                pos.x = edge + self.offset.x;
            }
            pos.x = pos.x.clamp(area.left, max_x);
            pos.y = pos.y.clamp(area.top, max_y);
            if pos.x != now.left || pos.y != now.top {
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    pos.x,
                    pos.y,
                    0,
                    0,
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOSIZE,
                );
                GetWindowRect(hwnd, &mut now);
            }
            self.last = POINT {
                x: now.left,
                y: now.top,
            };
            if IsWindowVisible(hwnd) == 0 {
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            let top = |w| GetWindowLongW(w, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0;
            let flags = SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
            let pinned = top(parent);
            if pinned != top(hwnd) {
                SetWindowPos(
                    hwnd,
                    if pinned { HWND_TOPMOST } else { HWND_NOTOPMOST },
                    0,
                    0,
                    0,
                    0,
                    flags,
                );
            }
            if GetForegroundWindow() != hwnd {
                let above = GetWindow(parent, GW_HWNDPREV);
                if above != hwnd {
                    let after = if above.is_null() || top(above) != pinned {
                        HWND_TOP
                    } else {
                        above
                    };
                    SetWindowPos(hwnd, after, 0, 0, 0, 0, flags);
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expression_handles_secondary_screen_and_invalid_input() {
        let c = Coordinates {
            frame: RECT {
                left: -1920,
                top: -400,
                ..Default::default()
            },
            client: RECT {
                right: 1200,
                bottom: 800,
                ..Default::default()
            },
            mouse: POINT { x: -100, y: 270 },
        };
        assert_eq!(c.evaluate("父窗口X + 父窗口W - 20 * 2"), Some(-760));
        assert_eq!(c.evaluate("(鼠标位置Y - 父窗口Y) / 2"), Some(335));
        assert_eq!(c.evaluate("父窗口X / (1-1)"), None);
        assert_eq!(c.evaluate("父窗口W + 12px"), None);
    }
}
