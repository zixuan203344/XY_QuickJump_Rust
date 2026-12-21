use super::*;
use xyjump::target::{JumpRule, JUMP_MODES};

const STYLE: u32 = WS_POPUP | WS_CAPTION | WS_SYSMENU | DS_MODALFRAME as u32;
const WIDTH: i32 = 456;
const HEIGHT: i32 = 220;
const EXE_LABEL: i32 = 200;
const EXE: i32 = 201;
const EXE_HINT: i32 = 202;
const TITLE_LABEL: i32 = 203;
const WINDOW_TITLE: i32 = 204;
const TITLE_HINT: i32 = 205;
const MODE_LABEL: i32 = 206;
const MODE: i32 = 207;
const ENABLED: i32 = 208;
const REFIT: u32 = WM_APP + 4;

unsafe extern "system" fn dialog(hwnd: HWND, msg: u32, wp: WPARAM, _: LPARAM) -> isize {
    let id = match msg {
        WM_CLOSE => IDCANCEL,
        WM_COMMAND if matches!(wp as i32, IDOK | IDCANCEL) => wp as i32,
        WM_DPICHANGED | WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_EXITSIZEMOVE => {
            // Apply our layout after the dialog manager moves to the new monitor.
            PostMessageW(hwnd, REFIT, 0, 0);
            return 0;
        }
        _ => return 0,
    };
    PostMessageW(hwnd, ACTION, id as usize, 0);
    1
}

struct Editor {
    hwnd: HWND,
    disabled: HWND,
    font: HFONT,
    pending: Vec<MSG>,
}

impl Drop for Editor {
    fn drop(&mut self) {
        unsafe {
            if !self.disabled.is_null() {
                EnableWindow(self.disabled, 1);
            }
            DestroyWindow(self.hwnd);
            if !self.font.is_null() {
                DeleteObject(self.font);
            }
            for msg in &self.pending {
                PostMessageW(msg.hwnd, msg.message, msg.wParam, msg.lParam);
            }
        }
    }
}

pub(super) fn edit(owner: HWND, initial: &JumpRule, adding: bool) -> Result<Option<JumpRule>> {
    unsafe {
        let template = Template {
            header: DLGTEMPLATE {
                style: STYLE,
                dwExtendedStyle: WS_EX_DLGMODALFRAME,
                ..Default::default()
            },
            strings: [0; 3],
        };
        let instance = GetModuleHandleW(null());
        let hwnd = CreateDialogIndirectParamW(instance, &template.header, owner, Some(dialog), 0);
        if hwnd.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        let mut editor = Editor {
            hwnd,
            disabled: null_mut(),
            font: null_mut(),
            pending: Vec::new(),
        };
        let caption = if adding {
            w!("增加跳转规则")
        } else {
            w!("编辑跳转规则")
        };
        SetWindowTextW(hwnd, caption);
        let control = |id: i32, class, text: &str, style| -> Result<HWND> {
            let child = CreateWindowExW(
                0,
                class,
                wide(text).as_ptr(),
                WS_CHILD | WS_VISIBLE | style,
                0,
                0,
                0,
                0,
                hwnd,
                id as _,
                instance,
                null(),
            );
            if child.is_null() {
                return Err(io::Error::last_os_error().into());
            }
            Ok(child)
        };
        let field = WS_TABSTOP | WS_BORDER | ES_AUTOHSCROLL as u32;
        control(EXE_LABEL, w!("STATIC"), "进程名", 0)?;
        let exe = control(EXE, w!("EDIT"), &initial.exe, field)?;
        control(
            EXE_HINT,
            w!("STATIC"),
            "必填，例如 notepad.exe，也可粘贴完整路径。",
            0,
        )?;
        control(TITLE_LABEL, w!("STATIC"), "窗口标题", 0)?;
        control(WINDOW_TITLE, w!("EDIT"), &initial.title, field)?;
        control(
            TITLE_HINT,
            w!("STATIC"),
            "可选，按包含匹配；留空则匹配该进程的所有窗口。",
            0,
        )?;
        control(MODE_LABEL, w!("STATIC"), "跳转方式", 0)?;
        let mode = control(
            MODE,
            w!("COMBOBOX"),
            "",
            WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWNLIST as u32,
        )?;
        for item in JUMP_MODES {
            ensure!(
                SendMessageW(mode, CB_ADDSTRING, 0, wide(item).as_ptr() as isize) >= 0,
                "无法添加跳转方式。"
            );
        }
        SendMessageW(mode, CB_SETCURSEL, (initial.mode as isize - 1) as usize, 0);
        let enabled = control(
            ENABLED,
            w!("BUTTON"),
            "启用此规则",
            WS_TABSTOP | BS_AUTOCHECKBOX as u32,
        )?;
        SendMessageW(enabled, BM_SETCHECK, initial.enabled as usize, 0);
        control(
            IDOK,
            w!("BUTTON"),
            "确定",
            WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
        )?;
        control(IDCANCEL, w!("BUTTON"), "取消", WS_TABSTOP)?;
        SendMessageW(hwnd, DM_SETDEFID, IDOK as usize, 0);
        editor.layout(true)?;
        if IsWindowEnabled(owner) != 0 {
            EnableWindow(owner, 0);
            editor.disabled = owner;
        }
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetFocus(exe);
        SendMessageW(exe, EM_SETSEL, 0, -1);
        editor.run(owner)
    }
}

