//! TrackPopupMenuEx runs its own message loop. A scoped USER timer keeps
//! checking the real popup rectangle while the panel's normal tick is suspended.
use super::*;
use std::{
    cell::Cell,
    ptr::null_mut,
    time::{Duration, Instant},
};
use windows_sys::Win32::Graphics::Gdi::PtInRect;

const TIMER: usize = 0x584c;
pub(crate) const RESUME: u32 = WM_APP + 51;
const CROSSING: Duration = Duration::from_millis(100);

#[derive(Clone, Copy)]
struct Watch {
    owner: HWND,
    menu: HMENU,
    button: RECT,
    entered: bool,
    outside: Option<Instant>,
    dismissed_on_button: Option<bool>,
}

impl Watch {
    fn should_close(&mut self, inside: bool, over_button: bool, now: Instant) -> bool {
        if inside {
            self.entered = true;
            self.outside = None;
            return false;
        }
        if self.entered {
            return true;
        }
        if over_button {
            self.outside = None;
            return false;
        }
        // Allow the pointer to cross the gap between the button and the menu,
        // including a menu flipped above a toolbar near the screen edge.
        now.duration_since(*self.outside.get_or_insert(now)) >= CROSSING
    }
}

thread_local! {
    static ACTIVE:Cell<Option<Watch>>=const { Cell::new(None) };
}

unsafe extern "system" fn check(owner: HWND, _: u32, _: usize, _: u32) {
    let Some(mut state) = ACTIVE
        .get()
        .filter(|s| s.owner == owner && s.dismissed_on_button.is_none())
    else {
        return;
    };
    let mut cursor = POINT::default();
    let mut first = RECT::default();
    if GetCursorPos(&mut cursor) == 0 || GetMenuItemRect(null_mut(), state.menu, 0, &mut first) == 0
    {
        return;
    }
    // Include the non-item border and separators, not just enabled commands.
    let popup = WindowFromPoint(POINT {
        x: (first.left + first.right) / 2,
        y: (first.top + first.bottom) / 2,
    });
    let mut bounds = RECT::default();
    let inside = if !popup.is_null()
        && GetWindowThreadProcessId(popup, null_mut())
            == GetWindowThreadProcessId(owner, null_mut())
        && SendMessageW(popup, MN_GETHMENU, 0, 0) == state.menu as isize
        && GetWindowRect(popup, &mut bounds) != 0
    {
        PtInRect(&bounds, cursor) != 0
    } else {
        MenuItemFromPoint(null_mut(), state.menu, cursor) >= 0
    };
    let over_button = PtInRect(&state.button, cursor) != 0;
    if state.should_close(inside, over_button, Instant::now()) {
        // Record where the pointer actually left. Foreground handoff can
        // take long enough for it to be back on the trigger before we return.
        state.dismissed_on_button = Some(over_button);
        ACTIVE.set(Some(state));
        EndMenu();
    } else {
        ACTIVE.set(Some(state));
    }
}

pub(crate) unsafe fn track(
    owner: HWND,
    menu: HMENU,
    button: Option<RECT>,
    open: impl FnOnce() -> i32,
) -> i32 {
    let previous = GetForegroundWindow();
    SetForegroundWindow(owner);
    let Some(button) = button else { return open() };
    if SetTimer(owner, TIMER, 25, Some(check)) == 0 {
        return open();
    }
    ACTIVE.set(Some(Watch {
        owner,
        menu,
        button,
        entered: false,
        outside: None,
        dismissed_on_button: None,
    }));
    let chosen = open();
    KillTimer(owner, TIMER);
    if let Some(on_button) = ACTIVE
        .take()
        .and_then(|s| s.dismissed_on_button)
        .filter(|_| chosen <= 0)
    {
        if previous != owner
            && previous == GetWindow(owner, GW_OWNER)
            && GetForegroundWindow() == owner
        {
            SetForegroundWindow(previous);
        }
        if !on_button {
            PostMessageW(owner, RESUME, 0, 0);
        }
    }
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn leaving_a_hover_menu_closes_it_but_crossing_into_it_does_not() {
        let mut w = Watch {
            owner: null_mut(),
            menu: null_mut(),
            button: RECT::default(),
            entered: false,
            outside: None,
            dismissed_on_button: None,
        };
        let t = Instant::now();
        assert!(!w.should_close(false, true, t));
        assert!(!w.should_close(false, false, t));
        assert!(!w.should_close(true, false, t + CROSSING / 2));
        assert!(!w.should_close(true, false, t + CROSSING * 2));
        assert!(w.should_close(false, true, t + CROSSING * 3));
        assert!(w.should_close(false, false, t + CROSSING * 3));
    }
    #[test]
    fn leaving_the_trigger_without_entering_the_popup_also_dismisses_it() {
        let mut w = Watch {
            owner: null_mut(),
            menu: null_mut(),
            button: RECT::default(),
            entered: false,
            outside: None,
            dismissed_on_button: None,
        };
        let t = Instant::now();
        assert!(!w.should_close(false, false, t));
        assert!(!w.should_close(false, true, t + CROSSING / 2));
        assert!(!w.should_close(false, false, t + CROSSING));
        assert!(w.should_close(false, false, t + CROSSING * 2));
    }
}
