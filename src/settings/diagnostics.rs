use super::*;
use std::sync::mpsc::{self, Receiver, TryRecvError};

const BODY: i32 = 210;
const TIMER: usize = 1;

// The tray command needs a foreground window for cross-process mouse capture,
// but must not cover the picker with the settings form.
pub(super) unsafe fn prompt(instance: windows_sys::Win32::Foundation::HINSTANCE) -> HWND {
    use windows_sys::Win32::System::SystemServices::{SS_CENTER, SS_CENTERIMAGE};
    let mut point = POINT::default();
    GetCursorPos(&mut point);
    CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
        w!("STATIC"),
        null(),
        WS_POPUP | WS_BORDER | SS_CENTER | SS_CENTERIMAGE,
        point.x,
        point.y,
        1,
        1,
        null_mut(),
        null_mut(),
        instance,
        null(),
    )
}

pub(super) unsafe fn show_prompt(form: &Form) -> Result<()> {
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    ensure!(
        GetMonitorInfoW(
            MonitorFromWindow(form.hwnd, MONITOR_DEFAULTTONEAREST),
            &mut mi
        ) != 0,
        "无法定位探测提示"
    );
    let area = mi.rcWork;
    let width = form.px(450).min(area.right - area.left);
    SendMessageW(form.hwnd, WM_SETFONT, form.font as usize, 0);
    ensure!(
        SetWindowPos(
            form.hwnd,
            HWND_TOPMOST,
            area.left + (area.right - area.left - width) / 2,
            area.top + form.px(12),
            width,
            form.px(38),
            SWP_SHOWWINDOW
        ) != 0,
        "无法显示探测提示"
    );
    SetForegroundWindow(form.hwnd);
    SetFocus(form.hwnd);
    Ok(())
}

// Keep the receiver with the dialog, never a pointer to it in the worker. A slow
// UIA provider must not delay closing, and its reply cannot reach a later pick.
pub(super) struct Report {
    hwnd: HWND,
    disabled: HWND,
    font: HFONT,
    result: Receiver<String>,
    text: String,
}

impl Drop for Report {
    fn drop(&mut self) {
        unsafe {
            if !self.disabled.is_null() {
                EnableWindow(self.disabled, 1);
            }
            theme::select(self.hwnd, palette::DEFAULT);
            DestroyWindow(self.hwnd);
            if !self.font.is_null() {
                DeleteObject(self.font);
            }
        }
    }
}

unsafe fn layout(hwnd: HWND) {
    let scale = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as i32;
    if scale == 0 || IsIconic(hwnd) != 0 {
        return;
    }
    let px = |n: i32| (n * scale + 48) / 96;
    let mut bounds = RECT::default();
    GetClientRect(hwnd, &mut bounds);
    let (w, h) = (bounds.right, bounds.bottom);
    let place = |id, x, y, width, height| {
        MoveWindow(GetDlgItem(hwnd, id), x, y, width, height, 1);
    };
    place(theme::SECTION, px(18), px(10), w - px(36), px(26));
    place(BODY, px(18), px(43), w - px(36), h - px(105));
    place(theme::NOTE, px(18), h - px(42), w - px(342), px(24));
    place(PICK_DIAGNOSE, w - px(314), h - px(48), px(106), px(32));
    place(IDOK, w - px(200), h - px(48), px(96), px(32));
    place(IDCANCEL, w - px(96), h - px(48), px(78), px(32));
}

