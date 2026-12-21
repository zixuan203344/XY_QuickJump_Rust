use super::*;
use windows_sys::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

// Out-of-context events run on the GUI thread. Route them directly instead
// of queuing another message behind the mouse events from a live drag.
thread_local! {
    static ROUTES: RefCell<Vec<(HWINEVENTHOOK, std::rc::Weak<Ui>)>> = const { RefCell::new(Vec::new()) };
}

pub(super) struct MovementHook([HWINEVENTHOOK; 2]);

impl MovementHook {
    pub(super) fn new(ui: &Rc<Ui>) -> Option<Self> {
        unsafe extern "system" fn location(
            hook: HWINEVENTHOOK,
            event: u32,
            hwnd: HWND,
            object: i32,
            child: i32,
            _: u32,
            _: u32,
        ) {
            if object != OBJID_WINDOW || child != 0 {
                return;
            }
            let ui = ROUTES.with_borrow(|routes| {
                routes
                    .iter()
                    .find(|(id, _)| *id == hook)
                    .and_then(|(_, ui)| ui.upgrade())
            });
            let Some(ui) = ui else { return };
            if hwnd != ui.target || ui.closed.get() {
                return;
            }
            ui.callback(|| {
                match event {
                    EVENT_SYSTEM_MOVESIZESTART => {
                        ui.target_drag.set(true);
                        // WinEvent callbacks alone need not release GetMessage.
                        PostMessageW(ui.hwnd, WM_NULL, 0, 0);
                    }
                    EVENT_SYSTEM_MOVESIZEEND => ui.finish_drag(),
                    _ => {}
                }
                ui.sync_position(true);
            });
        }
        let target = ui.target;
        if target.is_null() {
            return None;
        }
        unsafe {
            let thread = GetWindowThreadProcessId(target, null_mut());
            if thread == 0 {
                return None;
            }
            let subscribe = |first, last| {
                SetWinEventHook(
                    first,
                    last,
                    null_mut(),
                    Some(location),
                    0,
                    thread,
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                )
            };
            let hooks = [
                subscribe(EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE),
                subscribe(EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZEEND),
            ];
            // Either subscription can still work without the other.
            ROUTES.with_borrow_mut(|routes| {
                for hook in hooks {
                    if !hook.is_null() {
                        routes.push((hook, Rc::downgrade(ui)));
                    }
                }
            });
            Some(Self(hooks))
        }
    }
}

