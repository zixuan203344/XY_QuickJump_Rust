use super::{content, entry_parts, header, identity, parse_entry, section, Config, Entry, BASE};
use anyhow::{ensure, Context, Result};
use std::ops::Range;

impl Config {
    fn favorite_section(&self, slot: usize) -> Result<&'static str> {
        const NAMES: [&str; 6] = [
            "常用路径",
            "常用路径1",
            "常用路径2",
            "常用路径3",
            "常用路径4",
            "常用路径5",
        ];
        let &name = NAMES.get(slot).context("无效的常用路径分组")?;
        ensure!(
            slot == 0 || self.on(&format!("常用路径开关{slot}"), false),
            "该常用路径分组已关闭"
        );
        Ok(name)
    }

    fn find_favorite(
        &self,
        mut rows: Range<usize>,
        exe: &str,
        path: &str,
        skip: Option<usize>,
    ) -> Option<(usize, Entry)> {
        let clean = self.on("替换双斜杠单反斜杠双引号", false);
        let id = identity(path);
        rows.find_map(|i| {
            let line = self.raw[i].trim();
            if Some(i) == skip || !content(line) {
                return None;
            }
            let entry = parse_entry(line, exe, clean)?;
            (identity(&entry.path) == id).then_some((i, entry))
        })
    }

    fn favorite_row(&self, slot: usize, exe: &str, shown: &Entry) -> Result<usize> {
        let name = self.favorite_section(slot)?;
        // common() only shows the first matching path. Never edit a hidden duplicate.
        section(&self.raw, name)
            .and_then(|rows| self.find_favorite(rows, exe, &shown.path, None))
            .filter(|(_, entry)| entry == shown)
            .map(|(i, _)| i)
            .context("该路径已变更或移除，请重新打开快速跳转窗口")
    }

    pub(crate) fn favorite_source(&self, slot: usize, exe: &str, shown: &Entry) -> Result<Entry> {
        let i = self.favorite_row(slot, exe, shown)?;
        let (_, path, alias) = entry_parts(self.raw[i].trim(), exe).unwrap();
        Ok(Entry {
            path: path.to_owned(),
            alias: alias.to_owned(),
        })
    }

    fn favorite_line(&self, prefix: &str, exe: &str, entry: &Entry) -> Result<(String, Entry)> {
        let path = entry.path.trim();
        let alias = entry.alias.trim();
        let mut line = format!("{prefix}{path}");
        if !alias.is_empty() {
            line.push('?');
            line.push_str(alias);
        }
        ensure!(
            !path.is_empty()
                && !line.contains(['\r', '\n', '\0'])
                && content(&line)
                && header(&line).is_none()
                && entry_parts(&line, exe) == Some((prefix, path, alias)),
            "路径或别名无法保存为常用路径，请检查格式"
        );
        let clean = self.on("替换双斜杠单反斜杠双引号", false);
        let displayed = parse_entry(&line, exe, clean)
            .filter(|e| !e.path.trim().is_empty())
            .context("路径不能为空")?;
        Ok((line, displayed))
    }

    pub(crate) fn copy_favorite(
        &mut self,
        source: Option<usize>,
        dest: usize,
        exe: &str,
        shown: &Entry,
        moving: bool,
    ) -> Result<()> {
        let name = self.favorite_section(dest)?;
        let rows = section(&self.raw, name);
        let check_target = |path: &str| -> Result<()> {
            if let Some(range) = rows.clone() {
                ensure!(
                    self.find_favorite(range, exe, path, None).is_none(),
                    "目标分组已包含该路径"
                );
            }
            Ok(())
        };
        let mut at = rows
            .clone()
            .map(|mut range| range.find(|&i| content(&self.raw[i])).unwrap_or(range.end));
        let line = if let Some(slot) = source {
            let i = self.favorite_row(slot, exe, shown)?;
            check_target(&shown.path)?;
            if moving {
                if let Some(pos) = &mut at {
                    *pos -= usize::from(i < *pos);
                }
                self.raw.remove(i)
            } else {
                self.raw[i].clone()
            }
        } else {
            let (line, displayed) = self.favorite_line("", exe, shown)?;
            check_target(&displayed.path)?;
            line
        };
        if let Some(at) = at {
            self.raw.insert(at, line);
        } else {
            self.raw.push(format!("[{name}]"));
            self.raw.push(line);
        }
        self.base = section(&self.raw, BASE).unwrap_or_default();
        Ok(())
    }

    pub(crate) fn change_favorite(
        &mut self,
        slot: usize,
        exe: &str,
        shown: &Entry,
        replacement: Option<&Entry>,
    ) -> Result<()> {
        let i = self.favorite_row(slot, exe, shown)?;
        if let Some(entry) = replacement {
            let (prefix, _, _) = entry_parts(self.raw[i].trim(), exe).unwrap();
            let (line, displayed) = self.favorite_line(prefix, exe, entry)?;
            let rows = section(&self.raw, self.favorite_section(slot)?).unwrap();
            ensure!(
                self.find_favorite(rows, exe, &displayed.path, Some(i))
                    .is_none(),
                "本分组已包含该路径"
            );
            self.raw[i] = line;
        } else {
            self.raw.remove(i);
            self.base = section(&self.raw, BASE).unwrap_or_default();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_variable_survives_copy_edit_and_move_between_sparse_slots() {
        let mut c = Config::from_text(
            "[常用路径5]\nAHK_EXE App.exe = %A_Temp%\\a=b?原名\n[基础配置]\n常用路径开关2=1\n常用路径开关5=1",
        );
        let exe = "app.EXE";
        let shown = &c.common("常用路径5", exe)[0];
        let mut raw = c.favorite_source(5, exe, shown).unwrap();
        assert_eq!(raw.path, r"%A_Temp%\a=b");
        assert_eq!(raw.alias, "原名");
        assert!(c.copy_favorite(Some(5), 1, exe, shown, true).is_err());
        c.copy_favorite(Some(5), 2, exe, shown, false).unwrap();
        assert_eq!(c.common("常用路径2", exe), std::slice::from_ref(shown));
        assert!(c.common("常用路径2", "other.exe").is_empty());
        raw.alias = "新名".into();
        c.change_favorite(5, exe, shown, Some(&raw)).unwrap();
        let edited = &c.common("常用路径5", exe)[0];
        c.copy_favorite(Some(5), 0, exe, edited, true).unwrap();
        assert!(c.common("常用路径5", exe).is_empty());
        assert!(c
            .lines("常用路径")
            .eq([r"AHK_EXE App.exe = %A_Temp%\a=b?新名"]));
        assert_eq!(c.favorite_source(2, exe, shown).unwrap().alias, "原名");
    }

    #[test]
    fn duplicate_move_edit_and_stale_removal_leave_config_untouched() {
        let mut c = Config::from_text(
            "[基础配置]\n常用路径开关4=1\n[常用路径]\nD:\\a?当前\nD:\\b\n[常用路径4]\nd:/A/?其他",
        );
        let original = c.text();
        let mut shown = c.common("常用路径", "").remove(0);
        assert!(c.copy_favorite(Some(0), 4, "", &shown, true).is_err());
        let duplicate = Entry::plain(r"d:\B\".into());
        assert!(c.change_favorite(0, "", &shown, Some(&duplicate)).is_err());
        shown.alias = "旧名".into();
        assert!(c.change_favorite(0, "", &shown, None).is_err());
        assert_eq!(c.text(), original);
    }

    #[test]
    fn removal_keeps_other_groups_rules_and_layout() {
        let mut c = Config::from_text(
            "[常用路径]\nD:\\a\n[常用路径3]\n;说明\nD:\\a\n\n  ;其他\n  ahk_exe other.exe=D:\\a\n[基础配置]\n常用路径开关3=1",
        );
        let shown = Entry::plain(r"D:\a".into());
        c.change_favorite(3, "app.exe", &shown, None).unwrap();
        assert_eq!(
            c.text(),
            "[常用路径]\r\nD:\\a\r\n[常用路径3]\r\n;说明\r\n\r\n  ;其他\r\n  ahk_exe other.exe=D:\\a\r\n[基础配置]\r\n常用路径开关3=1\r\n"
        );
        c.copy_favorite(None, 3, "app.exe", &shown, true).unwrap();
        assert_eq!(c.common("常用路径3", "app.exe"), [shown]);
    }
}
