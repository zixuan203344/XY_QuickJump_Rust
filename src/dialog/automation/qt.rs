//! Qt widgets generally share one HWND. Never treat the first edit, or the
//! file list's QTreeView, as the navigation control of an arbitrary window.
use super::*;
use crate::dialog::send_picker;
use crate::target::Target as Window;

mod folders;

pub(in crate::dialog) fn window_class(class: &str) -> bool {
    let Some((version, suffix)) = class
        .strip_prefix("Qt")
        .and_then(|s| s.split_once("QWindow"))
    else {
        return false;
    };
    version.starts_with(['5', '6'])
        && version.bytes().all(|b| b.is_ascii_digit())
        && matches!(suffix, "Icon" | "" | "OwnDCIcon" | "ToolSaveBits")
}

#[derive(Default)]
struct Parts {
    location: Option<Element>,
    crumbs: Option<Element>,
    address: Option<Element>,
    filename: Option<Element>,
    folders: Option<Element>,
    files: Option<Element>,
    sidebar: Option<Element>,
    file_label: String,
    accept: bool,
    sender: bool,
}

pub(in crate::dialog) struct Dialog {
    ui: IUIAutomation2,
    target: Target,
    widgets: Parts,
    standard: bool,
}

fn file_label(label: &str) -> bool {
    matches!(
        label.trim_end_matches([':', '：', ' ']),
        "文件名"
            | "文件名(&n)"
            | "檔案名稱"
            | "file name"
            | "filename"
            | "文件名称"
            | "save as"
            | "另存为"
    )
}

fn item_id(id: &str) -> &str {
    id.rsplit('.').next().unwrap_or_default()
}

