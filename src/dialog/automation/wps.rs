use super::*;

// WPS exposes each path component as a separate Qt checkbox, interspersed
// with unnamed arrow buttons. A missing component is not proof of its parent.
pub(super) fn breadcrumb_path(labels: impl IntoIterator<Item = Option<String>>) -> Option<String> {
    let mut path: Option<PathBuf> = None;
    let mut separator = false;
    for label in labels {
        let label = label?;
        let name = label.trim();
        if name.is_empty() {
            if path.is_some() {
                if separator {
                    return None;
                }
                separator = true;
            }
            continue;
        }
        if name.contains('…') || name.contains("...") {
            return None;
        }
        if let Some(dir) = &mut path {
            if name.contains(['\\', '/', ':']) || matches!(name, "." | "..") {
                return None;
            }
            dir.push(name);
        } else if let Some(drive) = drive_letter(name) {
            path = Some(PathBuf::from(format!("{}:\\", drive as char)));
        } else if Path::new(name).is_absolute() {
            path = Some(PathBuf::from(name));
        }
        separator = false;
    }
    if separator {
        return None;
    }
    path?.into_os_string().into_string().ok()
}

impl WpsDialog {
    fn visible_child(&self, parent: &Element, class: &str) -> Option<Element> {
        unsafe {
            let condition = self
                .ui
                .CreatePropertyCondition(UIA_ClassNamePropertyId, &VARIANT::from(class))
                .ok()?;
            let item = parent.FindFirst(TreeScope_Descendants, &condition).ok()?;
            (!item.CurrentIsOffscreen().ok()?.as_bool()).then_some(item)
        }
    }

    fn navigation(&self) -> Option<Element> {
        self.visible_child(&self.root, "KcfdLocNavigationBar")
    }

    fn breadcrumbs(&self, nav: &Element) -> Option<String> {
        let group = self.visible_child(nav, "kd::KDBreadcrumbGroup")?;
        unsafe {
            let filter = self
                .ui
                .CreatePropertyCondition(
                    UIA_ClassNamePropertyId,
                    &VARIANT::from("kd::KDBreadcrumb"),
                )
                .ok()?;
            let cache = self.ui.CreateCacheRequest().ok()?;
            cache.AddProperty(UIA_NamePropertyId).ok()?;
            cache.AddProperty(UIA_IsOffscreenPropertyId).ok()?;
            let items = group
                .FindAllBuildCache(TreeScope_Children, &filter, &cache)
                .ok()?;
            let count = items.Length().ok()?;
            breadcrumb_path((0..count).map(|i| {
                let item = items.GetElement(i).ok()?;
                if item.CachedIsOffscreen().ok()?.as_bool() {
                    return None;
                }
                Some(item.CachedName().ok()?.to_string())
            }))
        }
    }

    pub(in crate::dialog) fn directory(&self) -> Option<String> {
        match self.navigation() {
            Some(nav) => self.breadcrumbs(&nav),
            None => self.legacy_directory(),
        }
    }

    // A long or localized path can lose labels in Qt's accessibility tree.
    // Only read a full-path editor we caused WPS to populate from its location;
    // never accept a pre-existing editable string or the filename as evidence.
    fn reveal_location(&self, nav: &Element) -> bool {
        let Some(space) = self.visible_child(nav, "KcfdLocSpaceButton") else {
            return false;
        };
        unsafe {
            if !self.target.active()
                || !space.CurrentIsEnabled().is_ok_and(|v| v.as_bool())
                || self
                    .visible_child(nav, "KcfdLocNavigationLineEdit")
                    .is_some()
            {
                return false;
            }
            space
                .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                .and_then(|button| button.Invoke())
                .is_ok()
        }
    }

    pub(super) fn wait_for_directory(&self, path: &str) -> Result<()> {
        let started = Instant::now();
        let mut revealed = false;
        let mut attempted = false;
        let result = self.target.wait_for(path, || {
            let Some(nav) = self.navigation() else {
                return Ok(self
                    .legacy_directory()
                    .is_some_and(|s| same_directory(&s, path)));
            };
            if revealed {
                if let Some(edit) = self.visible_child(&nav, "KcfdLocNavigationLineEdit") {
                    let value = unsafe {
                        edit.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)?
                            .CurrentValue()?
                    };
                    return Ok(same_directory(&value.to_string(), path));
                }
            }
            if self
                .breadcrumbs(&nav)
                .is_some_and(|s| same_directory(&s, path))
            {
                return Ok(true);
            }
            if !attempted && started.elapsed() >= Duration::from_millis(250) {
                attempted = true;
                revealed = self.reveal_location(&nav);
            }
            Ok(false)
        });
        if revealed && self.target.active() {
            if let Some(address) = self
                .navigation()
                .and_then(|nav| self.visible_child(&nav, "KcfdLocNavigationLineEdit"))
            {
                unsafe {
                    if address.CurrentHasKeyboardFocus().is_ok_and(|v| v.as_bool()) {
                        if let Some((editor, _)) = self.editor() {
                            if self.target.active() {
                                let _ = editor.SetFocus();
                            }
                        }
                    }
                }
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(labels: &[&str]) -> Option<String> {
        breadcrumb_path(labels.iter().map(|s| Some((*s).to_owned())))
    }

    #[test]
    fn wps_qt_separators_and_localized_volume_prove_the_entire_location() {
        let observed = read(&[
            "",
            "磁盘 (D:)",
            "",
            "Program Files Green",
            "",
            "60.AI_Tools",
        ])
        .unwrap();
        assert!(same_directory(
            &observed,
            r"D:\Program Files Green\60.AI_Tools"
        ));
        assert!(!same_directory(
            &observed,
            r"E:\Program Files Green\60.AI_Tools"
        ));
        assert!(!same_directory(&observed, r"D:\Other\60.AI_Tools"));
        assert_eq!(
            read(&["此电脑", "", "本地磁盘 (C:)"]).as_deref(),
            Some(r"C:\")
        );
        assert_eq!(
            read(&["E:", "2026", "20261221"]).as_deref(),
            Some(r"E:\2026\20261221")
        );
        assert_eq!(
            read(&[r"\\nas\share", "", "项目 1"]).as_deref(),
            Some(r"\\nas\share\项目 1")
        );
    }

    #[test]
    fn wps_rejects_missing_truncated_or_ambiguous_components() {
        for parts in [
            &["此电脑", "", "60.AI_Tools"][..],
            &["磁盘 (E:)", "", "项目", "", ""],
            &["C:", "", "...", "", "目标"],
            &["C:", "", "文…件"],
            &["C:", "", ".."],
            &["C:", "", r"D:\目标"],
            &["磁盘 (D:)", ""],
        ] {
            assert_eq!(read(parts), None, "{parts:?}");
        }
        assert!(breadcrumb_path([Some("C:".into()), None, Some("目标".into())]).is_none());
    }
}
