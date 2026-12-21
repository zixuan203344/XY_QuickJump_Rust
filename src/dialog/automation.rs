use super::{
    absolute_path, address_value, class_name, needs_restore, same_directory, send, Controls, Target,
};
use crate::wide;
use anyhow::{bail, ensure, Context, Result};
use std::{
    path::{Path, PathBuf},
    thread::sleep,
    time::{Duration, Instant},
};
use windows::{
    core::{BSTR, PCWSTR},
    Win32::{
        Foundation::HWND as ComHwnd,
        System::{
            Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER},
            Variant::VARIANT,
        },
        UI::{
            Accessibility::*,
            Shell::{
                FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music,
                FOLDERID_OneDrive, FOLDERID_Pictures, FOLDERID_Profile, FOLDERID_Videos,
                IShellItem, SHCreateItemFromParsingName, SHGetKnownFolderItem,
                SHGetKnownFolderPath, KF_FLAG_DONT_VERIFY, SIGDN, SIGDN_FILESYSPATH,
                SIGDN_NORMALDISPLAY,
            },
        },
    },
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND},
    System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    },
    UI::{
        Controls::TVS_CHECKBOXES,
        Input::KeyboardAndMouse::{MapVirtualKeyW, MAPVK_VK_TO_VSC, VK_SPACE},
        WindowsAndMessaging::{
            GetParent, GetWindow, GetWindowLongW, CB_GETCOUNT, CB_GETCURSEL, GWL_STYLE, GW_OWNER,
            WM_KEYDOWN, WM_KEYUP,
        },
    },
};

pub(super) mod qt;
mod wps;

type Element = IUIAutomationElement;

fn automation() -> windows::core::Result<IUIAutomation2> {
    unsafe {
        let ui: IUIAutomation2 = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        ui.SetConnectionTimeout(800)?;
        ui.SetTransactionTimeout(800)?;
        Ok(ui)
    }
}

pub(super) fn wps_exe(exe: &str) -> bool {
    let name = exe.rsplit(['\\', '/']).next().unwrap_or(exe);
    ["wps.exe", "et.exe", "wpp.exe", "wpspdf.exe"]
        .iter()
        .any(|s| name.eq_ignore_ascii_case(s))
}

fn wps_process(pid: u32) -> bool {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let read =
            QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
        CloseHandle(handle);
        read != 0 && wps_exe(&String::from_utf16_lossy(&buf[..len as usize]))
    }
}

pub(super) struct WpsDialog {
    ui: IUIAutomation2,
    target: Target,
    root: Element,
}

pub(super) fn wps_dialog(target: Target) -> Option<WpsDialog> {
    if !wps_process(target.pid) {
        return None;
    }
    let ui = automation().ok()?;
    unsafe {
        let owner = GetWindow(target.hwnd, GW_OWNER);
        let parent = GetParent(target.hwnd);
        for (index, hwnd) in [target.hwnd, owner, parent].into_iter().enumerate() {
            if hwnd.is_null() || (index == 2 && owner == parent) {
                continue;
            }
            let Some(candidate) = Target::new(hwnd) else {
                continue;
            };
            if candidate.pid != target.pid && !wps_process(candidate.pid) {
                continue;
            }
            let Ok(root) = ui.ElementFromHandle(ComHwnd(hwnd)) else {
                continue;
            };
            if root
                .CurrentClassName()
                .is_ok_and(|name| name == "KcfdFileDialog")
            {
                return Some(WpsDialog {
                    ui,
                    target: candidate,
                    root,
                });
            }
        }
    }
    None
}

