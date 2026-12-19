use crate::{config::Config, wide};
use anyhow::{bail, ensure, Context, Result};
use std::{path::Path, thread::sleep, time::Duration};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::{
        Input::KeyboardAndMouse::{
            IsWindowEnabled, MapVirtualKeyW, MAPVK_VK_TO_VSC, VK_F4, VK_RETURN,
        },
        WindowsAndMessaging::*,
    },
};

mod automation;
mod sort;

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
        ensure!(self.owns(edit), "输入框已关闭");
        let buf = wide(value);
        ensure!(
            send(edit, WM_SETTEXT, 0, buf.as_ptr() as isize) == Some(1)
                && text(edit).as_deref() == Some(value),
            "无法写入目标输入框，请检查程序权限"
        );
        Ok(())
    }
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
    rebar: HWND,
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
                "ReBarWindow32" => controls.rebar = hwnd,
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
                "Breadcrumb Parent" | "Address Band Root" | "msctls_progress32"
                | "ReBarWindow32" => {
                    self.address = hwnd;
                    return;
                }
                "SearchBox" | "SearchEditBoxWrapperClass" | "SHELLDLL_DefView" => return,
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
                && (!self.toolbar.is_null() || (!self.shell.is_null() && self.header)))
    }

    fn directory(&self, target: Target) -> Option<String> {
        let bars = [self.breadcrumb, self.address, self.toolbar];
        for (index, &control) in bars.iter().enumerate() {
            if !control.is_null() && !bars[..index].contains(&control) && target.owns(control) {
                if let Some(path) = text(control).and_then(|s| absolute_path(&s)) {
                    return Some(path);
                }
            }
        }
        if !self.file.is_null() && (self.browse || !self.standard()) && target.owns(self.file) {
            if let Some(path) = text(self.file).and_then(|s| absolute_path(&s)) {
                return Some(path);
            }
        }
        if !self.tree.is_null() && target.owns(self.tree) {
            return automation::tree_directory(self.tree);
        }
        None
    }
}

fn absolute_path(label: &str) -> Option<String> {
    let label = label.trim();
    let path = if Path::new(label).is_absolute() {
        label
    } else {
        label.split_once([':', '：'])?.1.trim_start()
    };
    Path::new(path).is_absolute().then(|| path.to_owned())
}

pub fn detect(hwnd: HWND, exe: &str, class: &str) -> bool {
    let Some(target) = Target::new(hwnd) else {
        return false;
    };
    match class {
        "#32770" => Controls::inspect(target).standard(),
        "Qt5QWindowIcon" if automation::wps_exe(exe) => automation::wps_dialog(target).is_some(),
        _ => false,
    }
}

pub fn current(hwnd: HWND) -> Option<String> {
    let target = Target::new(hwnd)?;
    if class_name(hwnd, &mut [0; 128]) == "Qt5QWindowIcon" {
        if let Some(dialog) = automation::wps_dialog(target) {
            return dialog.directory();
        }
    }
    Controls::inspect(target).directory(target)
}

// F4 is handled by the shell's address band. Unlike Ctrl+L via SendInput this
// cannot leak a shortcut into another application if the foreground changes.
fn address_edit(target: Target, controls: &Controls) -> Option<HWND> {
    if !controls.address.is_null() && target.focused() == Some(controls.address) {
        return Some(controls.address);
    }
    if controls.breadcrumb.is_null() || !target.active() {
        return None;
    }
    let bar = if controls.rebar.is_null() {
        controls.breadcrumb
    } else {
        controls.rebar
    };
    if !target.owns(bar) {
        return None;
    }
    post_key(bar, VK_F4).ok()?;
    for _ in 0..15 {
        sleep(Duration::from_millis(10));
        if !target.active() {
            break;
        }
        if let Some(edit) = target.focused() {
            if edit != controls.file
                && class_name(edit, &mut [0; 128]) == "Edit"
                && Controls::inspect(target).address == edit
            {
                return Some(edit);
            }
        }
    }
    None
}

fn submit_edit(target: Target, edit: HWND, path: &str, restore: bool) -> Result<()> {
    ensure!(!edit.is_null(), "未找到文件名输入框");
    target.focus(edit)?;
    let old = text(edit).context("无法读取原有文件名")?;
    let result = target.write(edit, path).and_then(|_| target.enter(edit));
    if result.is_ok() {
        // The dialog consumes Enter asynchronously and may replace the edit's
        // contents while rebuilding its view. Do not restore before that point.
        for _ in 0..15 {
            sleep(Duration::from_millis(20));
            if !target.owns(edit) || text(edit).as_deref() != Some(path) {
                break;
            }
        }
    }
    if (restore || result.is_err())
        && target.owns(edit)
        && text(edit).as_deref() != Some(old.as_str())
    {
        target.write(edit, &old).context("还原文件名失败")?;
    }
    result
}

fn navigate(target: Target, controls: &Controls, path: &str, mode: i32) -> Result<()> {
    let standard = controls.standard();
    let tree_first = match mode {
        2 => controls.browse || controls.file.is_null(),
        3 | 4 => true,
        5 => false,
        _ => controls.browse || !standard,
    };
    if tree_first && !controls.tree.is_null() {
        let confirm = mode == 3 || (mode == 4 && standard);
        let result = automation::select_tree(target, controls.tree, path, confirm);
        // Some custom extraction windows expose a private tree without UIA
        // items. Only fall back to a field already displaying a destination.
        if result.is_ok()
            || standard
            || confirm
            || controls.file.is_null()
            || !target.owns(controls.file)
            || text(controls.file)
                .and_then(|s| absolute_path(&s))
                .is_none()
        {
            return result;
        }
    }
    if !standard || controls.browse {
        // A custom extraction dialog normally displays the destination itself,
        // not a filename. Changing this field must not start extraction.
        ensure!(!controls.file.is_null(), "未找到可操作的目录树或路径输入框");
        if mode == 3 || mode == 5 || (mode == 4 && standard) {
            return submit_edit(target, controls.file, path, mode == 5 && !controls.browse);
        }
        target.focus(controls.file)?;
        return target.write(controls.file, path);
    }
    // F4 can open an address-history popup which steals focus. Use that strategy
    // only when explicitly selected; the normal route restores the filename.
    if mode == 2 && controls.modern() {
        if let Some(edit) = address_edit(target, controls) {
            match submit_edit(target, edit, path, false) {
                Ok(()) => {
                    if target.active() && target.owns(controls.file) {
                        let _ = target.focus(controls.file);
                    }
                    return Ok(());
                }
                Err(e) if !target.active() => return Err(e),
                // No Enter was posted. The address dropdown may have moved focus;
                // navigate via the filename field of this same dialog instead.
                Err(_) => {}
            }
        }
    }
    if mode == 5 || path.ends_with('\\') {
        submit_edit(target, controls.file, path, true)
    } else {
        submit_edit(target, controls.file, &format!("{path}\\"), true)
    }
}

pub fn jump(hwnd: HWND, path: &str, cfg: &Config) -> Result<()> {
    ensure!(!path.is_empty() && !path.contains('\0'), "目标路径无效");
    let target = Target::new(hwnd).context("目标窗口已关闭")?;
    if class_name(hwnd, &mut [0; 128]) == "Qt5QWindowIcon" {
        if let Some(dialog) = automation::wps_dialog(target) {
            return dialog.jump(path);
        }
    }
    target.activate()?;
    let controls = Controls::inspect(target);
    navigate(target, &controls, path, cfg.num("跳转方式", 1))?;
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
