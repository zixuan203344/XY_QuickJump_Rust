use std::ptr::null;
use windows_sys::Win32::{
    Foundation::HWND,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
        WindowsAndMessaging::*,
    },
};

// LoadImage without LR_SHARED selects the requested frame even if another size
// of the same resource has already been loaded. The caller owns that HICON.
pub struct Icon(pub HICON);

impl Icon {
    pub fn load(size: i32) -> Self {
        unsafe {
            Self(LoadImageW(
                GetModuleHandleW(null()),
                1 as _,
                IMAGE_ICON,
                size,
                size,
                LR_DEFAULTCOLOR,
            ))
        }
    }
}

impl Drop for Icon {
    fn drop(&mut self) {
        unsafe {
            DestroyIcon(self.0);
        }
    }
}

// WM_SETICON borrows both handles until the window is destroyed.
pub struct WindowIcons {
    pub small: Icon,
    _large: Icon,
}

impl WindowIcons {
    pub fn attach(hwnd: HWND) -> Self {
        unsafe {
            let dpi = GetDpiForWindow(hwnd);
            let small = Icon::load(GetSystemMetricsForDpi(SM_CXSMICON, dpi));
            let large = Icon::load(GetSystemMetricsForDpi(SM_CXICON, dpi));
            SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, small.0 as isize);
            SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, large.0 as isize);
            Self {
                small,
                _large: large,
            }
        }
    }
}
