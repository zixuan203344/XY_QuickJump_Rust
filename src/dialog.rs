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
        ensure!(
            self.active()
                && self.owns(edit)
                && unsafe { IsWindowEnabled(edit) != 0 && IsWindowVisible(edit) != 0 },
            "目标输入框已关闭或对话框失去焦点"
        );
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

fn submit_edit(target: Target, edit: HWND, input: &str, path: &str, filename: bool) -> Result<()> {
    ensure!(!edit.is_null(), "未找到目标输入框");
    target.focus(edit)?;
    let old = text(edit).context("无法读取原有输入内容")?;
    ensure!(target.focused() == Some(edit), "目标输入框已失去焦点");
    let result = (|| {
        target.write(edit, input)?;
        target.enter(edit)?;
        target.wait_for(path, || {
            let controls = Controls::inspect(target);
            if filename && target.owns(edit) {
                if let Some(value) = text(edit) {
                    needs_restore(&old, input, &value)?;
                }
            }
            Ok(controls.at(target, path))
        })
    })();

    if filename {
        // File dialogs may leave the injected path in place even after a
        // successful navigation. Do not refocus the edit to perform cleanup.
        if target.active() && target.owns(edit) {
            let value = text(edit).context("无法重新读取文件名")?;
            if needs_restore(&old, input, &value)? {
                target.write(edit, &old).context("还原文件名失败")?;
            }
        } else {
            result?;
            bail!("原文件名输入框不可用，无法还原文件名");
        }
    } else if result.is_err()
        && target.active()
        && target.focused() == Some(edit)
        && text(edit).as_deref() == Some(input)
    {
        target.write(edit, &old).context("还原地址栏失败")?;
    }
    result
}

fn navigate(target: Target, controls: &Controls, path: &str, mode: i32) -> Result<()> {
    let standard = controls.standard();
    let original_focus = target.focused();
    if standard && !controls.browse && controls.at(target, path) {
        ensure!(target.active(), "目标对话框已失去焦点");
        return Ok(());
    }
    ensure!(
        target.active() && target.focused() == original_focus,
        "目标控件已失去焦点"
    );
    let tree_first = match mode {
        2 => controls.browse || controls.file.is_null(),
        3 | 4 => true,
        5 => false,
        _ => controls.browse || !standard,
    };
    if tree_first && !controls.tree.is_null() {
        let confirm = mode == 3 || (mode == 4 && standard);
        let result = automation::select_tree(target, controls.tree, path, confirm);
        if result.is_ok() && standard && !controls.browse {
            return target.wait_for(path, || Ok(Controls::inspect(target).at(target, path)));
        }
        // Some custom extraction windows expose a private tree without UIA
        // items. Only fall back to a field already displaying a destination.
        if result.is_ok()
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
    if !standard || controls.browse {
        // A custom extraction dialog normally displays the destination itself,
        // not a filename. Changing this field must not start extraction.
        ensure!(!controls.file.is_null(), "未找到可操作的目录树或路径输入框");
        if mode == 5 && !controls.browse {
            return submit_edit(target, controls.file, path, path, true);
        }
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
    // F4 can open an address-history popup which steals focus. Use that strategy
    // only when explicitly selected; the normal route restores the filename.
    if mode == 2 && controls.modern() {
        let focus = target.focused();
        if let Some(edit) = address_edit(target, controls) {
            submit_edit(target, edit, path, path, false)?;
            if target.active() && target.focused() == Some(edit) && target.owns(controls.file) {
                let _ = target.focus(controls.file);
            }
            return Ok(());
        }
        ensure!(
            target.active() && target.focused() == focus,
            "地址栏未就绪或焦点已改变"
        );
    }
    if mode == 5 || path.ends_with(['\\', '/']) || path.contains("://") {
        submit_edit(target, controls.file, path, path, true)
    } else {
        submit_edit(target, controls.file, &format!("{path}\\"), path, true)
    }
}

/// Fill the dialog without submitting it or changing the clipboard.
pub fn fill(hwnd: HWND, path: &str) -> Result<()> {
    ensure!(!path.is_empty() && !path.contains('\0'), "目标路径无效");
    let target = Target::new(hwnd).context("目标窗口已关闭")?;
    if class_name(hwnd, &mut [0; 128]) == "Qt5QWindowIcon" {
        if let Some(dialog) = automation::wps_dialog(target) {
            return dialog.fill(path);
        }
    }
    target.activate()?;
    let controls = Controls::inspect(target);
    let edit = controls.file;
    ensure!(
        !edit.is_null() && target.owns(edit),
        "未找到可填写的文件名或路径输入框"
    );
    ensure!(
        controls.standard()
            || target.focused() == Some(edit)
            || class_name(edit, &mut [0; 128]) == "TDirectoryEdit"
            || text(edit).and_then(|s| absolute_path(&s)).is_some()
            || automation::destination_edit(edit),
        "请先选中目标路径输入框"
    );
    target.focus(edit)?;
    target.write(edit, path)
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

#[cfg(test)]
mod tests {
    use super::*;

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
