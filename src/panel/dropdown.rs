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
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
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
        Ok(Self {
            hwnd,
            view: RefCell::new(View::dropdown(style)),
            escape: Cell::new(false),
            leave: Cell::new(None),
        })
    }

    pub(super) fn bind_escape(&self, owner: HWND, bind: bool) {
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
    if ui.dropdown.get().is_none() || ui.closed.get() {
        return DefWindowProcW(hwnd, msg, w, l);
    }
    match msg {
        WM_ERASEBKGND => return 1,
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as isize,
        WM_PAINT => ui.paint(hwnd),
        WM_PRINTCLIENT => ui.surface(hwnd).borrow().print(w as HDC),
        WM_CLOSE => ui.callback(|| ui.collapse()),
        _ => return ui.callback(|| ui.pointer_message(hwnd, msg, w, l)),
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

    pub(super) fn place_list(&self, new_group: bool) {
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
            let changed = list
                .view
                .borrow_mut()
                .set_callout(r, bar.left + x, r.bottom <= bar.top);
            let flags = SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW | SWP_NOSENDCHANGING;
            if new_group {
                // Move and replace the layered bitmap in one operation. Showing
                // the old bitmap at the new anchor first flashes the wrong rows.
                list.leave.set(None);
                if !list
                    .view
                    .borrow_mut()
                    .render(&self.data.borrow(), false, self.global, false)
                {
                    return;
                }
                let at = POINT {
                    x: r.left,
                    y: r.top,
                };
                ValidateRect(list.hwnd, null());
                self.present(list.hwnd, null_mut(), true, &at);
                if IsWindowVisible(list.hwnd) == 0 {
                    SetWindowPos(
                        list.hwnd,
                        HWND_TOP,
                        0,
                        0,
                        0,
                        0,
                        flags | SWP_NOMOVE | SWP_NOSIZE | SWP_NOREDRAW,
                    );
                }
            } else {
                if changed {
                    InvalidateRect(list.hwnd, null(), 0);
                }
                SetWindowPos(
                    list.hwnd,
                    HWND_TOP,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    flags,
                );
            }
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

    pub(super) fn menu_anchor(&self, hit: Hit) -> Option<RECT> {
        let mut rect = self.view.borrow().menu_button(hit)?;
        let mut origin = POINT::default();
        unsafe {
            if ClientToScreen(self.hwnd, &mut origin) == 0 {
                return None;
            }
            OffsetRect(&mut rect, origin.x, origin.y);
        }
        Some(rect)
    }

    pub(super) fn is_more(&self, hit: Hit) -> bool {
        match hit {
            Hit::More => true,
            Hit::Button(i) => self
                .data
                .borrow()
                .buttons
                .get(i)
                .is_some_and(|b| b.command == Command::More),
            _ => false,
        }
    }

    // Latch the button independently of the painted hover. Layout and menu
    // dismissal can both generate mouse messages without any physical move.
    pub(super) fn hover_move(&self, hit: Hit) {
        if self.hover_button.replace(hit) == hit {
            return;
        }
        self.pending_hover.set(None);
        if !matches!(hit, Hit::Button(_) | Hit::Overflow | Hit::More) {
            return;
        }
        let fg = unsafe { GetForegroundWindow() };
        if fg != self.hwnd && fg != self.target {
            return;
        }
        if self.cursor_hit() != hit {
            // A queued move is already obsolete. Do not latch a button we
            // didn't open, even if the next move comes back to this button.
            self.hover_button.set(Hit::Empty);
            return;
        }
        if let Hit::Button(i) = hit {
            let command = self.data.borrow().buttons.get(i).map(|b| b.command);
            match command {
                Some(Command::Group(g)) => return self.group(g, false),
                Some(Command::More) => {}
                _ => return,
            }
        }
        // Only native menus steal input; let the pointer pass over them.
        self.pending_hover
            .set(Some(Instant::now() + Duration::from_millis(125)));
    }

    pub(super) fn menu_closed(&self, trigger: Hit) {
        // TrackPopupMenuEx consumes mouse moves. Reconcile the latch now:
        // allow immediate re-entry, but never reopen under a stationary cursor.
        self.pending_hover.set(None);
        self.hover_button.set(trigger);
        self.hover_leave();
        self.tip_changed.set(true);
    }

    pub(super) fn hover_leave(&self) {
        // A tooltip or menu can take capture while the pointer is still on
        // the button. Only re-arm it after actually leaving its bounds.
        let mut p = POINT::default();
        if unsafe { GetCursorPos(&mut p) } == 0
            || self.view.borrow().hit(client(self.hwnd, p)) != self.hover_button.get()
        {
            self.hover_button.set(Hit::Empty);
            self.pending_hover.set(None);
        }
    }

    pub(super) fn tick_list(&self) {
        let hover = self.hover_enabled.get();
        let pending = self.pending_hover.get();
        if pending.is_none() && !self.expanded() {
            return;
        }
        let fg = unsafe { GetForegroundWindow() };
        if pending.is_some_and(|due| Instant::now() >= due) {
            self.pending_hover.set(None);
            let hit = self.hover_button.get();
            if (fg == self.hwnd || fg == self.target) && self.cursor_hit() == hit {
                match hit {
                    Hit::Overflow => self.overflow(true),
                    _ if self.is_more(hit) => self.push(Action::HoverMore),
                    _ => {}
                }
            }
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

    pub(super) fn button(&self, i: usize) {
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
                if current && self.expanded() {
                    self.data.borrow_mut().cancel_initial();
                    self.collapse();
                } else {
                    self.group(g, true);
                }
            }
            Command::Paste => self.with_path(Action::Paste),
            Command::More => self.push(Action::More),
        }
    }

    pub(super) fn overflow(&self, hover: bool) {
        let trigger = if hover {
            self.menu_anchor(Hit::Overflow)
        } else {
            None
        };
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
            let params = TPMPARAMS {
                cbSize: size_of::<TPMPARAMS>() as u32,
                rcExclude: bar,
            };
            let chosen = crate::menu::hover::track(self.hwnd, menu, trigger, || {
                TrackPopupMenuEx(
                    menu,
                    TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTALIGN | TPM_VERTICAL,
                    bar.right,
                    bar.bottom,
                    self.hwnd,
                    &params,
                )
            });
            DestroyMenu(menu);
            if hover {
                self.menu_closed(Hit::Overflow);
            }
            if chosen > 0 {
                self.button(chosen as usize - 1);
            }
        }
    }
}