unsafe extern "system" fn dialog(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    let id = match msg {
        WM_CLOSE => IDCANCEL,
        WM_COMMAND if matches!(wp as i32, IDOK | IDCANCEL | PICK_DIAGNOSE) => wp as i32,
        WM_GETMINMAXINFO => return minimum_size(hwnd, lp, 544, 260),
        WM_ACTIVATE => {
            // A background panel can still be docked to the window just picked.
            let order = if wp as u16 == WA_INACTIVE as u16 {
                HWND_NOTOPMOST
            } else {
                HWND_TOPMOST
            };
            SetWindowPos(
                hwnd,
                order,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
            return 0;
        }
        WM_DPICHANGED => {
            let r = *(lp as *const RECT);
            let dpi = wp as u16;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, dpi as isize);
            SetWindowPos(
                hwnd,
                null_mut(),
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            PostMessageW(hwnd, SCALE_CHANGED, 0, 0);
            return 1;
        }
        WM_SIZE => {
            layout(hwnd);
            return 0;
        }
        WM_ERASEBKGND => {
            let mut r = RECT::default();
            GetClientRect(hwnd, &mut r);
            FillRect(wp as _, &r, GetStockObject(WHITE_BRUSH));
            SetWindowLongPtrW(hwnd, 0, 1);
            return 1;
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => return theme::colors(wp as _, lp as _),
        WM_DRAWITEM if wp as i32 == theme::SECTION => return theme::heading(hwnd, lp),
        WM_NOTIFY => return theme::button(hwnd, lp),
        _ => return 0,
    };
    PostMessageW(hwnd, ACTION, id as usize, 0);
    1
}

impl Report {
    pub(super) unsafe fn open(form: &Form, target: crate::Target, cfg: &Config) -> Result<Self> {
        let template = Template {
            header: DLGTEMPLATE {
                style: STYLE,
                dwExtendedStyle: WS_EX_DLGMODALFRAME,
                ..Default::default()
            },
            strings: [0; 3],
        };
        let hwnd = CreateDialogIndirectParamW(
            GetModuleHandleW(null()),
            &template.header,
            form.hwnd,
            Some(dialog),
            0,
        );
        if hwnd.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        let (send, result) = mpsc::channel();
        let mut report = Self {
            hwnd,
            disabled: null_mut(),
            font: null_mut(),
            result,
            text: String::new(),
        };
        SetWindowTextW(hwnd, w!("窗口诊断"));
        theme::select(hwnd, cfg.get(palette::KEY, palette::DEFAULT));
        let control = |id, class, text: &str, style| child(hwnd, class, text, style, id, [0; 4]);
        control(theme::SECTION, w!("STATIC"), "窗口探测报告", SS_OWNERDRAW)?;
        let body = control(
            BODY,
            w!("RICHEDIT50W"),
            "",
            WS_TABSTOP
                | WS_BORDER
                | WS_VSCROLL
                | (ES_MULTILINE | ES_AUTOVSCROLL | ES_READONLY | ES_NOHIDESEL) as u32,
        )?;
        SendMessageW(body, WM_USER + 89, 1, 0); // EM_SETTEXTMODE / TM_PLAINTEXT
        SendMessageW(body, EM_LIMITTEXT, 0, 0);
        SetWindowTextW(body, w!("正在读取目标窗口的控件结构…"));
        control(
            theme::NOTE,
            w!("STATIC"),
            "只读探测，可复制报告反馈适配问题。",
            0,
        )?;
        control(PICK_DIAGNOSE, w!("BUTTON"), "重新点选…", WS_TABSTOP)?;
        control(
            IDOK,
            w!("BUTTON"),
            "复制报告",
            WS_TABSTOP | WS_DISABLED | BS_DEFPUSHBUTTON as u32,
        )?;
        control(IDCANCEL, w!("BUTTON"), "关闭", WS_TABSTOP)?;
        SendMessageW(hwnd, DM_SETDEFID, IDOK as usize, 0);
        let mut owner = RECT::default();
        if GetWindowRect(form.hwnd, &mut owner) == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let (w, h) = (form.px(680), form.px(468));
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, form.scale as isize);
        if SetWindowPos(
            hwnd,
            null_mut(),
            (owner.left + owner.right - w) / 2,
            (owner.top + owner.bottom - h) / 2,
            w,
            h,
            SWP_NOZORDER | SWP_NOACTIVATE,
        ) == 0
        {
            return Err(io::Error::last_os_error().into());
        }
        report.update_font()?;
        ensure!(
            SetTimer(hwnd, TIMER, 100, None) != 0,
            "无法启动诊断计时器。"
        );

        // HWND is an opaque system handle, not a pointer to thread-local UI data.
        // Preserve the original PID and identity rather than re-reading a reused handle.
        let crate::Target {
            hwnd: raw,
            pid,
            exe,
            class,
            title,
        } = target;
        let raw = raw as usize;
        let draft = cfg.clone();
        std::thread::Builder::new().spawn(move || {
            let target = crate::Target {
                hwnd: raw as HWND,
                pid,
                exe,
                class,
                title,
            };
            let _ = send.send(xyjump::dialog::diagnose(&target, &draft));
        })?;
        if IsWindowEnabled(form.hwnd) != 0 {
            EnableWindow(form.hwnd, 0);
            report.disabled = form.hwnd;
        }
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetFocus(body);
        Ok(report)
    }

    unsafe fn update_font(&mut self) -> Result<()> {
        let scale = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as i32;
        let font = ui_font((14 * scale + 48) / 96, 400);
        ensure!(!font.is_null(), "无法创建诊断窗口字体。");
        for id in [
            theme::SECTION,
            BODY,
            theme::NOTE,
            PICK_DIAGNOSE,
            IDOK,
            IDCANCEL,
        ] {
            let child = GetDlgItem(self.hwnd, id);
            SendMessageW(child, WM_SETFONT, font as usize, 1);
            if id == BODY {
                let margin = ((9 * scale + 48) / 96) as isize;
                SendMessageW(child, EM_SETMARGINS, 3, margin | (margin << 16));
            }
        }
        if !self.font.is_null() {
            DeleteObject(self.font);
        }
        self.font = font;
        layout(self.hwnd);
        Ok(())
    }

    unsafe fn poll(&mut self) {
        if !self.text.is_empty() {
            return;
        }
        self.text = match self.result.try_recv() {
            Ok(text) => text,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => "窗口诊断意外中断，请重新点选。".into(),
        };
        KillTimer(self.hwnd, TIMER);
        let body = GetDlgItem(self.hwnd, BODY);
        SetWindowTextW(body, wide(&self.text).as_ptr());
        SendMessageW(body, EM_SETSEL, 0, 0);
        SendMessageW(body, EM_SCROLLCARET, 0, 0);
        EnableWindow(GetDlgItem(self.hwnd, IDOK), 1);
    }
}

// Share the settings pump: shutdown messages for the owner must still run
// immediately, including while the report is waiting on another process.
pub(super) unsafe fn dispatch(active: &mut Option<Report>, msg: &MSG) -> bool {
    let Some(report) = active else { return false };
    let hwnd = report.hwnd;
    if msg.hwnd == hwnd {
        match msg.message {
            ACTION if matches!(msg.wParam as i32, IDCANCEL | PICK_DIAGNOSE) => {
                let owner = GetWindow(hwnd, GW_OWNER);
                *active = None;
                if IsWindowVisible(owner) != 0 {
                    SetForegroundWindow(owner);
                    SetFocus(GetDlgItem(owner, PICK_DIAGNOSE));
                }
                if msg.wParam as i32 == PICK_DIAGNOSE {
                    PostMessageW(owner, ACTION, PICK_DIAGNOSE as usize, 0);
                }
                return true;
            }
            ACTION if msg.wParam as i32 == IDOK => {
                if !report.text.is_empty() {
                    let status = match xyjump::desktop::copy(hwnd, &report.text) {
                        Ok(()) => w!("报告已复制到剪贴板。"),
                        Err(_) => w!("复制失败，请稍后重试。"),
                    };
                    SetWindowTextW(GetDlgItem(hwnd, theme::NOTE), status);
                }
                return true;
            }
            WM_TIMER if msg.wParam == TIMER => {
                report.poll();
                return true;
            }
            SCALE_CHANGED => {
                if let Err(e) = report.update_font() {
                    SetWindowTextW(GetDlgItem(hwnd, theme::NOTE), wide(&e.to_string()).as_ptr());
                }
                return true;
            }
            _ => {}
        }
    } else if IsChild(hwnd, msg.hwnd) == 0 {
        return false;
    }
    if IsDialogMessageW(hwnd, msg) == 0 {
        TranslateMessage(msg);
        DispatchMessageW(msg);
    }
    true
}