impl WpsDialog {
    fn editor(&self) -> Option<(Element, IUIAutomationValuePattern)> {
        unsafe {
            let filter = self
                .ui
                .CreatePropertyCondition(
                    UIA_ClassNamePropertyId,
                    &VARIANT::from("KcfdFilterWidget"),
                )
                .ok()?;
            let widget = self.root.FindFirst(TreeScope_Descendants, &filter).ok()?;
            for (property, value) in [
                (UIA_ClassNamePropertyId, VARIANT::from("QLineEdit")),
                (UIA_ClassNamePropertyId, VARIANT::from("kd::KDTextField")),
                (
                    UIA_ControlTypePropertyId,
                    VARIANT::from(UIA_EditControlTypeId.0),
                ),
            ] {
                let condition = self.ui.CreatePropertyCondition(property, &value).ok()?;
                let Ok(edit) = widget.FindFirst(TreeScope_Descendants, &condition) else {
                    continue;
                };
                if !edit.CurrentIsEnabled().is_ok_and(|v| v.as_bool()) {
                    continue;
                }
                let Ok(pattern) =
                    edit.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                else {
                    continue;
                };
                if pattern.CurrentIsReadOnly().is_ok_and(|v| !v.as_bool()) {
                    return Some((edit, pattern));
                }
            }
        }
        None
    }

    // Qt can expose the same filename through a QLineEdit, its ComboBox and
    // several wrappers. Exclude the entire filter widget, even while the
    // filename editor is being replaced. An unrelated search edit isn't proof.
    fn is_address(&self, element: &Element) -> Option<bool> {
        unsafe {
            let walker = self.ui.RawViewWalker().ok()?;
            let mut node = element.clone();
            let mut address = node.CurrentControlType().ok()? == UIA_ToolBarControlTypeId;
            for _ in 0..24 {
                if self.ui.CompareElements(&node, &self.root).ok()?.as_bool() {
                    return Some(address);
                }
                let class = node.CurrentClassName().ok()?.to_string();
                if class == "KcfdFilterWidget" {
                    return Some(false);
                }
                let class = class.to_ascii_lowercase();
                address |= ["address", "breadcrumb", "location", "path"]
                    .iter()
                    .any(|part| class.contains(part));
                node = walker.GetParentElement(&node).ok()?;
            }
        }
        None
    }

    fn legacy_directory(&self) -> Option<String> {
        unsafe {
            let by_type = |id: UIA_CONTROLTYPE_ID| {
                self.ui
                    .CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(id.0))
            };
            let filter = self
                .ui
                .CreateOrCondition(
                    &by_type(UIA_ToolBarControlTypeId).ok()?,
                    &self
                        .ui
                        .CreateOrCondition(
                            &by_type(UIA_EditControlTypeId).ok()?,
                            &by_type(UIA_ComboBoxControlTypeId).ok()?,
                        )
                        .ok()?,
                )
                .ok()?;
            let items = self.root.FindAll(TreeScope_Descendants, &filter).ok()?;
            let deadline = Instant::now() + Duration::from_millis(800);
            for index in 0..items.Length().ok()?.min(32) {
                if Instant::now() >= deadline {
                    break;
                }
                let Ok(item) = items.GetElement(index) else {
                    continue;
                };
                if !item.CurrentIsOffscreen().is_ok_and(|v| !v.as_bool()) {
                    continue;
                }
                if let Some(path) = element_directory(&item) {
                    if self.is_address(&item) == Some(true) {
                        return Some(path);
                    }
                }
            }
        }
        None
    }

    pub(super) fn jump(&self, path: &str) -> Result<()> {
        self.target.activate()?;
        if self.directory().is_some_and(|s| same_directory(&s, path)) {
            ensure!(self.target.active(), "WPS 对话框已失去焦点");
            return Ok(());
        }
        let start = Instant::now();
        let (editor, value) = loop {
            if let Some(pair) = self.editor() {
                break pair;
            }
            ensure!(
                self.target.active() && start.elapsed() < Duration::from_millis(500),
                "未找到 WPS 文件名输入框"
            );
            sleep(Duration::from_millis(50));
        };
        unsafe {
            ensure!(self.target.active(), "WPS 对话框已失去焦点");
            editor.SetFocus()?;
            let old = value.CurrentValue().context("读取 WPS 文件名失败")?;
            let selected = BSTR::from(path);
            let submitted = (|| -> Result<()> {
                ensure!(
                    editor.CurrentHasKeyboardFocus()?.as_bool() && self.target.active(),
                    "无法聚焦 WPS 文件名输入框"
                );
                value.SetValue(&selected)?;
                ensure!(value.CurrentValue()? == selected, "WPS 路径写入失败");
                ensure!(
                    editor.CurrentHasKeyboardFocus()?.as_bool(),
                    "WPS 输入框已失去焦点"
                );
                let hwnd = self.target.focused().context("WPS 对话框已失去焦点")?;
                self.target.enter(hwnd)?;
                self.wait_for_directory(path)
            })();

            // WPS may replace the editor asynchronously; never use the old
            // ValuePattern for rollback or assume a closed window means success.
            let deadline = Instant::now() + Duration::from_millis(800);
            while self.target.active() {
                if let Some((_, current)) = self.editor() {
                    if let Ok(text) = current.CurrentValue() {
                        if text != old
                            && (text == selected
                                || text.is_empty()
                                || needs_restore(&old.to_string(), path, &text.to_string())?)
                        {
                            ensure!(self.target.active(), "WPS 对话框已失去焦点");
                            current.SetValue(&old).context("还原 WPS 文件名失败")?;
                            ensure!(current.CurrentValue()? == old, "还原 WPS 文件名失败");
                        }
                        ensure!(self.target.active(), "WPS 对话框已失去焦点");
                        return submitted.context("WPS 跳转失败");
                    }
                }
                if Instant::now() >= deadline {
                    break;
                }
                sleep(Duration::from_millis(50));
            }
            submitted?;
            bail!("无法重新定位 WPS 文件名输入框，未能还原文件名")
        }
    }
}

