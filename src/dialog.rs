use crate::{
    config::{identity, Config},
    wide,
};
use anyhow::{bail, ensure, Context, Result};
use std::{
    path::Path,
    thread::sleep,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::HWND,
    Graphics::Gdi::{RedrawWindow, RDW_ALLCHILDREN, RDW_FRAME, RDW_INVALIDATE},
    UI::{
        Input::KeyboardAndMouse::{
            IsWindowEnabled, MapVirtualKeyW, MAPVK_VK_TO_VSC, VK_D, VK_RETURN,
        },
        WindowsAndMessaging::*,
    },
};

mod automation;
mod diagnostics;
mod sort;
mod swing;

use crate::target::Target as Window;
use automation::qt;
pub use diagnostics::diagnose;

// All queued input is addressed to a validated HWND, never to the system input queue.
#[derive(Clone, Copy)]
struct Target {
    hwnd: HWND,
    tid: u32,
    pid: u32,
}

impl Target {
    fn new(hwnd: HWND) -> Option<Self> {
        let mut pid = 0;
        let tid = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        (tid != 0 && unsafe { GetAncestor(hwnd, GA_ROOT) } == hwnd).then_some(Self {
            hwnd,
            tid,
            pid,
        })
    }

    fn owns(&self, hwnd: HWND) -> bool {
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid) == self.tid
                && pid == self.pid
                && GetAncestor(hwnd, GA_ROOT) == self.hwnd
        }
    }

    fn active(&self) -> bool {
        self.owns(self.hwnd)
            && unsafe {
                GetForegroundWindow() == self.hwnd
                    && IsWindowEnabled(self.hwnd) != 0
                    && IsWindowVisible(self.hwnd) != 0
            }
    }

    fn activate(&self) -> Result<()> {
        ensure!(
            self.owns(self.hwnd)
                && unsafe { IsWindowVisible(self.hwnd) != 0 && IsWindowEnabled(self.hwnd) != 0 },
            "目标窗口已关闭或不可用"
        );
        if !self.active() {
            unsafe { SetForegroundWindow(self.hwnd) };
            for _ in 0..30 {
                if self.active() {
                    return Ok(());
                }
                sleep(Duration::from_millis(10));
            }
            bail!("无法激活目标对话框");
        }
        Ok(())
    }

    fn gui(&self) -> Option<GUITHREADINFO> {
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        (unsafe { GetGUIThreadInfo(self.tid, &mut info) } != 0).then_some(info)
    }

    fn focused(&self) -> Option<HWND> {
        let hwnd = self.gui()?.hwndFocus;
        self.owns(hwnd).then_some(hwnd)
    }

    fn navigation_focus(&self) -> Option<HWND> {
        let info = self.gui()?;
        (input_ready(self.hwnd, &info) && self.owns(info.hwndFocus)).then_some(info.hwndFocus)
    }

    fn focus(&self, hwnd: HWND) -> Result<()> {
        ensure!(
            self.active()
                && self.owns(hwnd)
                && unsafe { IsWindowEnabled(hwnd) != 0 && IsWindowVisible(hwnd) != 0 },
            "目标控件不可用"
        );
        if self.focused() != Some(hwnd) {
            send(self.hwnd, WM_NEXTDLGCTL, hwnd as usize, 1).context("无法切换焦点")?;
            ensure!(self.focused() == Some(hwnd), "无法聚焦目标控件");
        }
        Ok(())
    }

    fn enter(&self, hwnd: HWND) -> Result<()> {
        ensure!(
            self.active() && self.focused() == Some(hwnd),
            "目标控件已失去焦点，已停止跳转"
        );
        post_key(hwnd, VK_RETURN)
    }

    fn write(&self, edit: HWND, value: &str) -> Result<()> {
        ensure!(
            self.active()
                && self.owns(edit)
                && unsafe { IsWindowEnabled(edit) != 0 && IsWindowVisible(edit) != 0 },
            "目标输入框已关闭或对话框失去焦点"
        );
        self.set_text(edit, value)
    }

    fn set_text(&self, edit: HWND, value: &str) -> Result<()> {
        let buf = wide(value);
        ensure!(
            send(edit, WM_SETTEXT, 0, buf.as_ptr() as isize) == Some(1)
                && text(edit).as_deref() == Some(value),
            "无法写入目标输入框，请检查程序权限"
        );
        ensure!(self.active(), "写入时目标对话框已失去焦点");
        Ok(())
    }

    // The shell updates the breadcrumb before it has finished rebuilding the
    // view. Require a second positive sample before touching the filename.
    fn wait_for(self, path: &str, mut reached: impl FnMut() -> Result<bool>) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut previous = false;
        loop {
            ensure!(self.active(), "目标对话框已关闭或失去焦点，无法确认跳转");
            let matched = reached()?;
            ensure!(self.active(), "目标对话框已关闭或失去焦点，无法确认跳转");
            if previous && matched {
                return Ok(());
            }
            ensure!(
                Instant::now() < deadline,
                "无法确认对话框已切换到目录：{path}"
            );
            previous = matched;
            sleep(Duration::from_millis(50));
        }
    }
}

