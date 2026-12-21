use super::*;
use windows::Win32::Foundation::POINT;
use windows_sys::Win32::{
    Foundation::POINT as ClientPoint,
    Graphics::Gdi::ScreenToClient,
    UI::WindowsAndMessaging::{PostMessageW, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP},
};

fn computer(text: &str) -> bool {
    [
        "My Computer",
        "This PC",
        "我的电脑",
        "计算机",
        "此电脑",
        "電腦",
        "我的電腦",
        "本機",
    ]
    .iter()
    .any(|s| text.eq_ignore_ascii_case(s))
}

impl Dialog {
    // Qt reports Invoke on view items, but does not actually enter the
    // directory. Resolve the hit again at the visible item's centre before
    // sending a click to this window only. Never click a default button.
    fn open_item(&self, view: &Element, item: &Element, double: bool) -> Result<()> {
        unsafe {
            let name = item.CurrentName().context("Qt 目录项已失效")?;
            ensure!(!name.is_empty(), "Qt 目录项没有名称");
            let hwnd = self.target.hwnd;
            ensure!(self.target.active(), "Qt 对话框已失去焦点");
            let r = item.CurrentBoundingRectangle()?;
            let bounds = view.CurrentBoundingRectangle()?;
            let x = r.left + (r.right - r.left) / 2;
            let y = r.top + (r.bottom - r.top) / 2;
            ensure!(
                r.right > r.left
                    && r.bottom > r.top
                    && x >= bounds.left
                    && x < bounds.right
                    && y >= bounds.top
                    && y < bounds.bottom,
                "Qt 目录项不在可见区域，未提交选择"
            );
            let mut pt = ClientPoint { x, y };
            ensure!(ScreenToClient(hwnd, &mut pt) != 0, "Qt 对话框不可用");
            let pos = (pt.y as isize) << 16 | (pt.x as u16 as isize);
            // Qt 5 may return the owning view; Qt 6 usually returns the cell.
            let hit = self
                .ui
                .ElementFromPoint(POINT { x, y })
                .context("无法定位 Qt 目录项")?;
            ensure!(
                hit.CurrentProcessId()? as u32 == self.target.pid
                    && (self.ui.CompareElements(item, &hit)?.as_bool()
                        || self.ui.CompareElements(view, &hit)?.as_bool())
                    && item.CurrentName()? == name
                    && item.CurrentBoundingRectangle()? == r
                    && self.target.active(),
                "Qt 目录项已改变，未提交选择"
            );
            let click = |msg| -> Result<()> {
                ensure!(self.target.active(), "Qt 对话框已失去焦点");
                ensure!(
                    PostMessageW(hwnd, msg, 1, pos) != 0
                        && PostMessageW(hwnd, WM_LBUTTONUP, 0, pos) != 0,
                    "Qt 目录视图拒绝接收鼠标操作"
                );
                Ok(())
            };
            click(WM_LBUTTONDOWN)?;
            if double {
                // Qt 6 treats equal Win32 message timestamps as two single
                // selections. Cross one system clock tick without a UIA round
                // trip (which can exceed the double-click interval).
                sleep(Duration::from_millis(25));
                click(WM_LBUTTONDBLCLK)?;
            }
        }
        Ok(())
    }

    // Qt exposes multiple cells for a single directory. Match the actual
    // component, not a localized shell display name or a metadata column.
    fn folder_item(&self, view: &Element, name: &str) -> windows::core::Result<Option<Element>> {
        unsafe {
            let by_name = self.ui.CreatePropertyConditionEx(
                UIA_NamePropertyId,
                &VARIANT::from(name),
                PropertyConditionFlags_IgnoreCase,
            )?;
            let cell = match view.FindFirst(TreeScope_Children, &by_name) {
                Ok(cell) => cell,
                Err(e) if e.code().0 == 0 => return Ok(None),
                Err(e) => return Err(e),
            };
            let kind = cell.CurrentControlType()?;
            if (kind == UIA_TreeItemControlTypeId || kind == UIA_ListItemControlTypeId)
                && cell.CurrentName()?.to_string().eq_ignore_ascii_case(name)
            {
                return Ok(Some(cell));
            }
            Ok(None)
        }
    }