fn shell_name(item: &IShellItem, kind: SIGDN) -> Option<String> {
    unsafe {
        let value = item.GetDisplayName(kind).ok()?;
        let name = value.to_string().ok();
        CoTaskMemFree(Some(value.0.cast()));
        name
    }
}

fn element_directory(element: &Element) -> Option<String> {
    unsafe {
        if let Ok(value) = element
            .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            .and_then(|p| p.CurrentValue())
        {
            if let Some(path) = absolute_path(&value.to_string()) {
                return Some(path);
            }
        }
        for label in [element.CurrentName(), element.CurrentHelpText()]
            .into_iter()
            .flatten()
        {
            if let Some(path) = absolute_path(&label.to_string()) {
                return Some(path);
            }
        }
    }
    None
}

pub(super) fn destination_edit(hwnd: HWND) -> bool {
    let Ok(ui) = automation() else { return false };
    unsafe {
        let Ok(name) = ui
            .ElementFromHandle(ComHwnd(hwnd))
            .and_then(|e| e.CurrentName())
        else {
            return false;
        };
        let name = name.to_string().to_ascii_lowercase();
        [
            "目标目录",
            "目标路径",
            "目标文件夹",
            "解压到",
            "destination",
            "extract to",
            "output folder",
        ]
        .iter()
        .any(|part| name.contains(part))
    }
}

// A bare leaf name isn't a path. Resolve only localized known-folder names
// from the shell's address toolbar, using the actual (possibly redirected)
// path, not a guessed suffix under the current user profile.
fn known_directory(label: &str) -> Option<String> {
    let label = address_value(label);
    if label.is_empty() || label.contains(['\\', '/', ':']) {
        return None;
    }
    for id in [
        FOLDERID_Desktop,
        FOLDERID_Documents,
        FOLDERID_Downloads,
        FOLDERID_Pictures,
        FOLDERID_Music,
        FOLDERID_Videos,
        FOLDERID_OneDrive,
        FOLDERID_Profile,
    ] {
        unsafe {
            let Ok(item) = SHGetKnownFolderItem::<IShellItem>(&id, KF_FLAG_DONT_VERIFY, None)
            else {
                continue;
            };
            if shell_name(&item, SIGDN_NORMALDISPLAY).as_deref() == Some(label) {
                let path = SHGetKnownFolderPath(&id, KF_FLAG_DONT_VERIFY, None).ok()?;
                let result = path.to_string().ok();
                CoTaskMemFree(Some(path.0.cast()));
                return result;
            }
        }
    }
    None
}

