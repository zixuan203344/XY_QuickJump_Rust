use super::*;

// One lazily created, non-activating owned window per toolbar. The edit and
// keyboard focus stay on the toolbar, even when the list covers the picker.
pub(super) struct Dropdown {
    pub hwnd: HWND,
    pub view: RefCell<View>,
    escape: Cell<bool>,
    leave: Cell<Option<Instant>>,
}

impl Dropdown {
    unsafe fn create(ui: &Ui) -> Result<Self> {
        let instance = GetModuleHandleW(null());
        let class = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(list_proc),
            hInstance: instance,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            lpszClassName: w!("XYJump.Dropdown"),
            ..Default::default()
        };
        ensure!(
            RegisterClassW(&class) != 0 || GetLastError() == ERROR_CLASS_ALREADY_EXISTS,
            "注册路径列表失败：{}",
            io::Error::last_os_error()
        );
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.lpszClassName,
            w!("快速跳转 · 路径列表"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            ui.hwnd,
            null_mut(),
            instance,
            null(),
        );
        ensure!(
            !hwnd.is_null(),
            "创建路径列表失败：{}",
            io::Error::last_os_error()
        );
        let style = Style::read(&ui.data.borrow().cfg, ui.view.borrow().style.dpi);
        let list = Self {
            hwnd,
            view: RefCell::new(View::dropdown(style)),
            escape: Cell::new(false),
            leave: Cell::new(None),
        };
        list.apply_alpha();
        Ok(list)
    }

    pub fn apply_alpha(&self) {
        let alpha = self.view.borrow().style.alpha;
        unsafe {
            let ex = GetWindowLongW(self.hwnd, GWL_EXSTYLE) as u32;
            if alpha < 255 {
                SetWindowLongW(self.hwnd, GWL_EXSTYLE, (ex | WS_EX_LAYERED) as i32);
                SetLayeredWindowAttributes(self.hwnd, 0, alpha, LWA_ALPHA);
            } else if ex & WS_EX_LAYERED != 0 {
                SetWindowLongW(self.hwnd, GWL_EXSTYLE, (ex & !WS_EX_LAYERED) as i32);
            }
        }
    }

    fn bind_escape(&self, owner: HWND, bind: bool) {
        if bind == self.escape.get() {
            return;
        }
        unsafe {
            if bind {
                self.escape
                    .set(RegisterHotKey(owner, 2, MOD_NOREPEAT, VK_ESCAPE as u32) != 0);
            } else {
                UnregisterHotKey(owner, 2);
                self.escape.set(false);
            }
        }
    }
}

unsafe extern "system" fn list_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let owner = GetWindow(hwnd, GW_OWNER);
    let raw = GetWindowLongPtrW(owner, GWLP_USERDATA) as *const Ui;
    if raw.is_null() {
        return DefWindowProcW(hwnd, msg, w, l);
    }
    Rc::increment_strong_count(raw);
    let ui = Rc::from_raw(raw);
    let Some(list) = ui.dropdown.get() else {
        return DefWindowProcW(hwnd, msg, w, l);
    };
    match msg {
        WM_ERASEBKGND => return 1,
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as isize,
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            list.view
                .borrow_mut()
                .paint(dc, &ui.data.borrow(), false, false, false);
            EndPaint(hwnd, &ps);
        }
        WM_CLOSE => ui.collapse(),
        _ => return ui.pointer_message(hwnd, msg, w, l),
    }
    0
}

impl Ui {
    pub(super) fn expanded(&self) -> bool {
        self.view.borrow().expanded
    }

    pub(super) fn visible_list(&self) -> Option<&Dropdown> {
        self.dropdown.get().filter(|_| self.expanded())
    }

    pub(super) fn surface(&self, hwnd: HWND) -> &RefCell<View> {
        match self.dropdown.get() {
            Some(list) if hwnd == list.hwnd => &list.view,
            _ => &self.view,
        }
    }

    pub(super) fn rows(&self) -> &RefCell<View> {
        self.visible_list().map_or(&self.view, |list| &list.view)
    }

    pub(super) fn expand(&self) {
        if !self.view.borrow().is_toolbar() || self.preview.is_some() {
            return;
        }
        if self.dropdown.get().is_none() {
            match unsafe { Dropdown::create(self) } {
                Ok(list) => {
                    let _ = self.dropdown.set(list);
                }
                Err(e) => {
                    crate::notice::show(&e.to_string(), true);
                    return;
                }
            }
        }
        self.view.borrow_mut().expanded = true;
    }