impl Parts {
    // Only walk containers. In particular, never enumerate the rows of a file
    // view, the history of a combo box or any other window during detection.
    fn scan(&mut self, ui: &IUIAutomation, root: Element, pid: u32) -> Option<()> {
        use windows::Win32::UI::Accessibility::{
            UIA_ButtonControlTypeId as BUTTON, UIA_ComboBoxControlTypeId as COMBO,
            UIA_CustomControlTypeId as CUSTOM, UIA_DataGridControlTypeId as GRID,
            UIA_EditControlTypeId as EDIT, UIA_GroupControlTypeId as GROUP,
            UIA_ListControlTypeId as LIST, UIA_PaneControlTypeId as PANE,
            UIA_TableControlTypeId as TABLE, UIA_TextControlTypeId as TEXT,
            UIA_ToolBarControlTypeId as TOOLBAR, UIA_TreeControlTypeId as TREE,
        };
        unsafe {
            let cache = ui.CreateCacheRequest().ok()?;
            for id in [
                UIA_ProcessIdPropertyId,
                UIA_ControlTypePropertyId,
                UIA_AutomationIdPropertyId,
                UIA_ClassNamePropertyId,
                UIA_IsOffscreenPropertyId,
                UIA_IsPasswordPropertyId,
                UIA_IsEnabledPropertyId,
            ] {
                cache.AddProperty(id).ok()?;
            }
            let any = ui.CreateTrueCondition().ok()?;
            let mut stack = vec![(root, 0)];
            let mut remaining = 100;
            let deadline = Instant::now() + Duration::from_millis(550);
            while let Some((node, depth)) = stack.pop() {
                if Instant::now() >= deadline {
                    return None;
                }
                let children = node
                    .FindAllBuildCache(TreeScope_Children, &any, &cache)
                    .ok()?;
                let count = children.Length().ok()?;
                remaining -= count;
                if remaining < 0 {
                    return None;
                }
                for index in 0..count {
                    let child = children.GetElement(index).ok()?;
                    if child.CachedProcessId().ok()? as u32 != pid
                        || child.CachedIsOffscreen().ok()?.as_bool()
                        || child.CachedIsPassword().ok()?.as_bool()
                    {
                        continue;
                    }
                    let kind = child.CachedControlType().ok()?;
                    let id = child.CachedAutomationId().ok()?.to_string();
                    let class = child.CachedClassName().ok()?.to_string();
                    let id = item_id(&id).to_ascii_lowercase();
                    let enabled = child.CachedIsEnabled().ok()?.as_bool();
                    match kind {
                        EDIT if enabled => {
                            let label = child.CurrentName().ok()?.to_string().to_ascii_lowercase();
                            if matches!(id.as_str(), "filenameedit" | "filename" | "filenameinput")
                                || file_label(&label)
                            {
                                if self.filename.replace(child).is_some() {
                                    return None;
                                }
                                if self.file_label.is_empty() {
                                    self.file_label = label;
                                }
                            } else if matches!(
                                id.as_str(),
                                "addressedit"
                                    | "addressbar"
                                    | "pathedit"
                                    | "pathlineedit"
                                    | "locationedit"
                                    | "directoryedit"
                            ) || matches!(
                                label.trim_end_matches([':', '：']),
                                "地址" | "地址栏" | "路径" | "address" | "location" | "path"
                            ) {
                                if self.address.replace(child).is_some() {
                                    return None;
                                }
                            }
                        }
                        TEXT if id == "filenamelabel" => {
                            self.file_label =
                                child.CurrentName().ok()?.to_string().to_ascii_lowercase()
                        }
                        COMBO if id == "lookincombo" => self.location = Some(child),
                        TREE if matches!(
                            id.as_str(),
                            "directorytree"
                                | "dirtree"
                                | "foldertree"
                                | "navigationtree"
                                | "foldertreeview"
                                | "directorytreeview"
                        ) && enabled =>
                        {
                            self.folders = Some(child)
                        }
                        LIST if class == "QSidebar" && id == "sidebar" => {
                            self.sidebar = Some(child)
                        }
                        LIST | TREE | GRID | TABLE
                            if matches!(
                                id.as_str(),
                                "fileview"
                                    | "filelist"
                                    | "filelistview"
                                    | "listview"
                                    | "treeview"
                                    | "filetree"
                                    | "filesview"
                                    | "filetable"
                            ) =>
                        {
                            self.files = Some(child)
                        }
                        BUTTON if class == "QPushButton" => {
                            let label = child
                                .CurrentName()
                                .ok()?
                                .to_string()
                                .replace('&', "")
                                .to_ascii_lowercase();
                            self.sender |= send_picker("", "", &label);
                            self.accept |= matches!(
                                label.as_str(),
                                "open"
                                    | "save"
                                    | "打开"
                                    | "保存"
                                    | "開啟"
                                    | "儲存"
                                    | "打开(o)"
                                    | "保存(s)"
                            );
                        }
                        PANE | GROUP | CUSTOM | TOOLBAR if depth < 7 => {
                            if id.contains("breadcrumb")
                                || class.to_ascii_lowercase().contains("breadcrumb")
                            {
                                self.crumbs = Some(child);
                            } else {
                                stack.push((child, depth + 1));
                            }
                        }
                        _ => (),
                    }
                }
            }
            Some(())
        }
    }
}

pub(in crate::dialog) fn inspect(target: Target, explicit: bool) -> Option<Dialog> {
    let ui = automation().ok()?;
    unsafe {
        let root = ui.ElementFromHandle(ComHwnd(target.hwnd)).ok()?;
        let class = root.CurrentClassName().ok()?.to_string();
        let standard = class == "QFileDialog";
        if !standard
            && !window_class(class_name(target.hwnd, &mut [0; 128]))
            && !root
                .CurrentFrameworkId()
                .is_ok_and(|s| s.to_string().eq_ignore_ascii_case("qt"))
        {
            return None;
        }
        if root.CurrentProcessId().ok()? as u32 != target.pid
            || (!standard && !explicit && !class.ends_with("Dialog"))
        {
            return None;
        }
        let mut widgets = Parts::default();
        widgets.scan(&ui, root, target.pid)?;
        if widgets.files.is_none()
            || (widgets.filename.is_none() && widgets.folders.is_none())
            || (widgets.location.is_none() && widgets.crumbs.is_none() && widgets.folders.is_none())
        {
            return None;
        }
        Some(Dialog {
            ui,
            target,
            widgets,
            standard,
        })
    }
}