pub(super) fn toolbar_directory(hwnd: HWND, label: Option<&str>) -> Option<String> {
    if let Some(path) = label.and_then(known_directory) {
        return Some(path);
    }
    let ui = automation().ok()?;
    unsafe {
        let bar = ui.ElementFromHandle(ComHwnd(hwnd)).ok()?;
        if let Some(path) = element_directory(&bar) {
            return Some(path);
        }
        let name = bar.CurrentName().ok()?.to_string();
        if Some(name.as_str()) != label {
            return known_directory(&name);
        }
    }
    None
}

// The legacy "Look in" combo exposes the chain from the drive through the
// selected item in list order. Read only its selected branch, never MRU entries
// of a filename or address combo. Cache item names to avoid one RPC per item.
pub(super) fn combo_directory(hwnd: HWND) -> Option<String> {
    let index = send(hwnd, CB_GETCURSEL, 0, 0)?;
    let count = send(hwnd, CB_GETCOUNT, 0, 0)?;
    if index >= count || count > 512 {
        return None;
    }
    let ui = automation().ok()?;
    unsafe {
        let combo = ui.ElementFromHandle(ComHwnd(hwnd)).ok()?;
        if let Some(path) = element_directory(&combo) {
            return Some(path);
        }
        let condition = ui
            .CreatePropertyCondition(
                UIA_ControlTypePropertyId,
                &VARIANT::from(UIA_ListItemControlTypeId.0),
            )
            .ok()?;
        let cache = ui.CreateCacheRequest().ok()?;
        cache.AddProperty(UIA_NamePropertyId).ok()?;
        let items = combo
            .FindAllBuildCache(TreeScope_Descendants, &condition, &cache)
            .ok()?;
        if items.Length().ok()? as usize != count || send(hwnd, CB_GETCURSEL, 0, 0)? != index {
            return None;
        }
        let mut parts = Vec::new();
        for i in (0..=index as i32).rev() {
            let name = items.GetElement(i).ok()?.CachedName().ok()?.to_string();
            if let Some(root) = absolute_path(&name)
                .or_else(|| drive_letter(&name).map(|d| format!("{}:\\", d as char)))
            {
                let mut dir = PathBuf::from(root);
                dir.extend(parts.into_iter().rev());
                return dir.into_os_string().into_string().ok();
            }
            if name.is_empty()
                || name.contains(['\\', '/', ':'])
                || matches!(name.as_str(), "." | "..")
            {
                return None;
            }
            parts.push(name);
        }
    }
    None
}

// Shell names localize Desktop, This PC, volume labels and known folders. A
// third-party tree may show the actual on-disk component instead.
struct Level {
    display: String,
    component: Option<String>,
    drive: Option<u8>,
    virtual_parent: bool,
}

fn levels(path: &str) -> Result<Vec<Level>> {
    let mut item: IShellItem =
        unsafe { SHCreateItemFromParsingName(PCWSTR(wide(path).as_ptr()), None)? };
    let mut result = Vec::new();
    let mut above_root = false;
    loop {
        ensure!(result.len() < 256, "目录树层级过深");
        let display = shell_name(&item, SIGDN_NORMALDISPLAY).context("无法读取目录显示名")?;
        let fs = shell_name(&item, SIGDN_FILESYSPATH);
        let folder = fs.as_deref().map(Path::new);
        let component = folder
            .and_then(Path::file_name)
            .and_then(|s| s.to_str())
            .filter(|s| *s != display)
            .map(str::to_owned);
        let drive = fs
            .as_ref()
            .filter(|s| s.len() == 3 && s.as_bytes()[1] == b':')
            .map(|s| s.as_bytes()[0]);
        let virtual_parent = above_root || fs.is_none();
        above_root |= folder.is_some_and(|p| p.parent().is_none());
        result.push(Level {
            display,
            component,
            drive,
            virtual_parent,
        });
        let Ok(parent) = (unsafe { item.GetParent() }) else {
            break;
        };
        item = parent;
    }
    result.reverse();
    Ok(result)
}

