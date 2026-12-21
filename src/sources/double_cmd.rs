use super::{focus, path_line, wait_for_export, Export, Window};
use crate::config::{hotkey, identity, Config};
use quick_xml::escape::unescape;
use std::{env, fs, io::ErrorKind, path::PathBuf, ptr::null_mut, time::Duration};
use windows_sys::Win32::{
    Foundation::HWND,
    System::Threading::{AttachThreadInput, GetCurrentThreadId},
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

// 只投递到 DC 的输入队列，不激活窗口，也不向前台对话框注入按键。
fn trigger(hwnd: HWND, mods: u32, vk: u32) -> bool {
    let target = focus(hwnd);
    unsafe {
        let thread = GetWindowThreadProcessId(target, null_mut());
        let caller = GetCurrentThreadId();
        let mut saved = [0u8; 256];
        if thread == 0
            || GetKeyboardState(saved.as_mut_ptr()) == 0
            || AttachThreadInput(caller, thread, 1) == 0
        {
            return false;
        }
        // LCL 在处理 WM_KEYDOWN 时通过 GetKeyState 读取修饰键。单发虚拟键消息不会改变键盘状态。
        let mut state = saved;
        for (flag, generic, left, right) in [
            (MOD_CONTROL, VK_CONTROL, VK_LCONTROL, VK_RCONTROL),
            (MOD_SHIFT, VK_SHIFT, VK_LSHIFT, VK_RSHIFT),
            (MOD_ALT, VK_MENU, VK_LMENU, VK_RMENU),
            (MOD_WIN, VK_LWIN, VK_LWIN, VK_RWIN),
        ] {
            let value = if mods & flag != 0 { 0x80 } else { 0 };
            state[generic as usize] = value;
            state[left as usize] = value;
            state[right as usize] = 0;
        }
        let (down, up, context) = if mods & MOD_ALT != 0 {
            (WM_SYSKEYDOWN, WM_SYSKEYUP, 1 << 29)
        } else {
            (WM_KEYDOWN, WM_KEYUP, 0)
        };
        let bits = 1 | context | (MapVirtualKeyW(vk, MAPVK_VK_TO_VSC) << 16);
        let sent = SetKeyboardState(state.as_ptr()) != 0
            && PostMessageW(target, down, vk as usize, bits as isize) != 0;
        if sent {
            PostMessageW(target, up, vk as usize, (bits | 0xc0000000) as isize);
            std::thread::sleep(Duration::from_millis(15));
        }
        AttachThreadInput(caller, thread, 0);
        SetKeyboardState(saved.as_ptr());
        sent
    }
}

fn export(win: &Window, cfg: &Config) -> Option<String> {
    let (mods, vk) = hotkey(cfg.value("给dc发送热键").unwrap_or("^+{F12}"))?;
    let file = PathBuf::from(env::var_os("TEMP")?).join("dc_tabs_output.txt");
    if let Err(err) = fs::remove_file(&file) {
        if err.kind() != ErrorKind::NotFound {
            return None;
        }
    }
    let output = Export(file);
    if !trigger(win.hwnd, mods, vk) {
        return None;
    }
    wait_for_export(&output.0, Duration::from_millis(500))
}

fn title_path(title: &str) -> Option<&str> {
    for (start, _) in title.match_indices('(') {
        let rest = &title[start + 1..];
        if path_line(rest).is_none() {
            continue;
        }
        let mut nested = 0;
        for (end, ch) in rest.char_indices() {
            match ch {
                '(' => nested += 1,
                ')' if nested == 0 => return path_line(&rest[..end]),
                ')' => nested -= 1,
                _ => (),
            }
        }
        // 文件夹名里也允许单独出现左括号。
        return path_line(rest.rsplit_once(')')?.0);
    }
    None
}

fn collect(title: &str, output: &str) -> Vec<String> {
    // get_tabs.lua 从 cm_SaveTabs 的 XML 中直接截取 Path，未解码实体。
    let mut paths: Vec<_> = output
        .trim_start_matches('\u{feff}')
        .lines()
        .filter_map(|line| unescape(line).ok())
        .filter_map(|line| path_line(&line).map(str::to_owned))
        .collect();
    if let Some(active) = title_path(title) {
        let key = identity(active);
        if let Some(index) = paths.iter().position(|p| identity(p) == key) {
            paths[..=index].rotate_right(1);
        } else {
            paths.insert(0, active.to_owned());
        }
    }
    paths
}

pub(super) fn tabs(win: &Window, cfg: &Config) -> Vec<String> {
    let len = unsafe { GetWindowTextLengthW(win.hwnd) };
    let mut title = vec![0u16; len as usize + 1];
    let n = unsafe { GetWindowTextW(win.hwnd, title.as_mut_ptr(), len + 1) };
    collect(
        &String::from_utf16_lossy(&title[..n as usize]),
        export(win, cfg).as_deref().unwrap_or_default(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_handles_parentheses_and_later_version_label() {
        let title = r"Double Commander (C:\软件 (x64)\子目录) - (64 bit)";
        assert_eq!(collect(title, ""), [r"C:\软件 (x64)\子目录"]);
        assert_eq!(
            title_path(r"Double Commander (\\server\data)"),
            Some(r"\\server\data")
        );
        assert_eq!(title_path("Double Commander (64 bit)"), None);
    }

    #[test]
    fn selected_tab_precedes_exported_inactive_tabs() {
        let output = "\u{feff}D:\\\r\nE:\\tabs\\\r\nC:\\A &amp; B\\\r\n";
        assert_eq!(
            collect(r"DC (c:\A & B)", output),
            [r"C:\A & B\", r"D:\", r"E:\tabs\"]
        );
    }
}