// Foreground activation precedes keyboard handoff. In particular, the picker
// can already be in front while a popup menu still owns its input queue.
fn input_ready(hwnd: HWND, info: &GUITHREADINFO) -> bool {
    info.hwndActive == hwnd
        && !info.hwndFocus.is_null()
        && info.flags & (GUI_INMENUMODE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE | GUI_INMOVESIZE)
            == 0
}

pub fn ready_to_follow(hwnd: HWND) -> bool {
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetGUIThreadInfo(0, &mut info) != 0 && input_ready(hwnd, &info) }
}

fn send(hwnd: HWND, msg: u32, w: usize, l: isize) -> Option<usize> {
    let mut result = 0;
    let ok = unsafe {
        SendMessageTimeoutW(
            hwnd,
            msg,
            w,
            l,
            SMTO_BLOCK | SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
            350,
            &mut result,
        )
    };
    (ok != 0).then_some(result)
}

fn post_key(hwnd: HWND, key: u16) -> Result<()> {
    unsafe {
        let flags = 1 | ((MapVirtualKeyW(key as u32, MAPVK_VK_TO_VSC) as isize) << 16);
        ensure!(
            PostMessageW(hwnd, WM_KEYDOWN, key as usize, flags) != 0,
            "目标窗口拒绝接收按键"
        );
        PostMessageW(hwnd, WM_KEYUP, key as usize, flags | 0xc0000000);
    }
    Ok(())
}

fn text(hwnd: HWND) -> Option<String> {
    let n = send(hwnd, WM_GETTEXTLENGTH, 0, 0)?;
    if n > 32767 {
        return None;
    }
    let mut buf = vec![0u16; n + 1];
    let len = send(hwnd, WM_GETTEXT, buf.len(), buf.as_mut_ptr() as isize)?;
    String::from_utf16(buf.get(..len)?).ok()
}