fn drive_letter(name: &str) -> Option<u8> {
    let name = name.trim();
    let token = name
        .strip_suffix(')')
        .and_then(|s| s.rsplit_once('('))
        .map_or_else(|| name.trim_end_matches(['\\', '/']), |(_, token)| token);
    match token.as_bytes() {
        [drive, b':'] if drive.is_ascii_alphabetic() => Some(*drive),
        _ => None,
    }
}

fn child(
    ui: &IUIAutomation,
    parent: &Element,
    item_type: &IUIAutomationCondition,
    level: &Level,
) -> Result<Option<Element>> {
    unsafe {
        let name = |s: &str| {
            ui.CreatePropertyConditionEx(
                UIA_NamePropertyId,
                &VARIANT::from(s),
                PropertyConditionFlags_IgnoreCase,
            )
        };
        let mut matches = name(&level.display)?;
        if let Some(component) = &level.component {
            matches = ui.CreateOrCondition(&matches, &name(component)?)?;
        }
        let condition = ui.CreateAndCondition(item_type, &matches)?;
        if let Ok(found) = parent.FindFirst(TreeScope_Children, &condition) {
            return Ok(Some(found));
        }
        if let Some(letter) = level.drive {
            let cache = ui.CreateCacheRequest()?;
            cache.AddProperty(UIA_NamePropertyId)?;
            let siblings = parent.FindAllBuildCache(TreeScope_Children, item_type, &cache)?;
            for i in 0..siblings.Length()? {
                let entry = siblings.GetElement(i)?;
                if drive_letter(&entry.CachedName()?.to_string())
                    .is_some_and(|d| d.eq_ignore_ascii_case(&letter))
                {
                    return Ok(Some(entry));
                }
            }
        }
        Ok(None)
    }
}

pub(super) fn select_tree(
    target: Target,
    controls: &Controls,
    path: &str,
    confirm: bool,
) -> Result<()> {
    let hwnd = controls.tree;
    ensure!(target.owns(hwnd), "目标目录树已关闭");
    let ui = automation()?;
    let root = unsafe { ui.ElementFromHandle(ComHwnd(hwnd))? };
    select_node(&ui, root, target, hwnd, path, Some((controls, confirm)))
}