impl Drop for MovementHook {
    fn drop(&mut self) {
        ROUTES.with_borrow_mut(|routes| routes.retain(|(id, _)| !self.0.contains(id)));
        for hook in self.0 {
            if !hook.is_null() {
                unsafe {
                    UnhookWinEvent(hook);
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Placement {
    outer: RECT,
    frame: RECT,
    work: RECT,
    monitor: HMONITOR,
    dpi: u32,
    size: SIZE,
}

impl Placement {
    // GetWindowRect tracks the actual move. DWM may still describe the
    // previous composition frame, so translate our last settled measurement.
    fn translated(&self, outer: RECT) -> Option<RECT> {
        let dx = outer.left - self.outer.left;
        let dy = outer.top - self.outer.top;
        if dx != outer.right - self.outer.right || dy != outer.bottom - self.outer.bottom {
            return None;
        }
        Some(RECT {
            left: self.frame.left + dx,
            top: self.frame.top + dy,
            right: self.frame.right + dx,
            bottom: self.frame.bottom + dy,
        })
    }
}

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

// The numeric settings are shared by the side panel and the toolbar list.
// Side panels also accept legacy expressions evaluated against the picker.
fn read_size(cfg: &Config, parse: impl Fn(&str) -> Option<i32>) -> (i32, i32) {
    let width = parse(cfg.get("窗口初始宽度", "")).unwrap_or(300);
    let height = parse(cfg.get("窗口初始高度", "")).unwrap_or(360);
    (width.clamp(220, 16384), height.clamp(160, 16384))
}

pub(super) fn preferred_size(cfg: &Config) -> (i32, i32) {
    read_size(cfg, |value| value.parse().ok())
}

pub(super) fn toolbar_offset(cfg: &Config) -> POINT {
    POINT {
        x: cfg.num("工具栏水平偏移", 0).clamp(-16384, 16384),
        y: cfg.num("工具栏垂直偏移", 0).clamp(-16384, 16384),
    }
}

pub(super) fn bounds(target: HWND) -> RECT {
    let mut r = RECT::default();
    unsafe {
        if DwmGetWindowAttribute(
            target,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&mut r as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        ) != 0
            || r.right <= r.left
            || r.bottom <= r.top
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

// Scale lengths, never virtual-desktop coordinates. Keep the source measurement
// rather than rescaling an already rounded or work-area-limited window.
pub(super) fn scale(n: i32, from: u32, to: u32) -> i32 {
    let half = i64::from(from) / 2;
    let scaled = i64::from(n) * i64::from(to);
    ((scaled + if n < 0 { -half } else { half }) / i64::from(from)) as i32
}

pub(super) fn outer_size(client: SIZE, flags: u32, dpi: u32) -> SIZE {
    if flags & WS_THICKFRAME == 0 {
        return client;
    }
    let mut r = RECT {
        right: client.cx,
        bottom: client.cy,
        ..Default::default()
    };
    unsafe {
        AdjustWindowRectExForDpi(&mut r, flags, 0, WS_EX_TOOLWINDOW, dpi);
    }
    SIZE {
        cx: r.right - r.left,
        cy: r.bottom - r.top,
    }
}

pub(super) fn fit(work: RECT, at: POINT, size: SIZE) -> Option<RECT> {
    let w = size.cx.min(work.right - work.left);
    let h = size.cy.min(work.bottom - work.top);
    if w <= 0 || h <= 0 {
        return None;
    }
    let left = at.x.clamp(work.left, work.right - w);
    let top = at.y.clamp(work.top, work.bottom - h);
    Some(RECT {
        left,
        top,
        right: left + w,
        bottom: top + h,
    })
}

pub(super) fn toolbar_rect(
    work: RECT,
    frame: RECT,
    height: i32,
    dpi: u32,
    offset: POINT,
) -> Option<RECT> {
    let x = frame.left + scale(offset.x, 96, dpi);
    // Y is the signed distance from the visible edge, not a screen coordinate.
    let gap = scale(offset.y, 96, dpi);
    let lower = frame.bottom + gap;
    let upper = frame.top - gap;
    let below = work.bottom - lower;
    let above = upper - work.top;
    let y = if below < height && above > below {
        upper - height
    } else {
        lower
    };
    fit(
        work,
        POINT { x, y },
        SIZE {
            cx: frame.right - frame.left,
            cy: height,
        },
    )
}

pub(super) fn dropdown_rect(mut work: RECT, bar: RECT, left: i32, size: SIZE) -> Option<RECT> {
    // Restrict only the list to one side of the bar, even if that covers the dialog.
    let below = work.bottom - bar.bottom;
    let above = bar.top - work.top;
    let y = if below < size.cy && above > below {
        work.bottom = work.bottom.min(bar.top);
        work.bottom - size.cy
    } else {
        work.top = work.top.max(bar.bottom);
        work.top
    };
    fit(work, POINT { x: left, y }, size)
}

// Prefer the right edge. If neither side fits, overlap as little as possible.
fn dock_x(work: RECT, parent: RECT, width: i32) -> i32 {
    let right = work.right - parent.right;
    if right < width && parent.left - work.left > right {
        (parent.left - width).max(work.left)
    } else {
        parent.right.min(work.right - width)
    }
}

fn dpi_for_monitor(monitor: HMONITOR, hwnd: HWND) -> u32 {
    unsafe {
        let (mut x, mut y) = (0, 0);
        if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) == 0 {
            x
        } else {
            GetDpiForWindow(hwnd)
        }
    }
}

pub(super) struct Follow {
    target: HWND,
    thread: u32,
    dock: bool,
    parent_screen: bool,
    offset: POINT,
    toolbar_offset: POINT,
    last: RECT,
    placement: Option<Placement>,
    moved_since_tick: bool,
    pub origin: POINT,
    pub width: i32,
    pub height: i32,
    width_dpi: u32,
    height_dpi: u32,
}

impl Follow {
    pub fn new(target: HWND, cfg: &Config) -> Self {
        let c = Coordinates::read(target);
        let r = if target.is_null() {
            c.frame
        } else {
            bounds(target)
        };
        let x = cfg.get("窗口初始坐标x", "父窗口X + 父窗口W");
        let y = cfg.get("窗口初始坐标y", "父窗口Y + 20");
        let matches = |expr: &str, default: &str| {
            expr.chars()
                .filter(|ch| !ch.is_whitespace())
                .eq(default.chars())
        };
        let dock = !target.is_null() && matches(x, "父窗口X+父窗口W");
        let mut origin = POINT {
            x: if dock {
                r.left
            } else {
                c.evaluate(x).unwrap_or(r.left)
            },
            y: if dock && matches(y, "父窗口Y+20") {
                r.top + 20
            } else {
                c.evaluate(y).unwrap_or(r.top + 20)
            },
        };
        let mouse = target.is_null() || (!dock && origin.x == 0 && origin.y == 0);
        if mouse {
            origin = c.mouse;
        }
        let parent_screen = !mouse && (x.contains("父窗口") || y.contains("父窗口"));
        // Only the provisional creation point is clipped. Relative expressions
        // must recover their full offsets once the parent moves away from an edge.
        let offset = POINT {
            x: origin.x.saturating_sub(r.left),
            y: origin.y.saturating_sub(r.top),
        };
        let monitor = unsafe {
            if parent_screen {
                MonitorFromWindow(target, MONITOR_DEFAULTTONEAREST)
            } else {
                MonitorFromPoint(origin, MONITOR_DEFAULTTONEAREST)
            }
        };
        let work = work_area(monitor);
        if let Some(r) = fit(work, origin, SIZE { cx: 1, cy: 1 }) {
            origin = POINT {
                x: r.left,
                y: r.top,
            };
        }
        let (width, height) = read_size(cfg, |expr| c.evaluate(expr));
        Self {
            target,
            thread: if target.is_null() {
                0
            } else {
                unsafe { GetWindowThreadProcessId(target, null_mut()) }
            },
            dock,
            parent_screen,
            offset,
            toolbar_offset: toolbar_offset(cfg),
            last: RECT::default(),
            placement: None,
            moved_since_tick: false,
            origin,
            width,
            height,
            width_dpi: 96,
            height_dpi: 96,
        }
    }

    fn preferred(&self, dpi: u32) -> SIZE {
        SIZE {
            cx: scale(self.width, self.width_dpi, dpi),
            cy: scale(self.height, self.height_dpi, dpi),
        }
    }

    fn anchor(&self, x: i32, y: i32) -> POINT {
        POINT {
            x: x.saturating_add(self.offset.x),
            y: y.saturating_add(self.offset.y),
        }
    }

    fn layout(&mut self, work: RECT, frame: RECT, size: SIZE, drag: Option<RECT>) -> Option<RECT> {
        let edge = if self.dock {
            dock_x(work, frame, size.cx)
        } else {
            frame.left
        };
        if let Some(now) = drag {
            // Resizing the right edge can change the automatic dock point
            // even when the user kept the left edge stationary.
            if now.left != self.last.left || now.right != self.last.right {
                self.offset.x = now.left - edge;
            }
            if now.top != self.last.top {
                self.offset.y = now.top - frame.top;
            }
        }
        fit(work, self.anchor(edge, frame.top), size)
    }

    fn position(&mut self, ui: &Ui, outer: RECT) {
        let frame = if self.target.is_null() {
            outer
        } else {
            bounds(self.target)
        };
        let hwnd = ui.hwnd;
        let mut now = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut now) } == 0 {
            return;
        }
        // Only a native move/size operation changes the saved preferences.
        // Windows can itself reposition us on DPI, taskbar or display changes.
        let Ok(view) = ui.view.try_borrow() else {
            return;
        };
        let toolbar = view.is_toolbar();
        let manual = ui.manual_layout.replace(false) && !toolbar;
        if manual {
            let mut client = RECT::default();
            let dpi = unsafe { GetDpiForWindow(hwnd) };
            if unsafe { GetClientRect(hwnd, &mut client) } != 0 {
                if now.right - now.left != self.last.right - self.last.left {
                    self.width = client.right;
                    self.width_dpi = dpi;
                }
                if now.bottom - now.top != self.last.bottom - self.last.top {
                    self.height = client.bottom;
                    self.height_dpi = dpi;
                }
            }
        }
        let monitor = unsafe {
            if toolbar || self.parent_screen {
                MonitorFromWindow(self.target, MONITOR_DEFAULTTONEAREST)
            } else if self.target.is_null() && self.last.right > self.last.left {
                // After a drag the largest part, not necessarily the top-left
                // corner, is on the selected display. Keep it there next tick.
                MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)
            } else {
                let at = if manual {
                    POINT {
                        x: now.left,
                        y: now.top,
                    }
                } else {
                    self.anchor(frame.left, frame.top)
                };
                MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST)
            }
        };
        let work = work_area(monitor);
        let dpi = dpi_for_monitor(monitor, hwnd);
        let (w, h) = view.minimum();
        let height = scale(h, view.style.dpi, dpi);
        let size = if toolbar {
            SIZE {
                cx: frame.right - frame.left,
                cy: height,
            }
        } else {
            let mut client = self.preferred(dpi);
            client.cx = client.cx.max(scale(w, view.style.dpi, dpi));
            client.cy = client.cy.max(height);
            outer_size(client, view.style.flags(), dpi)
        };
        drop(view);
        let placement = Placement {
            outer,
            frame,
            work,
            monitor,
            dpi,
            size,
        };
        let Some(r) = self.place(placement, toolbar, manual.then_some(now)) else {
            return;
        };
        Self::move_to(ui, now, r, false);
    }

    fn place(&mut self, p: Placement, toolbar: bool, drag: Option<RECT>) -> Option<RECT> {
        let r = if toolbar {
            toolbar_rect(p.work, p.frame, p.size.cy, p.dpi, self.toolbar_offset)?
        } else {
            self.layout(p.work, p.frame, p.size, drag)?
        };
        self.last = r;
        self.placement = Some(p);
        Some(r)
    }

    fn move_to(ui: &Ui, now: RECT, r: RECT, translate: bool) {
        let same_size =
            now.right - now.left == r.right - r.left && now.bottom - now.top == r.bottom - r.top;
        if !same_size || now.left != r.left || now.top != r.top {
            let mut flags = SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOACTIVATE | SWP_NOSENDCHANGING;
            if same_size {
                flags |= SWP_NOSIZE;
                // The classic frame and edit can synchronously repaint on
                // every move. Reuse the composited surface until drag end.
                if translate
                    && ui.target_drag.get()
                    && ui.view.try_borrow().is_ok_and(|v| !v.style.custom_frame())
                {
                    flags |= SWP_NOREDRAW | SWP_DEFERERASE;
                    ui.deferred_paint.set(true);
                }
            }
            unsafe {
                // The old monitor's WM_GETMINMAXINFO can be larger than the new
                // work area. This rectangle already includes the destination limits.
                SetWindowPos(
                    ui.hwnd,
                    null_mut(),
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    flags,
                );
            }
        }
    }

    fn translate(&mut self, ui: &Ui, outer: RECT) -> bool {
        let Some(p) = self.placement else {
            return false;
        };
        let Some(frame) = p.translated(outer) else {
            return false;
        };
        if frame.left == p.frame.left && frame.top == p.frame.top {
            return true;
        }
        let inside = outer.left >= p.work.left
            && outer.top >= p.work.top
            && outer.right <= p.work.right
            && outer.bottom <= p.work.bottom;
        let toolbar = match ui.view.try_borrow() {
            Ok(view) => view.is_toolbar(),
            Err(_) => return false,
        };
        if (!toolbar && !self.parent_screen)
            || (!inside
                && unsafe { MonitorFromRect(&outer, MONITOR_DEFAULTTONEAREST) } != p.monitor)
        {
            return false;
        }
        let now = self.last;
        let Some(r) = self.place(Placement { outer, frame, ..p }, toolbar, None) else {
            return false;
        };
        self.moved_since_tick = true;
        Self::move_to(ui, now, r, true);
        true
    }

    pub(super) fn sync(&mut self, ui: &Ui, event: bool) -> bool {
        let hwnd = ui.hwnd;
        let parent = self.target;
        unsafe {
            if parent.is_null() {
                self.position(ui, RECT::default());
                if IsWindowVisible(hwnd) == 0 {
                    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                }
                return true;
            }
            let mut outer = RECT::default();
            if GetWindowRect(parent, &mut outer) == 0 {
                return false;
            }
            // Samples and location callbacks often refer to the same frame.
            // No extra window queries are needed until the rectangle changes.
            if event
                && ui.target_drag.get()
                && self.placement.is_some_and(|p| {
                    (outer.left, outer.top, outer.right, outer.bottom)
                        == (p.outer.left, p.outer.top, p.outer.right, p.outer.bottom)
                })
            {
                return true;
            }
            if self.thread == 0
                || GetWindowThreadProcessId(parent, null_mut()) != self.thread
                || IsWindowVisible(parent) == 0
            {
                return false;
            }
            if IsIconic(parent) != 0 {
                ui.finish_drag();
                if IsWindowVisible(hwnd) != 0 {
                    ShowWindow(hwnd, SW_HIDE);
                }
                return true;
            }
            let visible = IsWindowVisible(hwnd) != 0;
            let manual = ui.manual_layout.get();
            if event && (!visible || manual) {
                return true;
            }
            // A tick can arrive just ahead of the location event. It must
            // use the same geometry, not move us back to an older DWM frame.
            let moving = event
                || std::mem::take(&mut self.moved_since_tick)
                || ui.target_drag.get()
                || self
                    .placement
                    .is_some_and(|p| p.outer.left != outer.left || p.outer.top != outer.top);
            let translated = visible && !manual && moving && self.translate(ui, outer);
            if event {
                if !translated {
                    self.position(ui, outer);
                }
                return true;
            }
            if translated && !ui.global {
                return true;
            }
            let mut cloaked = 0u32;
            DwmGetWindowAttribute(
                parent,
                DWMWA_CLOAKED as u32,
                (&mut cloaked as *mut u32).cast(),
                4,
            );
            if cloaked != 0 {
                if IsWindowVisible(hwnd) != 0 {
                    ShowWindow(hwnd, SW_HIDE);
                }
                return true;
            }
            if !translated {
                self.position(ui, outer);
            }
            if !visible {
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            // Only the global panel follows an unrelated application's Z order.
            // Restacking owned popups here could put them above a modal prompt.
            if !ui.global {
                return true;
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

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn drag_keeps_frame_insets_across_negative_coordinates_and_remeasures_resize() {
        let placement = Placement {
            outer: rect(100, 200, 910, 820),
            frame: rect(107, 200, 903, 813),
            work: rect(-1920, -1080, 0, 0),
            monitor: null_mut(),
            dpi: 96,
            size: SIZE { cx: 300, cy: 360 },
        };
        let frame = placement.translated(rect(-1300, -900, -490, -280)).unwrap();
        assert_eq!(
            (frame.left, frame.top, frame.right, frame.bottom),
            (-1293, -900, -497, -287)
        );
        assert!(placement.translated(rect(100, 200, 911, 820)).is_none());
        assert!(placement.translated(rect(100, 200, 910, 821)).is_none());
    }

    #[test]
    fn toolbar_fits_secondary_work_area_and_flips_only_when_needed() {
        let work = rect(-1600, -960, 0, -40);
        let place = |frame| {
            let r = toolbar_rect(work, frame, 48, 144, POINT::default()).unwrap();
            (r.left, r.top, r.right, r.bottom)
        };
        assert_eq!(place(rect(-900, -700, -50, -88)), (-900, -88, -50, -40));
        assert_eq!(place(rect(-900, -700, -50, -87)), (-900, -748, -50, -700));
        assert_eq!(place(rect(-800, -950, 100, -60)), (-900, -88, 0, -40));
        assert_eq!(place(rect(-1700, -940, 100, -50)), (-1600, -960, 0, -912));
    }

    #[test]
    fn toolbar_offsets_scale_symmetrically_and_change_the_flip_boundary() {
        let work = rect(-1600, -960, 0, -40);
        let offset = POINT { x: -11, y: 5 };
        let place = |bottom| {
            let frame = rect(-900, -700, -50, bottom);
            let r = toolbar_rect(work, frame, 48, 144, offset).unwrap();
            (r.left, r.top, r.right, r.bottom)
        };
        assert_eq!(place(-96), (-917, -88, -67, -40));
        assert_eq!(place(-95), (-917, -756, -67, -708));
        let frame = rect(-900, -700, -50, -80);
        let r = toolbar_rect(work, frame, 48, 144, POINT { x: 80, y: -5 }).unwrap();
        assert_eq!((r.left, r.top, r.right, r.bottom), (-850, -88, 0, -40));
    }

    #[test]
    fn toolbar_gap_is_measured_outward_from_either_visible_edge() {
        let work = rect(0, 0, 1200, 1000);
        let high = rect(100, 80, 900, 500);
        let low = rect(100, 480, 900, 990);
        for (dpi, pixels) in [(96, 6), (120, 8), (144, 9), (192, 12)] {
            for (y, gap) in [(0, 0), (6, pixels), (-6, -pixels)] {
                let offset = POINT { x: 0, y };
                let below = toolbar_rect(work, high, 60, dpi, offset).unwrap();
                let above = toolbar_rect(work, low, 60, dpi, offset).unwrap();
                assert_eq!(below.top - high.bottom, gap);
                assert_eq!(low.top - above.bottom, gap);
            }
        }
    }

    #[test]
    fn toolbar_offsets_stay_in_dips_across_cached_moves_and_monitor_changes() {
        let cfg = Config::from_text("[基础配置]\n工具栏水平偏移=12\n工具栏垂直偏移=-3");
        let mut follow = Follow::new(null_mut(), &cfg);
        let mut p = Placement {
            outer: rect(-401, -600, -1, -300),
            frame: rect(-401, -600, -1, -300),
            work: rect(-1200, -900, 0, 0),
            monitor: null_mut(),
            dpi: 96,
            size: SIZE { cx: 400, cy: 48 },
        };
        let r = follow.place(p, true, None).unwrap();
        assert_eq!((r.left, r.top, r.right), (-400, -303, 0));
        let outer = rect(-801, -700, -401, -400);
        p.frame = p.translated(outer).unwrap();
        p.outer = outer;
        let r = follow.place(p, true, None).unwrap();
        assert_eq!((r.left, r.top, r.right), (-789, -403, -389));
        p.dpi = 192;
        let r = follow.place(p, true, None).unwrap();
        assert_eq!((r.left, r.top, r.right), (-777, -406, -377));
    }

    #[test]
    fn dropdown_can_open_over_dialog_in_either_direction() {
        let work = rect(1920, 40, 3200, 1040);
        let size = SIZE { cx: 300, cy: 360 };
        let below =
            toolbar_rect(work, rect(2000, 100, 3100, 800), 40, 96, POINT::default()).unwrap();
        let up = dropdown_rect(work, below, 3090, size).unwrap();
        assert_eq!(
            (up.left, up.top, up.right, up.bottom),
            (2900, 440, 3200, 800)
        );

        let above =
            toolbar_rect(work, rect(2000, 640, 3100, 1020), 40, 96, POINT::default()).unwrap();
        let down = dropdown_rect(work, above, 2010, size).unwrap();
        assert_eq!((down.left, down.top, down.bottom), (2010, 640, 1000));
    }

    #[test]
    fn oversized_dropdown_uses_larger_side_without_covering_toolbar() {
        let work = rect(-500, -600, 0, -40);
        let size = SIZE { cx: 600, cy: 400 };
        let down = dropdown_rect(work, rect(-400, -400, -20, -360), -450, size).unwrap();
        assert_eq!(
            (down.left, down.top, down.right, down.bottom),
            (-500, -360, 0, -40)
        );
        let up = dropdown_rect(work, rect(-400, -280, -20, -240), -450, size).unwrap();
        assert_eq!((up.top, up.bottom), (-600, -280));
        assert!(dropdown_rect(work, work, -450, size).is_none());
        // During a display change the toolbar may not yet have caught up.
        let tall = SIZE {
            cx: 16384,
            cy: 16384,
        };
        for bar in [rect(-450, -700, -10, -660), rect(-450, 0, -10, 40)] {
            let r = dropdown_rect(work, bar, -8000, tall).unwrap();
            assert_eq!((r.left, r.top, r.right, r.bottom), (-500, -600, 0, -40));
        }
    }

    #[test]
    fn docking_prefers_right_then_left_then_smallest_overlap() {
        let work = rect(-1880, -900, 0, 120);
        let frame = |x, right| rect(x, -300, right, 100);
        assert_eq!(dock_x(work, frame(-1300, -300), 300), -300);
        assert_eq!(dock_x(work, frame(-1580, -299), 300), -1880);
        assert_eq!(dock_x(work, frame(-1700, -100), 300), -1880);
        assert_eq!(dock_x(work, frame(-1870, -100), 300), -300);
        assert_eq!(dock_x(work, work, 300), -300);
    }

    #[test]
    fn moving_between_stacked_monitors_preserves_unclipped_size_and_offset() {
        let large = rect(-100, 40, 1820, 1080);
        let small = rect(-460, -650, 0, -48);
        let mut panel = Follow {
            target: null_mut(),
            thread: 0,
            dock: true,
            parent_screen: true,
            offset: POINT { x: 0, y: 20 },
            toolbar_offset: POINT::default(),
            last: RECT::default(),
            placement: None,
            moved_since_tick: false,
            origin: POINT::default(),
            width: 301,
            height: 361,
            width_dpi: 96,
            height_dpi: 96,
        };
        let place = |panel: &mut Follow, work, frame, dpi, drag| {
            let placement = Placement {
                outer: frame,
                frame,
                work,
                monitor: null_mut(),
                dpi,
                size: panel.preferred(dpi),
            };
            let r = panel.place(placement, false, drag).unwrap();
            (r.left, r.top, r.right, r.bottom)
        };
        let frame = rect(100, 100, 900, 600);
        let upper = rect(-450, -200, -20, 300);
        assert_eq!(
            place(&mut panel, large, frame, 120, None),
            (900, 120, 1276, 571)
        );
        assert_eq!(
            place(&mut panel, small, upper, 192, None),
            (-460, -650, 0, -48)
        );
        assert_eq!(
            place(&mut panel, large, frame, 120, None),
            (900, 120, 1276, 571)
        );
        // A manual drag survives a round trip through a screen too small for any offset.
        let drag = rect(942, 108, 1318, 559);
        assert_eq!(
            place(&mut panel, large, frame, 120, Some(drag)),
            (942, 108, 1318, 559)
        );
        assert_eq!(
            place(&mut panel, small, upper, 192, None),
            (-460, -650, 0, -48)
        );
        assert_eq!(
            place(&mut panel, large, frame, 120, None),
            (942, 108, 1318, 559)
        );
        // A manual resize is measured in physical pixels at that monitor's DPI.
        panel.width = 457;
        panel.width_dpi = 144;
        assert_eq!(
            place(&mut panel, large, frame, 96, None),
            (942, 108, 1247, 469)
        );
        assert_eq!(
            place(&mut panel, large, frame, 144, None),
            (942, 108, 1399, 650)
        );
    }

    #[test]
    fn resizing_right_edge_of_left_docked_panel_preserves_its_left_edge() {
        let cfg = Config::from_text("[基础配置]");
        let mut panel = Follow::new(null_mut(), &cfg);
        panel.dock = true;
        panel.offset = POINT { x: 0, y: 20 };
        let work = rect(-1400, 0, 0, 1000);
        let frame = rect(-1000, 100, -100, 650);
        panel.last = rect(-1300, 120, -1000, 480);
        let resized = rect(-1300, 120, -1050, 480);
        let size = SIZE { cx: 250, cy: 360 };
        let r = panel.layout(work, frame, size, Some(resized)).unwrap();
        assert_eq!((r.left, r.right), (-1300, -1050));
        let r = panel
            .layout(work, rect(-900, 100, -50, 650), size, None)
            .unwrap();
        assert_eq!((r.left, r.right), (-1200, -950));
    }

    #[test]
    fn fit_clamps_both_axes_without_requiring_a_primary_monitor_origin() {
        let work = rect(1960, -810, 2840, -10);
        let size = SIZE { cx: 250, cy: 330 };
        let a = fit(
            work,
            POINT {
                x: i32::MIN,
                y: -900,
            },
            size,
        )
        .unwrap();
        assert_eq!((a.left, a.top), (1960, -810));
        let b = fit(work, POINT { x: i32::MAX, y: 50 }, size).unwrap();
        assert_eq!((b.right, b.bottom), (2840, -10));
        assert!(fit(RECT::default(), POINT::default(), size).is_none());
    }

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