impl Editor {
    unsafe fn layout(&mut self, initial: bool) -> Result<()> {
        let hwnd = self.hwnd;
        let anchor = if initial {
            GetWindow(hwnd, GW_OWNER)
        } else {
            hwnd
        };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let monitor = MonitorFromWindow(anchor, MONITOR_DEFAULTTONEAREST);
        let mut rect = RECT::default();
        if GetMonitorInfoW(monitor, &mut info) == 0 || GetWindowRect(anchor, &mut rect) == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let work = info.rcWork;
        let (w, h) = (work.right - work.left, work.bottom - work.top);
        let flags = SWP_NOACTIVATE | SWP_NOZORDER;
        if initial {
            // Measure DPI on the owner's monitor, not necessarily the primary one.
            SetWindowPos(
                hwnd,
                null_mut(),
                work.left + w / 2,
                work.top + h / 2,
                0,
                0,
                flags | SWP_NOSIZE,
            );
        }
        let dpi = GetDpiForWindow(hwnd);
        let mut frame = RECT::default();
        if AdjustWindowRectExForDpi(&mut frame, STYLE, 0, WS_EX_DLGMODALFRAME, dpi) == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let (dx, dy) = (frame.right - frame.left, frame.bottom - frame.top);
        let scale = (dpi as i32)
            .min((w - dx) * 96 / WIDTH)
            .min((h - dy) * 96 / HEIGHT)
            .max(1);
        let px = |n: i32| (n * scale + 48) / 96;
        let (cx, cy) = ((px(WIDTH) + dx).min(w), (px(HEIGHT) + dy).min(h));
        let (x, y) = if initial {
            (
                (rect.left + rect.right - cx) / 2,
                (rect.top + rect.bottom - cy) / 2,
            )
        } else {
            (rect.left, rect.top)
        };
        let x = x.clamp(work.left, work.right - cx);
        let y = y.clamp(work.top, work.bottom - cy);
        if SetWindowPos(hwnd, null_mut(), x, y, cx, cy, flags) == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let font = CreateFontW(
            -px(14),
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            0,
            0,
            CLEARTYPE_QUALITY as u32,
            0,
            w!("Microsoft YaHei UI"),
        );
        ensure!(!font.is_null(), "无法创建跳转规则窗口字体。");
        let place = |id, x, y, width, height| {
            let child = GetDlgItem(hwnd, id);
            SendMessageW(child, WM_SETFONT, font as usize, 0);
            MoveWindow(child, px(x), px(y), px(width), px(height), 1);
            if matches!(id, EXE | WINDOW_TITLE) {
                let margin = px(5) as isize;
                SendMessageW(child, EM_SETMARGINS, 3, margin | (margin << 16));
            }
        };
        place(EXE_LABEL, 18, 20, 76, 24);
        place(EXE, 96, 16, 342, 27);
        place(EXE_HINT, 96, 46, 342, 22);
        place(TITLE_LABEL, 18, 78, 76, 24);
        place(WINDOW_TITLE, 96, 74, 342, 27);
        place(TITLE_HINT, 96, 104, 342, 22);
        place(MODE_LABEL, 18, 136, 76, 24);
        place(MODE, 96, 132, 342, 180);
        place(ENABLED, 18, 174, 158, 30);
        place(IDOK, 266, 174, 82, 30);
        place(IDCANCEL, 356, 174, 82, 30);
        if !self.font.is_null() {
            DeleteObject(self.font);
        }
        self.font = font;
        Ok(())
    }