fn select_node(
    ui: &IUIAutomation,
    mut parent: Element,
    target: Target,
    hwnd: HWND,
    path: &str,
    native: Option<(&Controls, bool)>,
) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let levels = levels(path).context("无法读取目录层级")?;
    unsafe {
        let item_type = ui.CreatePropertyCondition(
            UIA_ControlTypePropertyId,
            &VARIANT::from(UIA_TreeItemControlTypeId.0),
        )?;
        for (index, level) in levels.iter().enumerate() {
            let last = index + 1 == levels.len();
            let start = Instant::now();
            let entry = loop {
                ensure!(target.active() && target.owns(hwnd), "目标目录树已失去焦点");
                ensure!(Instant::now() < deadline, "等待目录树展开超时");
                if let Some(found) = child(ui, &parent, &item_type, level)? {
                    break Some(found);
                }
                if level.virtual_parent && !last {
                    break None;
                }
                ensure!(
                    start.elapsed() < Duration::from_millis(300),
                    "目录树中未找到“{}”",
                    level.display
                );
                sleep(Duration::from_millis(20));
            };
            let Some(entry) = entry else { continue };
            if !last {
                if let Ok(expand) = entry.GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(
                    UIA_ExpandCollapsePatternId,
                ) {
                    if expand.CurrentExpandCollapseState()? == ExpandCollapseState_Collapsed {
                        ensure!(target.active() && target.owns(hwnd), "目标目录树已失去焦点");
                        expand.Expand()?;
                    }
                }
                parent = entry;
                continue;
            }
            let selection: IUIAutomationSelectionItemPattern =
                entry.GetCurrentPatternAs(UIA_SelectionItemPatternId)?;
            ensure!(target.active() && target.owns(hwnd), "目标目录树已失去焦点");
            if !selection.CurrentIsSelected()?.as_bool() {
                selection.Select().context("目录树选择失败")?;
            }
            target.wait_for(path, || {
                ensure!(target.owns(hwnd), "目标目录树已关闭");
                Ok(selection.CurrentIsSelected()?.as_bool())
            })?;
            if let Ok(scroll) =
                entry.GetCurrentPatternAs::<IUIAutomationScrollItemPattern>(UIA_ScrollItemPatternId)
            {
                if target.active() && target.owns(hwnd) {
                    let _ = scroll.ScrollIntoView();
                }
            }
            ensure!(
                selection.CurrentIsSelected()?.as_bool() && target.active() && target.owns(hwnd),
                "目录树未选中目标，已取消确认"
            );
            let Some((controls, confirm)) = native else {
                return Ok(());
            };
            if confirm {
                entry.SetFocus()?;
                ensure!(selection.CurrentIsSelected()?.as_bool(), "目录树选择已改变");
                target.enter(hwnd)?;
            } else if !controls.breadcrumb.is_null()
                && !controls.browse
                && class_name(hwnd, &mut [0; 128]) == "SysTreeView32"
                && GetWindowLongW(hwnd, GWL_STYLE) as u32 & TVS_CHECKBOXES == 0
                && !controls.at(target, path)
            {
                // In Explorer's navigation pane Select() can just highlight the
                // node. Space opens that node without invoking the default button.
                // Deliver it to the verified native tree, never the input queue.
                target.focus(hwnd)?;
                ensure!(
                    selection.CurrentIsSelected()?.as_bool()
                        && target.active()
                        && target.focused() == Some(hwnd),
                    "目录树选择或焦点已改变，已停止导航"
                );
                let flags = 1 | ((MapVirtualKeyW(VK_SPACE as u32, MAPVK_VK_TO_VSC) as isize) << 16);
                send(hwnd, WM_KEYDOWN, VK_SPACE as usize, flags).context("目录树未响应")?;
                if target.owns(hwnd) {
                    send(hwnd, WM_KEYUP, VK_SPACE as usize, flags | 0xc0000000);
                }
            }
            return Ok(());
        }
    }
    bail!("目录树未定位到目标：{path}")
}

pub(super) fn tree_directory(hwnd: HWND) -> Option<String> {
    let ui = automation().ok()?;
    unsafe {
        let tree = ui.ElementFromHandle(ComHwnd(hwnd)).ok()?;
        let pattern: IUIAutomationSelectionPattern =
            tree.GetCurrentPatternAs(UIA_SelectionPatternId).ok()?;
        let mut selected = pattern.GetCurrentSelection().ok()?.GetElement(0).ok()?;
        let walker = ui.ControlViewWalker().ok()?;
        let mut parts = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(1);
        while parts.len() < 256
            && Instant::now() < deadline
            && selected.CurrentControlType().ok()? == UIA_TreeItemControlTypeId
        {
            let label = selected.CurrentName().ok()?.to_string();
            let root = absolute_path(&label)
                .or_else(|| drive_letter(&label).map(|drive| format!("{}:\\", drive as char)));
            if let Some(root) = root {
                let mut dir = PathBuf::from(root);
                dir.extend(parts.into_iter().rev());
                return dir.into_os_string().into_string().ok();
            }
            parts.push(label);
            selected = walker.GetParentElement(&selected).ok()?;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_drive_requires_a_root_not_a_descendant_or_name_prefix() {
        assert_eq!(drive_letter("本地磁盘 (C:)"), Some(b'C'));
        assert_eq!(drive_letter(r"D:\"), Some(b'D'));
        assert_eq!(drive_letter(r"C:\文件夹"), None);
        assert_eq!(drive_letter("备份 (C:) 旧"), None);
        assert_eq!(drive_letter("C:relative"), None);
    }
}
