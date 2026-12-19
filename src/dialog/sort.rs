use super::{class_name, post_key, send, Controls, Target};
use std::{ptr::null_mut, thread::sleep, time::Duration};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::{
        Input::KeyboardAndMouse::{VK_RETURN, VK_RIGHT},
        WindowsAndMessaging::*,
    },
};

const FCIDM_SHVIEW_DESELECTALL: usize = 0x7023;
const MN_SELECTITEM: u32 = 0x1e5;
const MN_CANCELMENUS: u32 = 0x1e6;

// Sort command IDs vary with the folder template. Resolve the current view's
// context menu rather than guessing an ID or finding a desktop-wide popup.
struct Popup {
    target: Target,
    hwnd: HWND,
    menu: HMENU,
}

impl Popup {
    fn wait(target: Target, expected: HMENU) -> Option<Self> {
        unsafe extern "system" fn find(hwnd: HWND, data: isize) -> i32 {
            let popup = &mut *(data as *mut Popup);
            if IsWindowVisible(hwnd) == 0 || class_name(hwnd, &mut [0; 128]) != "#32768" {
                return 1;
            }
            let Some(value) = send(hwnd, MN_GETHMENU, 0, 0) else {
                return 1;
            };
            if value == 0 || (!popup.menu.is_null() && value != popup.menu as usize) {
                return 1;
            }
            popup.hwnd = hwnd;
            popup.menu = value as HMENU;
            0
        }
        let mut popup = Self {
            target,
            hwnd: null_mut(),
            menu: expected,
        };
        for _ in 0..50 {
            let gui = target.gui()?;
            if gui.flags & GUI_INMENUMODE != 0 && target.owns(gui.hwndMenuOwner) {
                unsafe { EnumThreadWindows(target.tid, Some(find), &mut popup as *mut _ as isize) };
                if !popup.hwnd.is_null() {
                    return Some(popup);
                }
            }
            if !target.active() {
                break;
            }
            sleep(Duration::from_millis(10));
        }
        None
    }

    fn open(&self) -> bool {
        !self.hwnd.is_null()
            && self
                .target
                .gui()
                .is_some_and(|g| self.target.owns(g.hwndMenuOwner))
            && unsafe { GetWindowThreadProcessId(self.hwnd, null_mut()) } == self.target.tid
            && send(self.hwnd, MN_GETHMENU, 0, 0) == Some(self.menu as usize)
    }

    fn hide(&self) {
        if self.open() {
            unsafe {
                let style = GetWindowLongW(self.hwnd, GWL_EXSTYLE);
                SetWindowLongW(self.hwnd, GWL_EXSTYLE, style | WS_EX_LAYERED as i32);
                SetLayeredWindowAttributes(self.hwnd, 0, 0, LWA_ALPHA);
            }
        }
    }

    fn choose(&self, index: usize, key: u16) -> Option<()> {
        if !self.target.active() || !self.open() {
            return None;
        }
        send(self.hwnd, MN_SELECTITEM, index, 0)?;
        if !self.open() {
            return None;
        }
        post_key(self.hwnd, key).ok()
    }
}

impl Drop for Popup {
    fn drop(&mut self) {
        if self.open() {
            unsafe { PostMessageW(self.hwnd, MN_CANCELMENUS, 0, 0) };
        }
    }
}

fn position(menu: HMENU, names: &[&str]) -> Option<usize> {
    let mut buf = [0u16; 256];
    unsafe {
        for i in 0..GetMenuItemCount(menu) {
            let n = GetMenuStringW(
                menu,
                i as u32,
                buf.as_mut_ptr(),
                buf.len() as i32,
                MF_BYPOSITION,
            );
            if n == 0 {
                continue;
            }
            let text = String::from_utf16_lossy(&buf[..n as usize]).replace('&', "");
            let label = text.split(['(', '（', '\t']).next()?.trim();
            if names.iter().any(|name| name.eq_ignore_ascii_case(label)) {
                return Some(i as usize);
            }
        }
    }
    None
}

fn checked(menu: HMENU, index: usize) -> Option<bool> {
    let state = unsafe { GetMenuState(menu, index as u32, MF_BYPOSITION) };
    (state != u32::MAX && state & (MF_GRAYED | MF_DISABLED) == 0).then_some(state & MF_CHECKED != 0)
}

// Returns true only when changing the column; its default direction cannot be
// known until the shell has applied the change and rebuilt the menu.
fn apply(target: Target, shell: HWND, ascending: bool) -> Option<bool> {
    if !target.active() || !target.owns(shell) || target.gui()?.flags & GUI_INMENUMODE != 0 {
        return None;
    }
    send(shell, WM_COMMAND, FCIDM_SHVIEW_DESELECTALL, 0)?;
    if !target.active()
        || !target.owns(shell)
        || unsafe { PostMessageW(shell, WM_CONTEXTMENU, shell as usize, -1) } == 0
    {
        return None;
    }
    let root = Popup::wait(target, null_mut())?;
    let sort = position(root.menu, &["排序方式", "排序依据", "Sort by"])?;
    root.hide();
    let menu = unsafe { GetSubMenu(root.menu, sort as i32) };
    if menu.is_null() {
        return None;
    }
    let date = position(menu, &["修改日期", "修改时间", "Date modified"])?;
    let change_column = !checked(menu, date)?;
    let command = if change_column {
        date
    } else {
        let labels = if ascending {
            ["递增", "升序", "Ascending"]
        } else {
            ["递减", "降序", "Descending"]
        };
        let direction = position(menu, &labels)?;
        if checked(menu, direction)? {
            return Some(false);
        }
        direction
    };
    root.choose(sort, VK_RIGHT)?;
    let submenu = Popup::wait(target, menu)?;
    submenu.hide();
    submenu.choose(command, VK_RETURN)?;
    sleep(Duration::from_millis(120));
    Some(change_column)
}

pub(super) fn by_modified(target: Target, ascending: bool) {
    sleep(Duration::from_millis(250));
    // A successful navigation may replace SHELLDLL_DefView entirely.
    let shell = Controls::inspect(target).shell;
    if !shell.is_null() && apply(target, shell, ascending) == Some(true) {
        let _ = apply(target, shell, ascending);
    }
}