// All recognized Win32 class names are ASCII. Detection runs on the focus
// watcher, so don't allocate a String for every descendant of every dialog.
fn class_name(hwnd: HWND, buf: &mut [u8; 128]) -> &str {
    let n = unsafe { GetClassNameA(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    std::str::from_utf8(&buf[..n as usize]).unwrap_or_default()
}

#[derive(Default)]
struct Controls {
    file: HWND,
    file_rank: u8,
    address: HWND,
    breadcrumb: HWND,
    toolbar: HWND,
    folder_combo: HWND,
    address_band: HWND,
    shell: HWND,
    tree: HWND,
    browse: bool,
    direct_ui: bool,
    list: bool,
    header: bool,
}

impl Controls {
    fn inspect(target: Target) -> Self {
        unsafe extern "system" fn visit(hwnd: HWND, data: isize) -> i32 {
            let (target, controls) = &mut *(data as *mut (Target, Controls));
            if !target.owns(hwnd) {
                return 1;
            }
            match class_name(hwnd, &mut [0; 128]) {
                "DirectUIHWND" => controls.direct_ui = true,
                "SysListView32" => controls.list = true,
                "SysHeader32" => controls.header = true,
                "SHELLDLL_DefView" => controls.shell = hwnd,
                "SHBrowseForFolder ShellNameSpace Control" => controls.browse = true,
                "Address Band Root" => controls.address_band = hwnd,
                // cmb2: the legacy common dialog's read-only "Look in" list.
                "ComboBox"
                    if (GetDlgCtrlID(hwnd) == 0x471
                        || (GetDlgCtrlID(GetParent(hwnd)) == 0x471
                            && class_name(GetParent(hwnd), &mut [0; 128]) == "ComboBoxEx32"))
                        && GetWindowLongW(hwnd, GWL_STYLE) & CBS_DROPDOWNLIST
                            == CBS_DROPDOWNLIST =>
                {
                    controls.folder_combo = hwnd;
                }
                "ToolbarWindow32" => {
                    if controls.toolbar.is_null() {
                        controls.toolbar = hwnd;
                    }
                    if class_name(GetParent(hwnd), &mut [0; 128]) == "Breadcrumb Parent" {
                        controls.breadcrumb = hwnd;
                    }
                }
                "Edit" | "TEdit" | "TMaskEdit" | "TDirectoryEdit" => {
                    controls.add_edit(*target, hwnd)
                }
                "SysTreeView32"
                | "TsShellTreeView"
                | "TUiDirectoryTreeView"
                | "TFolderTreeView"
                | "TJamShellTree.UnicodeClass"
                    if IsWindowVisible(hwnd) != 0 =>
                {
                    controls.tree = hwnd
                }
                name if controls.tree.is_null()
                    && name.contains("Tree")
                    && IsWindowVisible(hwnd) != 0 =>
                {
                    controls.tree = hwnd
                }
                _ => (),
            }
            1
        }
        let mut data = (target, Self::default());
        unsafe { EnumChildWindows(target.hwnd, Some(visit), &mut data as *mut _ as isize) };
        data.1
    }

    unsafe fn add_edit(&mut self, target: Target, hwnd: HWND) {
        if GetWindowLongW(hwnd, GWL_STYLE) & (ES_PASSWORD | ES_MULTILINE | ES_READONLY) != 0 {
            return;
        }
        // edt1 / cmb13 are the conventional common-dialog filename controls.
        let mut rank = if GetDlgCtrlID(hwnd) == 0x480 { 3 } else { 1 };
        let mut parent = GetParent(hwnd);
        while parent != target.hwnd && !parent.is_null() {
            match class_name(parent, &mut [0; 128]) {
                "Breadcrumb Parent" | "Address Band Root" => {
                    self.address = hwnd;
                    return;
                }
                "SearchBox"
                | "SearchEditBoxWrapperClass"
                | "SHELLDLL_DefView"
                | "ReBarWindow32" => return,
                "ComboBoxEx32" | "ComboBox" => {
                    rank = rank.max(if GetDlgCtrlID(parent) == 0x47c { 3 } else { 2 });
                }
                _ => (),
            }
            parent = GetParent(parent);
        }
        if IsWindowVisible(hwnd) != 0 && IsWindowEnabled(hwnd) != 0 && rank > self.file_rank {
            self.file = hwnd;
            self.file_rank = rank;
        }
    }

    fn modern(&self) -> bool {
        self.direct_ui && !self.toolbar.is_null() && !self.file.is_null()
    }

    fn standard(&self) -> bool {
        self.browse
            || self.modern()
            || (self.list
                && !self.file.is_null()
                && (!self.toolbar.is_null()
                    || !self.folder_combo.is_null()
                    || (!self.shell.is_null() && self.header)))
    }

    // Neither the address *edit* nor the filename is a committed location.
    // The modern navigation pane can also retain a selection from a prior view.
    fn location(&self, target: Target) -> Option<String> {
        let bar = if self.breadcrumb.is_null() {
            self.toolbar
        } else {
            self.breadcrumb
        };
        if !bar.is_null() && target.owns(bar) && unsafe { IsWindowVisible(bar) != 0 } {
            let label = text(bar);
            if let Some(path) = label.as_deref().and_then(absolute_path) {
                return Some(path);
            }
            if let Some(path) = automation::toolbar_directory(bar, label.as_deref()) {
                return Some(path);
            }
        }
        if !self.folder_combo.is_null() && target.owns(self.folder_combo) {
            return automation::combo_directory(self.folder_combo);
        }
        None
    }

    fn at(&self, target: Target, path: &str) -> bool {
        self.location(target)
            .is_some_and(|s| same_directory(&s, path))
    }
}

fn address_value(label: &str) -> &str {
    let label = label.trim();
    if Path::new(label).is_absolute() {
        return label;
    }
    match label.split_once([':', '：']) {
        Some((_, value)) if !value.starts_with("//") => value.trim_start(),
        _ => label,
    }
}

fn absolute_path(label: &str) -> Option<String> {
    let path = address_value(label);
    Path::new(path).is_absolute().then(|| path.to_owned())
}

fn same_directory(actual: &str, expected: &str) -> bool {
    if expected.contains("://") {
        return actual == expected;
    }
    Path::new(actual).is_absolute()
        && Path::new(expected).is_absolute()
        && (actual.eq_ignore_ascii_case(expected) || identity(actual) == identity(expected))
}

// Never undo an intervening edit. The dialog can consume our text by clearing
// the field, but arbitrary replacement text may belong to the user.
fn needs_restore(old: &str, submitted: &str, current: &str) -> Result<bool> {
    if current == old {
        return Ok(false);
    }
    ensure!(
        current.is_empty() || current == submitted || same_directory(current, submitted),
        "文件名已被修改，未覆盖新内容"
    );
    Ok(true)
}

// None allows a user whitelist. Do not let a broad WPS whitelist match the
// main editor, or treat a Qt rule alone as evidence of a file dialog.
pub(crate) fn detect(window: &Window, cfg: &Config) -> Option<bool> {
    if swing::candidate(window) {
        let target = Target::new(window.hwnd).filter(|t| t.pid == window.pid)?;
        return Some(swing::inspect(target, window).is_some());
    }
    let qt = qt::window_class(&window.class);
    let native = window.class == "#32770";
    let explicit = !native && window.jump_mode(cfg) == 6;
    if !native && !qt && !explicit {
        return None;
    }
    let target = Target::new(window.hwnd).filter(|t| t.pid == window.pid)?;
    if native {
        return Controls::inspect(target).standard().then_some(true);
    }
    let wps = automation::wps_exe(&window.exe);
    if (wps && automation::wps_dialog(target).is_some()) || qt::inspect(target, explicit).is_some()
    {
        return Some(true);
    }
    (wps || explicit).then_some(false)
}

pub fn current(hwnd: HWND) -> Option<String> {
    let target = Target::new(hwnd)?;
    if qt::window_class(class_name(hwnd, &mut [0; 128])) {
        if let Some(dialog) = automation::wps_dialog(target) {
            return dialog.directory();
        }
        return qt::inspect(target, true)?.directory();
    }
    let controls = Controls::inspect(target);
    if let Some(path) = controls.location(target) {
        return Some(path);
    }
    if !controls.standard() || controls.browse {
        if !controls.tree.is_null() && target.owns(controls.tree) {
            if let Some(path) = automation::tree_directory(controls.tree) {
                return Some(path);
            }
        }
        if !controls.file.is_null() && target.owns(controls.file) {
            return text(controls.file).and_then(|s| absolute_path(&s));
        }
    }
    None
}

fn send_picker(exe: &str, title: &str, accept: &str) -> bool {
    ["QQ.exe", "QQNT.exe", "TIM.exe", "WeChat.exe", "Weixin.exe"]
        .iter()
        .any(|name| exe.eq_ignore_ascii_case(name))
        || [title, accept].iter().any(|s| {
            ["发送", "上传", "附件", "选择文件夹", "选择目录"]
                .iter()
                .any(|word| s.contains(word))
                || s.split(|ch: char| !ch.is_ascii_alphabetic()).any(|word| {
                    ["send", "upload", "attach", "folder"]
                        .iter()
                        .any(|s| word.eq_ignore_ascii_case(s))
                })
        })
}

// Freeze only the shell address band during its edit-to-breadcrumb transition.
// The file list and the rest of the dialog must remain live.
struct AddressBand {
    target: Target,
    hwnd: HWND,
    breadcrumb: HWND,
    paused: bool,
}

impl AddressBand {
    fn inspect(target: Target, controls: &Controls) -> Result<Self> {
        let hwnd = controls.address_band;
        ensure!(
            target.active()
                && target.owns(controls.breadcrumb)
                && target.owns(hwnd)
                && unsafe { IsWindowVisible(hwnd) != 0 && IsChild(hwnd, controls.breadcrumb) != 0 },
            "地址栏不可用，未提交选择"
        );
        Ok(Self {
            target,
            hwnd,
            breadcrumb: controls.breadcrumb,
            paused: false,
        })
    }

    fn pause(&mut self) -> Result<()> {
        self.paused = true;
        send(self.hwnd, WM_SETREDRAW, 0, 0).context("地址栏未响应")?;
        Ok(())
    }

    // WM_SETREDRAW clears WS_VISIBLE on the band itself. Check each child
    // below it so we never write to a stale edit hidden behind the breadcrumb.
    fn showing(&self, mut child: HWND) -> bool {
        if !self.target.owns(child)
            || !self.target.owns(self.hwnd)
            || unsafe { IsChild(self.hwnd, child) == 0 }
        {
            return false;
        }
        while child != self.hwnd {
            unsafe {
                if child.is_null() || GetWindowLongW(child, GWL_STYLE) as u32 & WS_VISIBLE == 0 {
                    return false;
                }
                child = GetParent(child);
            }
        }
        true
    }

    fn ready(&self, edit: HWND) -> bool {
        self.target.active()
            && self.target.navigation_focus() == Some(edit)
            && self.showing(edit)
            && unsafe { IsWindowEnabled(edit) != 0 }
    }

    fn wait_focus(target: Target, deadline: Instant) -> Result<HWND> {
        while Instant::now() < deadline {
            ensure!(target.active(), "目标对话框已关闭或失去焦点，未提交选择");
            if let Some(focus) = target.navigation_focus() {
                return Ok(focus);
            }
            sleep(Duration::from_millis(5));
        }
        bail!("未能聚焦地址栏，未提交选择")
    }

    fn request_editor(&self, address: HWND) -> Result<()> {
        if self.ready(address) {
            return Ok(());
        }
        if !self.paused && self.showing(address) {
            // The editor opened, but focus went back to the previous control.
            return self.target.focus(address);
        }
        // Alt+D selects the location without opening the F4 history list.
        let scan = unsafe { MapVirtualKeyW(VK_D as u32, MAPVK_VK_TO_VSC) };
        let flags = 1 | ((scan as isize) << 16) | (1 << 29);
        ensure!(
            self.target.active()
                && self.target.owns(self.breadcrumb)
                && unsafe { PostMessageW(self.breadcrumb, WM_SYSCHAR, b'd' as usize, flags) != 0 },
            "未能定位地址栏，未提交选择"
        );
        Ok(())
    }

    // Only acquire focus here. No path or Return is sent until this succeeds.
    fn acquire(target: Target) -> Result<(Self, HWND, HWND)> {
        let deadline = Instant::now() + Duration::from_millis(750);
        let original = Self::wait_focus(target, deadline)?;
        for recovery in [false, true] {
            // Re-read the band after menu teardown and on recovery. The shell
            // can replace its controls while finishing the previous navigation.
            let controls = Controls::inspect(target);
            let mut band = Self::inspect(target, &controls)?;
            if recovery {
                let focus = Self::wait_focus(target, deadline)?;
                ensure!(
                    focus == original || band.showing(focus),
                    "目标控件已失去焦点，未提交选择"
                );
            } else {
                band.pause()?;
            }
            band.request_editor(controls.address)?;
            let until = if recovery {
                deadline
            } else {
                deadline.min(Instant::now() + Duration::from_millis(150))
            };
            while Instant::now() < until {
                ensure!(target.active(), "目标对话框已关闭或失去焦点，未提交选择");
                if let Some(edit) = target.navigation_focus() {
                    let inside = band.showing(edit);
                    ensure!(edit == original || inside, "目标控件已失去焦点，未提交选择");
                    if inside && Controls::inspect(target).address == edit {
                        if !band.paused {
                            band.pause()?;
                        }
                        if band.ready(edit) {
                            return Ok((band, edit, original));
                        }
                    }
                }
                sleep(Duration::from_millis(5));
            }
            // Drop restores WS_VISIBLE before recovering a missed mnemonic.
        }
        bail!("未能聚焦地址栏，未提交选择")
    }
}

impl Drop for AddressBand {
    fn drop(&mut self) {
        if self.paused && self.target.owns(self.hwnd) {
            unsafe {
                if send(self.hwnd, WM_SETREDRAW, 1, 0).is_none() {
                    PostMessageW(self.hwnd, WM_SETREDRAW, 1, 0);
                }
                RedrawWindow(
                    self.hwnd,
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    RDW_INVALIDATE | RDW_FRAME | RDW_ALLCHILDREN,
                );
            }
        }
    }
}

// Deliver the key directly to the address control, bypassing the dialog
// manager's default-button processing. Never retry via the filename box.
fn navigate_address(target: Target, path: &str) -> Result<()> {
    let (band, edit, previous) = AddressBand::acquire(target)?;
    let old = text(edit).context("无法读取地址栏")?;
    ensure!(band.ready(edit), "地址栏已失去焦点");
    target.set_text(edit, path)?;
    let result = (|| {
        ensure!(
            Controls::inspect(target).address == edit
                && band.ready(edit)
                && text(edit).as_deref() == Some(path),
            "地址栏内容或焦点已改变，未提交选择"
        );
        let flags =
            1 | ((unsafe { MapVirtualKeyW(VK_RETURN as u32, MAPVK_VK_TO_VSC) } as isize) << 16);
        send(edit, WM_KEYDOWN, VK_RETURN as usize, flags).context("地址栏未响应")?;
        if target.owns(edit) {
            send(edit, WM_KEYUP, VK_RETURN as usize, flags | 0xc0000000);
        }
        let mut paused = Some(band);
        target.wait_for(path, || {
            if let Some(guard) = &paused {
                if !guard.showing(guard.breadcrumb) {
                    return Ok(false);
                }
                paused.take();
            }
            Ok(Controls::inspect(target).at(target, path))
        })
    })();
    // The shell can leave focus in the hidden address editor after switching
    // back to breadcrumbs. Do not move focus if the user has already moved it.
    if target.active() && target.focused() == Some(edit) {
        if unsafe { IsWindowVisible(edit) == 0 } {
            let focus = if target.owns(previous)
                && unsafe { IsWindowVisible(previous) != 0 && IsWindowEnabled(previous) != 0 }
            {
                previous
            } else {
                Controls::inspect(target).file
            };
            let _ = target.focus(focus);
        } else if result.is_err() && text(edit).as_deref() == Some(path) {
            target.write(edit, &old).context("还原地址栏失败")?;
        }
    }
    result
}

fn submit_filename(target: Target, edit: HWND, input: &str, path: &str) -> Result<()> {
    ensure!(!edit.is_null(), "未找到目标输入框");
    target.focus(edit)?;
    let old = text(edit).context("无法读取原有输入内容")?;
    ensure!(target.focused() == Some(edit), "目标输入框已失去焦点");
    let result = (|| {
        target.write(edit, input)?;
        target.enter(edit)?;
        target.wait_for(path, || {
            let controls = Controls::inspect(target);
            if target.owns(edit) {
                if let Some(value) = text(edit) {
                    needs_restore(&old, input, &value)?;
                }
            }
            Ok(controls.at(target, path))
        })
    })();

    // A legacy dialog may leave the injected path in place after navigation.
    if target.active() && target.owns(edit) {
        let value = text(edit).context("无法重新读取文件名")?;
        if needs_restore(&old, input, &value)? {
            target.write(edit, &old).context("还原文件名失败")?;
        }
    } else {
        result?;
        bail!("原文件名输入框不可用，无法还原文件名");
    }
    result
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    Address,
    Tree { confirm: bool },
    Field,
    Blocked,
}

impl Controls {
    // Choose the requested navigation method before applying restrictions on
    // confirmation. Being a sender does not itself select address-bar mode.
    fn route(&self, mode: u8, protected: bool) -> Route {
        let tree = !self.tree.is_null();
        let address = !self.breadcrumb.is_null();
        let prefer_tree = match mode {
            2 => self.browse || self.file.is_null(),
            3 | 4 => true,
            5 => false,
            _ => !address && (self.browse || !self.standard()),
        };
        if prefer_tree && tree {
            return Route::Tree {
                confirm: !protected && (mode == 3 || (mode == 4 && self.standard())),
            };
        }
        if address && (mode != 5 || protected || self.file.is_null()) {
            return Route::Address;
        }
        if protected {
            return if tree {
                Route::Tree { confirm: false }
            } else {
                Route::Blocked
            };
        }
        Route::Field
    }
}

fn navigate(
    target: Target,
    controls: &Controls,
    path: &str,
    mode: u8,
    protected: bool,
    method: &mut &'static str,
) -> Result<()> {
    let standard = controls.standard();
    // SetForegroundWindow can return before the other thread restores focus.
    // Synchronize with its message queue before taking the focus snapshot.
    send(target.hwnd, WM_NULL, 0, 0).context("目标对话框未响应")?;
    let original_focus = target.focused();
    if standard && !controls.browse && controls.at(target, path) {
        *method = "已在目标目录";
        ensure!(target.active(), "目标对话框已失去焦点");
        return Ok(());
    }
    // The address route takes its own validated focus snapshot after the
    // shortcut menu releases input. Other routes must keep the original one.
    let route = controls.route(mode, protected);
    ensure!(
        target.active() && (route == Route::Address || target.focused() == original_focus),
        "目标控件已失去焦点"
    );
    if protected {
        ensure!(
            Path::new(path).is_absolute(),
            "发送窗口只能跳转到本地或网络目录"
        );
    }
    if route == Route::Blocked {
        bail!("此窗口没有可导航的地址栏或目录树，未提交选择");
    }
    if protected && mode == 5 {
        crate::notice::show("已防止提交文件名，改用地址栏或目录树导航。", false);
    }
    if route == Route::Address {
        if matches!(mode, 3 | 4) {
            crate::notice::show("此窗口没有可用的目录树，改用地址栏导航。", false);
        }
        *method = "Windows · 地址栏";
        return navigate_address(target, path);
    }
    if let Route::Tree { confirm } = route {
        *method = if confirm {
            "Windows · 目录树确认"
        } else {
            "Windows · 目录树定位"
        };
        let result = automation::select_tree(target, controls, path, confirm);
        if result.is_ok() && standard && !controls.browse {
            return target.wait_for(path, || Ok(Controls::inspect(target).at(target, path)));
        }
        // Some custom extraction windows expose a private tree without UIA
        // items. Only fall back to a field already displaying a destination.
        if result.is_ok()
            || protected
            || standard
            || confirm
            || !target.active()
            || target.focused() != original_focus
            || controls.file.is_null()
            || !target.owns(controls.file)
            || text(controls.file)
                .and_then(|s| absolute_path(&s))
                .is_none()
        {
            return result;
        }
    }
    *method = "Windows · 文件名输入框";
    if !standard || controls.browse {
        // A custom extraction dialog normally displays the destination itself,
        // not a filename. Changing this field must not start extraction.
        ensure!(!controls.file.is_null(), "未找到可操作的目录树或路径输入框");
        if mode == 5 && !controls.browse {
            return submit_filename(target, controls.file, path, path);
        }
        *method = "Windows · 目标路径输入框";
        let edit = controls.file;
        ensure!(target.owns(edit), "目标路径输入框不可用");
        if controls.browse {
            ensure!(
                !controls.tree.is_null() && target.owns(controls.tree),
                "没有可验证选择的目录树，无法确认目标路径"
            );
            if automation::tree_directory(controls.tree).is_some_and(|s| same_directory(&s, path)) {
                ensure!(target.active(), "目标对话框已失去焦点");
                return Ok(());
            }
        }
        let old = text(edit).context("无法读取原有目标路径")?;
        ensure!(
            controls.browse
                || class_name(edit, &mut [0; 128]) == "TDirectoryEdit"
                || absolute_path(&old).is_some()
                || old.contains("://")
                || automation::destination_edit(edit),
            "无法确认该输入框是目标路径，已取消写入"
        );
        let confirm = mode == 3 || mode == 5 || (mode == 4 && standard);
        if confirm || !same_directory(&old, path) {
            ensure!(target.focused() == original_focus, "目标控件已失去焦点");
            target.focus(edit)?;
            ensure!(
                text(edit).as_deref() == Some(old.as_str()) && target.focused() == Some(edit),
                "目标路径或焦点已改变，已取消写入"
            );
            if !same_directory(&old, path) {
                target.write(edit, path)?;
            }
        }
        if controls.browse {
            if confirm {
                target.enter(edit)?;
            }
            return target.wait_for(path, || {
                ensure!(target.owns(controls.tree), "目标目录树已关闭");
                Ok(automation::tree_directory(controls.tree)
                    .is_some_and(|s| same_directory(&s, path)))
            });
        }
        // This is a destination setting, not a filename submitted for
        // navigation. Check the value persists before optional confirmation
        // (which may close a custom extraction window).
        target.wait_for(path, || {
            ensure!(target.owns(edit), "目标路径输入框已关闭");
            Ok(text(edit).is_some_and(|s| same_directory(&s, path)))
        })?;
        if confirm {
            target.enter(edit)?;
        }
        return Ok(());
    }
    if mode == 5 || path.ends_with(['\\', '/']) || path.contains("://") {
        submit_filename(target, controls.file, path, path)
    } else {
        submit_filename(target, controls.file, &format!("{path}\\"), path)
    }
}

fn protected(dialog: &Window, target: Target, controls: &Controls, cfg: &Config) -> bool {
    let hwnd = target.hwnd;
    let ok = unsafe { GetDlgItem(hwnd, IDOK) };
    let accept = if target.owns(ok) { text(ok) } else { None };
    // IFileDialog in FOS_PICKFOLDERS mode has a direct edt1 rather than a
    // filename combo. It accepts the directory on Enter even when titled "Open".
    let folder = !controls.breadcrumb.is_null()
        && !controls.file.is_null()
        && unsafe { GetParent(controls.file) == hwnd && GetDlgCtrlID(controls.file) == 0x480 };
    cfg.on("防止误发送文件夹", true)
        && (folder || send_picker(&dialog.exe, &dialog.title, accept.as_deref().unwrap_or("")))
}

fn describe(window: &Window, cfg: &Config) -> String {
    let Some(target) = Target::new(window.hwnd).filter(|t| t.pid == window.pid) else {
        return "目标窗口已关闭".into();
    };
    let mode = window.jump_mode(cfg);
    let configured = crate::target::JUMP_MODES[mode as usize - 1];
    let details = if swing::candidate(window) {
        swing::inspect(target, window)
            .map_or(
                "识别类型：Java AWT 对话框\n可用方式：未识别到匹配的 Swing 文件选择器布局",
                |s| s.description(),
            )
            .to_owned()
    } else if qt::window_class(&window.class) || (mode == 6 && window.class != "#32770") {
        if automation::wps_exe(&window.exe) && automation::wps_dialog(target).is_some() {
            "识别类型：WPS 自绘文件对话框\n可用方式：WPS 专用导航（面包屑或完整地址验证）".into()
        } else if let Some(qt) = qt::inspect(target, mode == 6) {
            qt.describe(window)
        } else {
            "识别类型：未识别为 Qt 文件选择器\n可用方式：无；UIA 不可访问或缺少文件视图及目录定位控件".into()
        }
    } else {
        let c = Controls::inspect(target);
        let guarded = protected(window, target, &c, cfg);
        let mut supported = Vec::new();
        if !c.breadcrumb.is_null() {
            supported.push("地址栏");
        }
        if !c.tree.is_null() {
            supported.push(if guarded {
                "目录树（不确认）"
            } else {
                "目录树"
            });
        }
        if !guarded && !c.file.is_null() {
            if c.standard() && !c.browse {
                supported.push("文件名输入框");
            } else if c.browse || automation::destination_edit(c.file) {
                supported.push("目标路径输入框");
            }
        }
        let kind = if c.browse {
            "Windows 文件夹选择器"
        } else if c.standard() {
            "Windows 文件对话框"
        } else {
            "非标准窗口"
        };
        format!(
            "识别类型：{kind}\n可用方式：{}",
            if supported.is_empty() {
                "未发现可安全操作的导航控件".to_owned()
            } else {
                supported.join("、")
            }
        )
    };
    format!(
        "配置方式：{configured}\n{details}\n自动动作：{}",
        if window.auto_blocked(cfg) {
            "已由窗口规则或进程设置屏蔽"
        } else {
            "未屏蔽"
        }
    )
}

pub fn resolution_failed(window: &Window, error: &anyhow::Error) {
    diagnostics::record(window, "未执行（目录检查失败）", Some(&error.to_string()));
}

pub fn jump(dialog: &Window, path: &str, cfg: &Config) -> Result<()> {
    let mut method = "未执行";
    let result = execute(dialog, path, cfg, &mut method);
    diagnostics::record(
        dialog,
        method,
        result.as_ref().err().map(|e| format!("{e:#}")).as_deref(),
    );
    result
}

fn execute(dialog: &Window, path: &str, cfg: &Config, method: &mut &'static str) -> Result<()> {
    let hwnd = dialog.hwnd;
    ensure!(!path.is_empty() && !path.contains('\0'), "目标路径无效");
    let target = Target::new(hwnd)
        .filter(|t| t.pid == dialog.pid)
        .context("目标窗口已关闭")?;
    let mode = dialog.jump_mode(cfg);
    let mut buffer = [0; 128];
    let class = class_name(hwnd, &mut buffer);
    if class == "SunAwtDialog" || swing::candidate(dialog) {
        ensure!(class == dialog.class, "Java 目标窗口已改变");
        let chooser = swing::inspect(target, dialog)
            .context("未识别到可操作的 Java Swing 文件选择器，未提交选择")?;
        return chooser.jump(path, method);
    }
    if qt::window_class(class) || (mode == 6 && class != "#32770") {
        if let Some(wps) = automation::wps_dialog(target) {
            *method = "WPS · 专用导航";
            return wps.jump(path);
        }
        let qt =
            qt::inspect(target, mode == 6).context("未识别到可操作的 Qt 文件选择器，未提交选择")?;
        return qt.jump(dialog, path, method);
    }
    target.activate()?;
    let controls = Controls::inspect(target);
    let protected = protected(dialog, target, &controls, cfg);
    // A Qt application can also request a native Windows picker.
    let mode = if mode == 6 {
        crate::target::JumpRule::global_mode(cfg)
    } else {
        mode
    };
    navigate(target, &controls, path, mode, protected, method)?;
    if cfg.on("自动按修改时间排序", false) && !controls.shell.is_null() && target.active()
    {
        let direction = cfg.get("修改时间排序方向", "降序");
        sort::by_modified(
            target,
            direction == "升序" || direction.eq_ignore_ascii_case("ascending"),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell_controls() -> Controls {
        let handle = std::ptr::dangling_mut();
        Controls {
            direct_ui: true,
            toolbar: handle,
            file: handle,
            breadcrumb: handle,
            tree: handle,
            ..Controls::default()
        }
    }

    #[test]
    fn messengers_use_the_configured_tree_method_without_submitting() {
        let controls = shell_controls();
        let cfg = Config::from_text("[基础配置]\n跳转方式=3\n[独立跳转规则]\n开启 | 4 | 进程=WeChat.exe\n开启 | 1 | 进程=QQ.exe | 标题=另存为");
        for exe in ["QQ.exe", "QQNT.exe", "WeChat.exe", "Weixin.exe", "TIM.exe"] {
            let mut t = crate::target::Target {
                hwnd: std::ptr::null_mut(),
                pid: 1,
                exe: exe.into(),
                class: "#32770".into(),
                title: "打开".into(),
            };
            assert!(send_picker(exe, &t.title, "打开"));
            assert_eq!(
                controls.route(t.jump_mode(&cfg), true),
                Route::Tree { confirm: false }
            );
            if exe == "QQ.exe" {
                t.title = "另存为".into();
                assert_eq!(controls.route(t.jump_mode(&cfg), true), Route::Address);
            }
        }
    }

    #[test]
    fn incompatible_controls_never_enable_protected_filename_submission() {
        let mut c = shell_controls();
        assert_eq!(c.route(3, false), Route::Tree { confirm: true });
        assert_eq!(c.route(4, false), Route::Tree { confirm: true });
        assert_eq!(c.route(5, false), Route::Field);
        assert_eq!(c.route(5, true), Route::Address);
        assert_eq!(c.route(1, true), Route::Address);
        assert_eq!(c.route(2, true), Route::Address);
        c.tree = std::ptr::null_mut();
        assert_eq!(c.route(3, true), Route::Address);
        assert_eq!(c.route(4, false), Route::Address);
        c.breadcrumb = std::ptr::null_mut();
        for mode in 1..=5 {
            assert_eq!(c.route(mode, true), Route::Blocked);
        }
        c.tree = std::ptr::dangling_mut();
        c.direct_ui = false;
        assert_eq!(c.route(4, false), Route::Tree { confirm: false });
        for mode in 1..=5 {
            assert_eq!(c.route(mode, true), Route::Tree { confirm: false });
        }
    }

    #[test]
    fn wechat_file_picker_never_uses_the_filename_when_address_focus_is_unavailable() {
        let cfg = Config::from_text("[基础配置]\n跳转方式=1");
        for exe in ["Weixin.exe", "WeChat.exe"] {
            let picker = Window {
                hwnd: std::ptr::null_mut(),
                pid: 1,
                exe: exe.into(),
                class: "#32770".into(),
                title: "选择文件".into(),
            };
            let guarded = send_picker(&picker.exe, &picker.title, "打开(&O)");
            let mut controls = shell_controls();
            assert_eq!(
                controls.route(picker.jump_mode(&cfg), guarded),
                Route::Address
            );
            controls.breadcrumb = std::ptr::null_mut();
            assert_eq!(controls.route(1, guarded), Route::Tree { confirm: false });
            controls.tree = std::ptr::null_mut();
            assert_eq!(controls.route(1, guarded), Route::Blocked);
        }
    }

    #[test]
    fn address_input_waits_for_the_picker_to_own_keyboard_focus() {
        let picker = std::ptr::dangling_mut();
        let mut gui = GUITHREADINFO {
            hwndActive: picker,
            ..Default::default()
        };
        assert!(!input_ready(picker, &gui));
        gui.hwndFocus = picker;
        for state in [
            GUI_INMENUMODE,
            GUI_POPUPMENUMODE,
            GUI_SYSTEMMENUMODE,
            GUI_INMOVESIZE,
        ] {
            gui.flags = state | GUI_CARETBLINKING;
            assert!(!input_ready(picker, &gui));
        }
        gui.flags = GUI_CARETBLINKING;
        assert!(input_ready(picker, &gui));
        gui.hwndActive = std::ptr::null_mut();
        assert!(!input_ready(picker, &gui));
    }

    #[test]
    fn picker_protection_covers_generic_titles_and_custom_action_labels() {
        assert!(send_picker("QQ.exe", "打开", "打开(&O)"));
        assert!(send_picker("qqnt.EXE", "Open", "Open"));
        assert!(send_picker("other.exe", "发送文件夹", "确定"));
        assert!(send_picker("other.exe", "打开", "发送(&S)"));
        assert!(send_picker("other.exe", "Open", "&Attach"));
        assert!(send_picker("other.exe", "Select Folder", "OK"));
        assert!(!send_picker("editor.exe", "Save As", "Save"));
        assert!(!send_picker("editor.exe", "Sender notes", "Open"));
    }

    #[test]
    fn localized_address_is_an_absolute_location_not_a_leaf_or_prefix() {
        for label in [
            r"地址: C:\工作\项目",
            r"地址： C:\工作\项目",
            r"Address: C:\工作\项目",
        ] {
            let path = absolute_path(label).unwrap();
            assert!(same_directory(&path, "c:/工作/项目/"));
            assert!(!same_directory(&path, r"C:\工作"));
            assert!(!same_directory(&path, r"D:\工作\项目"));
        }
        assert!(absolute_path("地址: 此电脑").is_none());
        assert!(absolute_path("地址: 项目").is_none());
        assert!(absolute_path("地址区段工具栏").is_none());
        assert!(!same_directory("C:", r"C:\"));
        assert!(same_directory(
            r"\\Server\Share\目录",
            r"\\server\share\目录\"
        ));
        assert!(!same_directory(
            r"\\Server\Share\目录",
            r"\\other\Share\目录"
        ));
        assert!(!same_directory("ftp://server/Dir", "ftp://server/dir"));
    }

    #[test]
    fn restore_only_consumed_or_injected_filename() {
        let input = r"D:\目标\";
        assert!(needs_restore("保存.txt", input, input).unwrap());
        assert!(needs_restore("保存.txt", input, "").unwrap());
        assert!(!needs_restore("保存.txt", input, "保存.txt").unwrap());
        assert!(needs_restore("保存.txt", input, "用户修改.txt").is_err());
        assert!(needs_restore("", input, r"D:\另一个目录\").is_err());
    }
}