    pub(super) fn browse(&self, path: &str) -> Result<()> {
        let view = self.widgets.files.as_ref().unwrap();
        let sidebar = self.widgets.sidebar.as_ref().unwrap();
        let location = self.widgets.location.as_ref().unwrap();
        let mut steps: Vec<_> = Path::new(path).ancestors().collect();
        ensure!(steps.len() <= 64, "Qt 目录树层级过深");
        let root = steps.last().and_then(|s| s.to_str()).context("路径无效")?;
        let drive =
            drive_letter(root).context("Qt 目录树不支持从计算机视图打开此网络位置，未提交选择")?;
        let initial = self.directory();
        if let Some(start) = steps.iter().position(|p| {
            p.to_str()
                .zip(initial.as_deref())
                .is_some_and(|(s, current)| same_directory(s, current))
        }) {
            steps.truncate(start);
        } else {
            unsafe {
                let list_item = self.ui.CreatePropertyCondition(
                    UIA_ControlTypePropertyId,
                    &VARIANT::from(UIA_ListItemControlTypeId.0),
                )?;
                let entries = sidebar.FindAll(TreeScope_Children, &list_item)?;
                let entry = (0..entries.Length()?.min(64))
                    .filter_map(|i| entries.GetElement(i).ok())
                    .find(|e| e.CurrentName().is_ok_and(|s| computer(&s.to_string())))
                    .context("Qt 目录树中未找到计算机入口，未提交选择")?;
                self.open_item(sidebar, &entry, false)?;
                self.target.wait_for(root, || {
                    Ok(computer(
                        &location
                            .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)?
                            .CurrentValue()?
                            .to_string(),
                    ))
                })?;
            }
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        unsafe {
            let item_type = self.ui.CreateOrCondition(
                &self.ui.CreatePropertyCondition(
                    UIA_ControlTypePropertyId,
                    &VARIANT::from(UIA_TreeItemControlTypeId.0),
                )?,
                &self.ui.CreatePropertyCondition(
                    UIA_ControlTypePropertyId,
                    &VARIANT::from(UIA_ListItemControlTypeId.0),
                )?,
            )?;
            for dir in steps.into_iter().rev() {
                let name = dir.file_name().and_then(|s| s.to_str());
                let level = Level {
                    display: name.unwrap_or(root).into(),
                    component: None,
                    drive: name.is_none().then_some(drive),
                    virtual_parent: false,
                };
                // Qt 5 updates lookInCombo before QFileSystemModel has
                // populated the drive. Use one bounded budget for the whole
                // descent, not a short per-component timeout.
                let mut last = None;
                let entry = loop {
                    ensure!(self.target.active(), "Qt 目录树已失去焦点");
                    ensure!(
                        Instant::now() < deadline,
                        "Qt 目录树中未找到目标目录，等待视图加载超时"
                    );
                    // QFileSystemModel resets the rows asynchronously after
                    // changing drives. Discard stale cells before any input.
                    let found = if let Some(component) = name {
                        self.folder_item(view, component)
                            .map_err(anyhow::Error::from)
                    } else {
                        child(&self.ui, view, &item_type, &level)
                    };
                    match found {
                        Ok(Some(node)) => {
                            // The model can insert or re-sort rows after the
                            // first name match. Wait for a stable, verified row.
                            let current = node
                                .CurrentBoundingRectangle()
                                .ok()
                                .zip(node.CurrentName().ok());
                            if let Some((bounds, label)) = current {
                                let text = label.to_string();
                                let matches = name.map_or_else(
                                    || {
                                        drive_letter(&text)
                                            .is_some_and(|d| d.eq_ignore_ascii_case(&drive))
                                    },
                                    |component| text.eq_ignore_ascii_case(component),
                                );
                                if matches && last == Some(bounds) {
                                    break node;
                                }
                                last = matches.then_some(bounds);
                            } else {
                                last = None;
                            }
                        }
                        Ok(None) => last = None,
                        Err(e)
                            if e.downcast_ref::<windows::core::Error>().is_some_and(|err| {
                                matches!(
                                    err.code().0 as u32,
                                    UIA_E_ELEMENTNOTAVAILABLE | UIA_E_TIMEOUT
                                )
                            }) =>
                        {
                            // Drive enumeration can hold the provider longer
                            // than one transaction. Reacquire two stable
                            // samples within the same deadline, never re-click.
                            last = None;
                        }
                        Err(e) => return Err(e.context("无法读取 Qt 目录视图")),
                    }
                    sleep(Duration::from_millis(80));
                };
                if let Some(parent) = dir.parent() {
                    ensure!(
                        parent.to_str().is_some_and(|p| self.at(p)),
                        "Qt 上级目录已改变"
                    );
                }
                if let Ok(cell) =
                    entry.GetCurrentPatternAs::<IUIAutomationGridItemPattern>(UIA_GridItemPatternId)
                {
                    ensure!(
                        cell.CurrentColumn().context("无法读取 Qt 目录项列号")? == 0,
                        "Qt 目录项不在名称列"
                    );
                }
                self.open_item(view, &entry, true)?;
                let expected = dir.to_str().context("路径无效")?;
                self.target.wait_for(expected, || Ok(self.at(expected)))?;
            }
        }
        Ok(())
    }
}
