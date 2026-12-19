use super::{absolute_path, Target};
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
                IShellItem, SHCreateItemFromParsingName, SIGDN, SIGDN_FILESYSPATH,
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
    UI::WindowsAndMessaging::{GetParent, GetWindow, GW_OWNER},
};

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

    pub(super) fn directory(&self) -> Option<String> {
        let file = self.editor().map(|(edit, _)| edit);
        unsafe {
            for ty in [
                UIA_ToolBarControlTypeId,
                UIA_EditControlTypeId,
                UIA_ComboBoxControlTypeId,
            ] {
                let condition = self
                    .ui
                    .CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(ty.0))
                    .ok()?;
                let items = self.root.FindAll(TreeScope_Descendants, &condition).ok()?;
                for index in 0..items.Length().ok()? {
                    let item = items.GetElement(index).ok()?;
                    if file.as_ref().is_some_and(|edit| {
                        self.ui
                            .CompareElements(edit, &item)
                            .is_ok_and(|v| v.as_bool())
                    }) {
                        continue;
                    }
                    if let Ok(value) = item
                        .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                        .and_then(|p| p.CurrentValue())
                    {
                        if let Some(path) = absolute_path(&value.to_string()) {
                            return Some(path);
                        }
                    }
                    for label in [item.CurrentName(), item.CurrentHelpText()]
                        .into_iter()
                        .flatten()
                    {
                        if let Some(path) = absolute_path(&label.to_string()) {
                            return Some(path);
                        }
                    }
                }
            }
        }
        None
    }

    pub(super) fn jump(&self, path: &str) -> Result<()> {
        self.target.activate()?;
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
            let old = value.CurrentValue().context("读取 WPS 文件名失败")?;
            let selected = BSTR::from(path);
            let submitted = (|| -> Result<()> {
                ensure!(self.target.active(), "WPS 对话框已失去焦点");
                value.SetValue(&selected)?;
                ensure!(value.CurrentValue()? == selected, "WPS 路径写入失败");
                self.root.SetFocus()?;
                editor.SetFocus()?;
                ensure!(
                    editor.CurrentHasKeyboardFocus()?.as_bool(),
                    "无法聚焦 WPS 文件名输入框"
                );
                let hwnd = self.target.focused().context("WPS 对话框已失去焦点")?;
                self.target.enter(hwnd)
            })();
            if let Err(err) = submitted {
                if self.target.owns(self.target.hwnd)
                    && value.CurrentValue().is_ok_and(|v| v == selected)
                {
                    value.SetValue(&old).context("还原 WPS 文件名失败")?;
                }
                return Err(err).context("WPS 跳转失败");
            }
            // WPS replaces the editor as it navigates; a stale ValuePattern is not reusable.
            sleep(Duration::from_millis(100));
            let start = Instant::now();
            loop {
                if !self.target.owns(self.target.hwnd) {
                    return Ok(());
                }
                let expired = start.elapsed() >= Duration::from_millis(950);
                if let Some((_, current)) = self.editor() {
                    if let Ok(text) = current.CurrentValue() {
                        if text != selected || expired {
                            if text != old {
                                current.SetValue(&old).context("还原 WPS 文件名失败")?;
                            }
                            return Ok(());
                        }
                    }
                }
                if expired {
                    bail!("无法重新定位 WPS 文件名输入框");
                }
                sleep(Duration::from_millis(50));
            }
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
    let bytes = name.trim().as_bytes();
    let pos = bytes.iter().position(|&c| c == b':')?;
    let letter = *bytes.get(pos.checked_sub(1)?)?;
    (letter.is_ascii_alphabetic() && (pos == 1 || bytes[pos - 2] == b'(')).then_some(letter)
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

pub(super) fn select_tree(target: Target, hwnd: HWND, path: &str, confirm: bool) -> Result<()> {
    ensure!(target.owns(hwnd), "目标目录树已关闭");
    let ui = automation()?;
    let levels = levels(path).context("无法读取目录层级")?;
    unsafe {
        let mut parent = ui.ElementFromHandle(ComHwnd(hwnd))?;
        let item_type = ui.CreatePropertyCondition(
            UIA_ControlTypePropertyId,
            &VARIANT::from(UIA_TreeItemControlTypeId.0),
        )?;
        for (index, level) in levels.iter().enumerate() {
            let last = index + 1 == levels.len();
            let start = Instant::now();
            let entry = loop {
                ensure!(target.active() && target.owns(hwnd), "目标目录树已失去焦点");
                if let Some(found) = child(&ui, &parent, &item_type, level)? {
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
                        expand.Expand()?;
                    }
                }
                parent = entry;
                continue;
            }
            let selection: IUIAutomationSelectionItemPattern =
                entry.GetCurrentPatternAs(UIA_SelectionItemPatternId)?;
            selection.Select().context("目录树选择失败")?;
            if let Ok(scroll) =
                entry.GetCurrentPatternAs::<IUIAutomationScrollItemPattern>(UIA_ScrollItemPatternId)
            {
                let _ = scroll.ScrollIntoView();
            }
            if confirm {
                ensure!(
                    target.active() && selection.CurrentIsSelected()?.as_bool(),
                    "目录树未选中目标，已取消确认"
                );
                entry.SetFocus()?;
                target.enter(hwnd)?;
            }
        }
    }
    Ok(())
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
        while selected.CurrentControlType().ok()? == UIA_TreeItemControlTypeId {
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