fn writable(element: &Element) -> Option<IUIAutomationValuePattern> {
    unsafe {
        if !element.CurrentIsEnabled().ok()?.as_bool()
            || element.CurrentIsOffscreen().ok()?.as_bool()
            || element.CurrentIsPassword().ok()?.as_bool()
        {
            return None;
        }
        let pattern = element
            .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            .ok()?;
        (!pattern.CurrentIsReadOnly().ok()?.as_bool()).then_some(pattern)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Method {
    Address,
    Tree,
    Filename,
    Folders,
}
impl Method {
    fn label(self) -> &'static str {
        match self {
            Self::Address => "Qt · 地址栏",
            Self::Tree => "Qt · 目录树",
            Self::Filename => "Qt · 文件名导航",
            Self::Folders => "Qt · 逐级进入目录",
        }
    }
}

impl Dialog {
    fn methods(&self, window: &Window) -> impl Iterator<Item = Method> {
        let p = &self.widgets;
        let standard = self.standard && p.location.is_some();
        let filename = standard
            && p.accept
            && !p.sender
            && file_label(&p.file_label)
            && !send_picker(&window.exe, &window.title, "")
            && p.filename.as_ref().and_then(writable).is_some();
        [
            p.address
                .as_ref()
                .and_then(writable)
                .map(|_| Method::Address),
            p.folders.as_ref().map(|_| Method::Tree),
            filename.then_some(Method::Filename),
            (standard && p.sidebar.is_some()).then_some(Method::Folders),
        ]
        .into_iter()
        .flatten()
    }

    pub(in crate::dialog) fn describe(&self, window: &Window) -> String {
        let p = &self.widgets;
        let mut items = Vec::new();
        for (found, label) in [
            (p.location.is_some(), "当前位置"),
            (p.address.is_some(), "地址框"),
            (p.filename.is_some(), "文件名框"),
            (p.folders.is_some(), "目录树"),
            (p.crumbs.is_some(), "面包屑"),
            (p.files.is_some(), "文件视图"),
        ] {
            if found {
                items.push(label);
            }
        }
        let methods = self
            .methods(window)
            .map(Method::label)
            .collect::<Vec<_>>()
            .join("、");
        format!(
            "识别类型：Qt {}\n已定位：{}\n可用方式：{}",
            if self.standard {
                "QFileDialog"
            } else {
                "自绘文件选择器"
            },
            items.join("、"),
            if methods.is_empty() {
                "没有可安全操作的导航控件"
            } else {
                &methods
            }
        )
    }

    pub(in crate::dialog) fn directory(&self) -> Option<String> {
        let p = &self.widgets;
        // Never use the value we just wrote to an editor as proof of navigation.
        if let Some(path) = p.location.as_ref().and_then(element_directory) {
            return Some(path);
        }
        if let Some(group) = &p.crumbs {
            if let Some(path) = element_directory(group) {
                return Some(path);
            }
            unsafe {
                let walker = self.ui.RawViewWalker().ok()?;
                let mut node = walker.GetFirstChildElement(group).ok();
                let mut labels = Vec::new();
                while let Some(item) = node {
                    if labels.len() >= 80 || item.CurrentIsOffscreen().ok()?.as_bool() {
                        return None;
                    }
                    labels.push(item.CurrentName().ok().map(|s| s.to_string()));
                    node = walker.GetNextSiblingElement(&item).ok();
                }
                return wps::breadcrumb_path(labels);
            }
        }
        let tree = p.folders.as_ref()?;
        unsafe {
            let pattern = tree
                .GetCurrentPatternAs::<IUIAutomationSelectionPattern>(UIA_SelectionPatternId)
                .ok()?;
            let item = pattern.GetCurrentSelection().ok()?.GetElement(0).ok()?;
            element_directory(&item)
        }
    }

    fn at(&self, path: &str) -> bool {
        self.directory().is_some_and(|s| same_directory(&s, path))
    }

    fn enter(&self, editor: &Element, input: &str) -> Result<()> {
        let value = writable(editor).context("Qt 输入框只读或不可用")?;
        unsafe {
            ensure!(self.target.active(), "Qt 对话框已失去焦点");
            editor.SetFocus().context("无法聚焦 Qt 输入框")?;
            let hwnd = self.target.focused().context("Qt 已失去焦点")?;
            ensure!(
                editor.CurrentHasKeyboardFocus()?.as_bool() && self.target.active(),
                "Qt 输入框已失去焦点"
            );
            let text = BSTR::from(input);
            value.SetValue(&text).context("无法写入 Qt 输入框")?;
            ensure!(
                value.CurrentValue()? == text && editor.CurrentHasKeyboardFocus()?.as_bool(),
                "Qt 输入内容或焦点已改变，未提交选择"
            );
            self.target.enter(hwnd)
        }
    }

    pub(in crate::dialog) fn jump(
        &self,
        window: &Window,
        path: &str,
        route: &mut &'static str,
    ) -> Result<()> {
        ensure!(Path::new(path).is_absolute(), "Qt 只能跳转到本地或网络目录");
        self.target.activate()?;
        if self.at(path) {
            *route = "Qt · 已在目标目录";
            return Ok(());
        }
        let method = self
            .methods(window)
            .next()
            .context("没有可导航的地址栏或目录树，未提交选择")?;
        let p = &self.widgets;
        let filename = p.filename.as_ref().and_then(writable);
        let old = unsafe { filename.as_ref().map(|v| v.CurrentValue()).transpose()? };
        let input = if method == Method::Filename && !path.ends_with(['\\', '/']) {
            format!("{path}\\")
        } else {
            path.to_owned()
        };
        *route = method.label();
        let result = (|| {
            match method {
                Method::Address => self.enter(p.address.as_ref().unwrap(), &input)?,
                Method::Filename => self.enter(p.filename.as_ref().unwrap(), &input)?,
                Method::Tree => select_node(
                    &self.ui,
                    p.folders.clone().unwrap(),
                    self.target,
                    self.target.hwnd,
                    path,
                    None,
                )?,
                Method::Folders => return self.browse(path),
            }
            self.target.wait_for(path, || Ok(self.at(path)))
        })();
        // Qt Open clears the filename, while Save often leaves the submitted
        // directory in the editor. Do not overwrite an intervening user edit.
        if let Some(old) = old.filter(|_| self.target.active()) {
            unsafe {
                // Refresh only when the model has invalidated the editor.
                // A stale provider during an unsuccessful navigation must not
                // hide the navigation error itself.
                let field = filename.unwrap();
                let (field, current) = match field.CurrentValue() {
                    Ok(current) => (field, current),
                    Err(_) => {
                        let Some(field) = inspect(self.target, true)
                            .and_then(|qt| qt.widgets.filename.as_ref().and_then(writable))
                        else {
                            result?;
                            bail!("无法重新定位 Qt 文件名框，未能还原文件名");
                        };
                        let current = field.CurrentValue()?;
                        (field, current)
                    }
                };
                if current != old {
                    // A delayed selection update can restore the original name
                    // between the two reads. Never replace a different edit.
                    let latest = field.CurrentValue()?;
                    if latest == old {
                        return result;
                    }
                    ensure!(self.target.active(), "Qt 对话框已失去焦点");
                    ensure!(
                        latest == current
                            && needs_restore(&old.to_string(), &input, &latest.to_string())?,
                        "Qt 文件名已被修改，未覆盖新内容"
                    );
                    field.SetValue(&old).context("无法还原 Qt 文件名")?;
                    ensure!(field.CurrentValue()? == old, "无法还原 Qt 文件名");
                }
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn class_may_include_the_full_qt_version() {
        for class in [
            "Qt5QWindowIcon",
            "Qt5152QWindowIcon",
            "Qt6110QWindowIcon",
            "Qt6QWindow",
        ] {
            assert!(window_class(class));
        }
        for class in [
            "Qt4QWindowIcon",
            "Qt5FooQWindowIcon",
            "Qt6QWindowPopupDropShadowSaveBits",
            "QMainWindow",
            "#32770",
        ] {
            assert!(!window_class(class));
        }
    }
    #[test]
    fn a_directory_prompt_is_not_a_filename_prompt() {
        assert!(file_label("文件名(&n)："));
        assert!(file_label("file name:"));
        assert!(!file_label("directory:"));
        assert!(!file_label("文件夹:"));
        assert!(!file_label("search"));
    }
}
