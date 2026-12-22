use super::*;
use std::time::{Duration, Instant};

// Start with the last applied state, never another page's unsaved values.
// Use the live field list so a favorites subpage owns only its own group.
pub(super) fn project(saved: &Config, draft: &Config, fields: &[Field]) -> Config {
    if fields.iter().any(|f| matches!(f.kind, Kind::Ini)) {
        return draft.clone();
    }
    let mut page = saved.clone();
    for field in fields {
        field.copy_to(draft, &mut page);
    }
    page
}

struct Step {
    page: Page,
    group: usize,
    before: String,
}

#[derive(Default)]
pub(super) struct History {
    steps: Vec<Step>,
    typing: Option<(HWND, Instant)>,
}

impl History {
    pub(super) fn boundary(&mut self) {
        self.typing = None;
    }

    pub(super) fn checkpoint(&mut self, page: Page, group: usize, before: String, draft: &Config) {
        if before != draft.text() {
            self.steps.push(Step {
                page,
                group,
                before,
            });
        }
        self.boundary();
    }
}

impl Form {
    pub(super) unsafe fn sync_undo(&self) {
        EnableWindow(
            GetDlgItem(self.hwnd, UNDO),
            !self.edits.steps.is_empty() as i32,
        );
    }

    pub(super) unsafe fn record_field(&mut self, draft: &mut Config, index: usize, code: usize) {
        let field = &self.fields[index];
        let typing = (code == EN_CHANGE as usize && GetFocus() == field.hwnd)
            || code == CBN_EDITCHANGE as usize;
        let merge = typing
            && self.edits.typing.is_some_and(|(hwnd, last)| {
                hwnd == field.hwnd && last.elapsed() < Duration::from_millis(800)
            });
        let before = (!merge).then(|| draft.text());
        // Partially typed input may not be valid yet. Keep the last valid
        // draft, but allow Undo to discard the incomplete edit. Validation
        // and focus handling still run when applying or leaving the page.
        if self.page == Page::Appearance && draft.value(palette::SCOPE).is_none() {
            self.widgets.scope.select(draft);
        }
        let valid = field.apply(draft, &self.widgets).is_ok();
        let keys = self.widgets.scope.fields();
        if self.page == Page::Appearance && [keys.theme, keys.mode, keys.style].contains(&field.key)
        {
            // A theme and its derived colors/font are a single user action.
            for other in &self.fields {
                if keys.values.contains(&other.key) {
                    let _ = other.apply(draft, &self.widgets);
                }
            }
        }
        if let Some(before) = before {
            if valid && before == draft.text() {
                return;
            }
            self.edits.steps.push(Step {
                page: self.page,
                group: self.group,
                before,
            });
        } else if valid
            && self
                .edits
                .steps
                .last()
                .is_some_and(|step| step.before == draft.text())
        {
            self.edits.steps.pop();
            self.edits.boundary();
            self.sync_undo();
            return;
        }
        self.edits.typing = typing.then(|| (field.hwnd, Instant::now()));
        self.sync_undo();
    }

    pub(super) unsafe fn undo(&mut self, draft: &mut Config) -> Result<()> {
        let Some(step) = self.edits.steps.pop() else {
            return Ok(());
        };
        self.clear_search();
        self.page = step.page;
        self.group = step.group;
        *draft = Config::from_text(&step.before);
        self.render(draft)?;
        let button = if self.edits.steps.is_empty() {
            IDOK
        } else {
            UNDO
        };
        SetFocus(GetDlgItem(self.hwnd, button));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(key: &'static str, kind: Kind) -> Field {
        Field {
            hwnd: null_mut(),
            key,
            kind,
        }
    }

    #[test]
    fn applying_an_undo_restores_absent_settings_and_original_comments() {
        let original = Config::from_text("[基础配置]\n;注释\n热键 = ^g\n[常用路径]\n;保留\nA");
        let mut edited = original.clone();
        edited.set("热键", "^j");
        edited.set("常用路径开关1", "1");
        edited.set_lines("常用路径1", &["D".into()]);
        let restored = project(
            &edited,
            &original,
            &[
                field("热键", Kind::Value("", Rule::Hotkey)),
                field(
                    "常用路径开关1",
                    Kind::Check {
                        default: false,
                        numeric: true,
                    },
                ),
                field("常用路径1", Kind::Lines),
            ],
        );
        assert_eq!(restored.text(), original.text());
    }

    #[test]
    fn apply_isolates_other_drafts_and_keeps_previously_applied_pages() {
        let original = Config::from_text(
            "[基础配置]\n热键=^g\n显示名称=旧\n常用路径开关1=0\n[常用路径]\nA\n[常用路径1]\nB",
        );
        let mut draft = original.clone();
        draft.set("热键", "^j");
        draft.set("显示名称", "新");
        draft.set("常用路径开关1", "1");
        draft.set_lines("常用路径", &["C".into()]);
        draft.set_lines("常用路径1", &["D".into()]);
        let group = project(
            &original,
            &draft,
            &[
                field(
                    "常用路径开关1",
                    Kind::Check {
                        default: false,
                        numeric: true,
                    },
                ),
                field("常用路径1", Kind::Lines),
            ],
        );
        assert_eq!(group.get("热键", ""), "^g");
        assert_eq!(group.get("常用路径开关1", ""), "1");
        assert!(group.lines("常用路径").eq(["A"]));
        assert!(group.lines("常用路径1").eq(["D"]));
        let saved = project(
            &group,
            &draft,
            &[field("热键", Kind::Value("", Rule::Hotkey))],
        );
        assert_eq!(saved.get("热键", ""), "^j");
        assert_eq!(saved.get("显示名称", ""), "旧");
        assert!(saved.lines("常用路径1").eq(["D"]));
    }
}