    pub(super) fn place_list(&self) {
        let Some(list) = self.visible_list() else {
            return;
        };
        let size = list.view.borrow().dropdown_size();
        let button = {
            let data = self.data.borrow();
            if data.query.is_empty() {
                data.buttons
                    .iter()
                    .position(|b| b.command == Command::Group(data.active))
            } else {
                None
            }
        };
        let view = self.view.borrow();
        let x = view.anchor_x(button);
        let offset = if button.is_some() {
            x - size.cx / 2
        } else {
            view.style.px(8)
        };
        drop(view);
        unsafe {
            let mut bar = RECT::default();
            if GetWindowRect(self.hwnd, &mut bar) == 0 || IsWindowVisible(self.hwnd) == 0 {
                self.collapse();
                return;
            }
            let work = position::work_area(MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST));
            let Some(r) = position::dropdown_rect(work, bar, bar.left + offset, size) else {
                self.collapse();
                return;
            };
            let region =
                list.view
                    .borrow_mut()
                    .callout_region(r, bar.left + x, r.bottom <= bar.top);
            if let Some(region) = region {
                if SetWindowRgn(list.hwnd, region, 0) == 0 {
                    DeleteObject(region);
                }
                InvalidateRect(list.hwnd, null(), 0);
            }
            SetWindowPos(
                list.hwnd,
                HWND_TOP,
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW,
            );
            list.bind_escape(self.hwnd, GetForegroundWindow() == self.target);
        }
    }

    pub(super) fn collapse(&self) {
        self.pending_hover.set(None);
        self.open_search.set(false);
        let Some(list) = self.visible_list() else {
            return;
        };
        self.view.borrow_mut().expanded = false;
        list.leave.set(None);
        list.view.borrow_mut().hover = Hit::Empty;
        list.bind_escape(self.hwnd, false);
        self.tip_changed.set(true);
        unsafe {
            ShowWindow(list.hwnd, SW_HIDE);
        }
        self.sync_hover_enter();
        self.redraw();
    }

    // WM_MOUSELEAVE can also be sent when the picker changes capture or a
    // tooltip appears. Sample the actual hit using the existing host timer.
    // Latch the last button so closing a menu under the cursor stays closed.
    fn hover_tick(&self, fg: HWND) {
        let hit = if fg == self.hwnd || fg == self.target {
            self.cursor_hit()
        } else {
            Hit::Empty
        };
        if self.hover_button.replace(hit) != hit {
            let opens = match hit {
                Hit::Button(i) => self
                    .data
                    .borrow()
                    .buttons
                    .get(i)
                    .is_some_and(|b| b.command != Command::Paste),
                Hit::Overflow => true,
                _ => false,
            };
            self.pending_hover
                .set(opens.then(|| Instant::now() + Duration::from_millis(125)));
        } else if self
            .pending_hover
            .get()
            .is_some_and(|due| Instant::now() >= due)
        {
            self.pending_hover.set(None);
            match hit {
                Hit::Button(i) => self.button(i, true),
                Hit::Overflow => self.overflow(),
                _ => {}
            }
        }
    }

    pub(super) fn tick_list(&self) {
        let hover = self.hover_enabled.get();
        if !hover && !self.expanded() {
            return;
        }
        let fg = unsafe { GetForegroundWindow() };
        if hover {
            self.hover_tick(fg);
        }
        let Some(list) = self.visible_list() else {
            return;
        };
        unsafe {
            if IsWindowVisible(self.hwnd) == 0
                || (fg != self.hwnd && fg != self.target && !fg.is_null())
            {
                self.collapse();
                return;
            }
            list.bind_escape(self.hwnd, fg == self.target);
            let mut p = POINT::default();
            GetCursorPos(&mut p);
            let over = WindowFromPoint(p);
            if over == list.hwnd
                && self.keyboard_cursor.get().is_none()
                && GetCapture() != list.hwnd
            {
                let hit = list.view.borrow().hit(client(list.hwnd, p));
                if list.view.borrow().hover != hit {
                    list.view.borrow_mut().hover = hit;
                    self.tip_changed.set(true);
                    InvalidateRect(list.hwnd, null(), 0);
                }
            }
            if over == self.hwnd
                || over == self.edit
                || over == list.hwnd
                || GetCapture() == list.hwnd
            {
                list.leave.set(None);
            } else if GetAsyncKeyState(VK_LBUTTON as i32) < 0
                || GetAsyncKeyState(VK_RBUTTON as i32) < 0
            {
                self.collapse();
            } else if hover && fg == self.target {
                // Let the pointer cross a corner between a narrow button and the list.
                match list.leave.get() {
                    None => list.leave.set(Some(Instant::now())),
                    Some(t) if t.elapsed() >= Duration::from_millis(300) => self.collapse(),
                    _ => {}
                }
            }
        }
    }

    pub(super) fn button(&self, i: usize, hover: bool) {
        self.pending_hover.set(None);
        let Some(cmd) = self.data.borrow().buttons.get(i).map(|b| b.command) else {
            return;
        };
        match cmd {
            Command::Group(g) => {
                let current = {
                    let data = self.data.borrow();
                    data.active == g && data.query.is_empty()
                };
                // A side panel already shows its active group. Hovering it
                // again must not clear the selection or reset its scroll.
                if current && hover && !self.view.borrow().is_toolbar() {
                    return;
                }
                if current && self.expanded() {
                    if !hover {
                        self.collapse();
                    }
                } else {
                    self.group(g, !hover);
                }
            }
            Command::Paste if !hover => self.with_path(Action::Paste),
            Command::More => self.push(Action::More),
            _ => {}
        }
    }

    pub(super) fn overflow(&self) {
        self.collapse();
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            let first = self.view.borrow().overflow_start();
            for (i, b) in self.data.borrow().buttons.iter().enumerate().skip(first) {
                AppendMenuW(
                    menu,
                    MF_STRING,
                    i + 1,
                    wide(&b.text.replace('&', "&&")).as_ptr(),
                );
            }
            let mut bar = RECT::default();
            GetWindowRect(self.hwnd, &mut bar);
            SetForegroundWindow(self.hwnd);
            let params = TPMPARAMS {
                cbSize: size_of::<TPMPARAMS>() as u32,
                rcExclude: bar,
            };
            let chosen = TrackPopupMenuEx(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTALIGN | TPM_VERTICAL,
                bar.right,
                bar.bottom,
                self.hwnd,
                &params,
            );
            DestroyMenu(menu);
            if chosen > 0 {
                self.button(chosen as usize - 1, false);
            }
        }
    }
}