    unsafe fn rule(&self) -> Result<JumpRule> {
        let control = |id| GetDlgItem(self.hwnd, id);
        let text = |id| {
            let mut value = window_text(control(id));
            value.truncate(value.trim_end().len());
            value.drain(..value.len() - value.trim_start().len());
            value
        };
        let mut exe = text(EXE);
        // Explorer's “Copy as path” surrounds the path with quotes.
        if exe.len() >= 2 && exe.starts_with('"') && exe.ends_with('"') {
            exe.pop();
            exe.remove(0);
        }
        if let Some(last) = exe.rfind(['\\', '/']) {
            exe.drain(..=last);
        }
        let rule = JumpRule {
            exe,
            title: text(WINDOW_TITLE),
            mode: (SendMessageW(control(MODE), CB_GETCURSEL, 0, 0) + 1) as u8,
            enabled: SendMessageW(control(ENABLED), BM_GETCHECK, 0, 0) != 0,
        };
        rule.validate()?;
        Ok(rule)
    }

    unsafe fn run(&mut self, owner: HWND) -> Result<Option<JumpRule>> {
        let hwnd = self.hwnd;
        let mut msg = MSG::default();
        while IsWindow(hwnd) != 0 {
            match GetMessageW(&mut msg, null_mut(), 0, 0) {
                -1 => return Err(io::Error::last_os_error().into()),
                0 => {
                    PostQuitMessage(msg.wParam as i32);
                    return Ok(None);
                }
                _ => {}
            }
            // These requests belong to the settings loop, not its window procedure.
            if msg.hwnd == owner
                && matches!(
                    msg.message,
                    ACTION | FIELD_CHANGED | SCALE_CHANGED | WM_CLOSE
                )
            {
                self.pending.push(msg);
                if msg.message == WM_CLOSE {
                    return Ok(None);
                }
                continue;
            }
            if msg.hwnd == hwnd && msg.message == REFIT {
                self.layout(false)?;
                continue;
            }
            if msg.hwnd == hwnd && msg.message == ACTION {
                if msg.wParam as i32 == IDCANCEL {
                    return Ok(None);
                }
                match self.rule() {
                    Ok(rule) => return Ok(Some(rule)),
                    Err(e) => {
                        MessageBoxW(
                            hwnd,
                            wide(&e.to_string()).as_ptr(),
                            w!("跳转规则"),
                            MB_ICONWARNING,
                        );
                        SetFocus(GetDlgItem(hwnd, EXE));
                    }
                }
                continue;
            }
            if msg.message == WM_KEYDOWN
                && IsChild(hwnd, msg.hwnd) != 0
                && matches!(GetDlgCtrlID(msg.hwnd), EXE | WINDOW_TITLE)
                && msg.wParam as u16 == VK_A
                && GetKeyState(VK_CONTROL as i32) < 0
            {
                SendMessageW(msg.hwnd, EM_SETSEL, 0, -1);
                continue;
            }
            if IsDialogMessageW(hwnd, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        Ok(None)
    }
}
