use super::*;
use windows_sys::Win32::UI::Controls::{
    LVCF_TEXT, LVCF_WIDTH, LVCOLUMNW, LVIF_TEXT, LVIS_FOCUSED, LVIS_SELECTED, LVITEMW,
    LVM_DELETEITEM, LVM_ENSUREVISIBLE, LVM_GETCOLUMNWIDTH, LVM_GETNEXTITEM, LVM_INSERTCOLUMNW,
    LVM_INSERTITEMW, LVM_SETCOLUMNWIDTH, LVM_SETEXTENDEDLISTVIEWSTYLE, LVM_SETITEMSTATE,
    LVM_SETITEMTEXTW, LVNI_SELECTED, LVN_ITEMCHANGED, LVS_EX_DOUBLEBUFFER, LVS_EX_FULLROWSELECT,
    LVS_EX_LABELTIP, LVS_NOSORTHEADER, LVS_REPORT, LVS_SHOWSELALWAYS, LVS_SINGLESEL, NMHDR,
    NMITEMACTIVATE, NM_DBLCLK, WC_LISTVIEWW,
};
use xyjump::target::{JumpRule, JUMP_MODES, JUMP_RULES};

pub(super) const MODE: &str = "跳转方式";
pub(super) const PROTECT: &str = "防止误发送文件夹";
// Qt navigation is opt-in per application; it must never become a global default.
const GLOBAL_MODE_COUNT: usize = 5;
const MODE_ID: i32 = 120;
pub(super) const LIST: i32 = 121;
pub(super) const ADD: i32 = 122;
pub(super) const EDIT: i32 = 123;
pub(super) const DELETE: i32 = 124;
pub(super) const TOGGLE: i32 = 125;
pub(super) const PICK: i32 = 126;
pub(super) const LIST_TOP: i32 = 249;
const AUTO_ID: i32 = 127;
pub(super) const AUTO_KEYS: [&str; 3] = [
    "自动跳转到文件管理器路径",
    "自动跳转到默认路径",
    "历史路径设为默认路径",
];
const AUTO_MODES: [&str; 4] = [
    "不自动跳转",
    "上次活动的文件管理器目录",
    "最近跳转的历史目录",
    "指定默认目录",
];

fn auto_mode(cfg: &Config) -> usize {
    let [manager, default, history] = AUTO_KEYS;
    if cfg.on(manager, false) {
        1
    } else if !cfg.on(default, false) {
        0
    } else if cfg.on(history, false) {
        2
    } else {
        3
    }
}

pub(super) fn set_auto_mode(cfg: &mut Config, index: usize) -> Result<()> {
    ensure!(index < AUTO_MODES.len(), "请选择默认跳转模式。");
    // Multiple legacy combinations map to the same choice. Leave them intact
    // unless the user actually switches to a different destination.
    if index == auto_mode(cfg) {
        return Ok(());
    }
    let [manager, default, history] = AUTO_KEYS;
    cfg.set(manager, switch(index == 1, false));
    cfg.set(default, switch(index >= 2, false));
    // The manual default-path shortcut uses this preference independently.
    if index >= 2 {
        cfg.set(history, switch(index == 2, false));
    }
    Ok(())
}

pub(super) unsafe fn selected_mode(hwnd: HWND) -> Result<u8> {
    let index = SendMessageW(hwnd, CB_GETCURSEL, 0, 0) as usize;
    ensure!(index < GLOBAL_MODE_COUNT, "请选择全局跳转方式。");
    Ok(index as u8 + 1)
}

pub(super) fn validate(cfg: &Config, text: &str) -> Result<()> {
    ensure!(
        matches!(cfg.get(MODE, "1").parse::<u8>(), Ok(1..=5)),
        "「全局跳转方式」请填写 1–5。"
    );
    ensure!(
        text.lines()
            .filter_map(header)
            .filter(|s| *s == JUMP_RULES)
            .nth(1)
            .is_none(),
        "配置中有多个 [{JUMP_RULES}] 节，请合并为一个。"
    );
    let mut targets = std::collections::HashMap::new();
    for (i, line) in cfg.lines(JUMP_RULES).enumerate() {
        let n = i + 1;
        let mut rule = JumpRule::parse(line)
            .map_err(|e| anyhow::anyhow!("{JUMP_RULES}第 {n} 条：{e}\r\n{line}"))?;
        rule.exe.make_ascii_lowercase();
        if let Some(first) = targets.insert((rule.exe, rule.title), n) {
            bail!("{JUMP_RULES}第 {n} 条与第 {first} 条的进程和窗口标题重复。\r\n{line}");
        }
    }
    Ok(())
}

impl Form {
    pub(super) unsafe fn auto_jump(&mut self, cfg: &Config) -> Result<()> {
        self.caption("默认跳转模式", 176, 72, 112)?;
        let hwnd = self.combo(
            &AUTO_MODES,
            CBS_DROPDOWNLIST as u32,
            AUTO_ID,
            [288, 72, 208],
        )?;
        SendMessageW(hwnd, CB_SETCURSEL, auto_mode(cfg), 0);
        self.fields.push(Field {
            hwnd,
            key: AUTO_KEYS[0],
            kind: Kind::AutoJump,
        });
        Ok(())
    }

    pub(super) unsafe fn jump_rules(&mut self, cfg: &Config) -> Result<()> {
        self.caption("全局跳转方式", 176, 192, 112)?;
        let mode = self.combo(
            &JUMP_MODES[..GLOBAL_MODE_COUNT],
            CBS_DROPDOWNLIST as u32,
            MODE_ID,
            [288, 192, 208],
        )?;
        SendMessageW(
            mode,
            CB_SETCURSEL,
            JumpRule::global_mode(cfg) as usize - 1,
            0,
        );
        self.fields.push(Field {
            hwnd: mode,
            key: MODE,
            kind: Kind::JumpMode,
        });
        self.check(cfg, PROTECT, PROTECT, true, [520, 192, 207])?;

        self.section("应用程序独立跳转规则", 222)?;
        let list = self.control(
            WC_LISTVIEWW,
            "",
            WS_TABSTOP
                | WS_BORDER
                | LVS_REPORT
                | LVS_SINGLESEL
                | LVS_SHOWSELALWAYS
                | LVS_NOSORTHEADER,
            LIST,
            [176, LIST_TOP, 551, 103],
        )?;
        let style = LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER | LVS_EX_LABELTIP;
        SendMessageW(list, LVM_SETEXTENDEDLISTVIEWSTYLE, 0, style as isize);
        for (i, title) in ["进程名称", "窗口标题（可选）", "跳转方式", "启用"]
            .iter()
            .enumerate()
        {
            let mut title = wide(title);
            let column = LVCOLUMNW {
                mask: LVCF_TEXT | LVCF_WIDTH,
                pszText: title.as_mut_ptr(),
                ..Default::default()
            };
            ensure!(
                SendMessageW(list, LVM_INSERTCOLUMNW, i, &column as *const _ as isize) >= 0,
                "无法创建独立跳转规则列表。"
            );
        }
        self.fields.push(Field {
            hwnd: list,
            key: JUMP_RULES,
            kind: Kind::Lines,
        });
        self.button("增加", ADD, [176, 357, 88, 27])?;
        self.button("编辑", EDIT, [272, 357, 88, 27])?;
        self.button("删除", DELETE, [368, 357, 88, 27])?;
        self.button("启用 / 停用", TOGGLE, [464, 357, 120, 27])?;
        self.button("点选窗口", PICK, [592, 357, 135, 27])?;
        self.label(
            "同一进程优先匹配最长的窗口标题，再用仅进程规则；未匹配时用全局方式。",
            [176, 387, 551, 22],
        )?;
        for (i, line) in cfg.lines(JUMP_RULES).enumerate() {
            // Keep one list row per INI entry, including old or damaged entries,
            // so editing a later rule cannot overwrite the wrong line.
            match JumpRule::parse(line) {
                Ok(rule) => show_row(list, i, true, cells(&rule))?,
                Err(_) => show_row(list, i, true, ["格式错误", line, "请在高级配置中修正", "—"])?,
            }
        }
        sync_actions(self.hwnd, list);
        Ok(())
    }

    pub(super) unsafe fn jump_action(
        &mut self,
        draft: &mut Config,
        action: i32,
        picked: Option<crate::Target>,
    ) -> Result<()> {
        let list = self.input(JUMP_RULES);
        if list.is_null() {
            return Ok(());
        }
        let adding = matches!(action, ADD | PICK);
        let index = if adding {
            draft.lines(JUMP_RULES).count()
        } else if let Some(index) = selected(list) {
            index
        } else {
            return Ok(());
        };
        let updated = if action == DELETE {
            None
        } else {
            let mut rule = if adding {
                let (exe, title) = picked.map(|t| (t.exe, t.title)).unwrap_or_default();
                JumpRule {
                    exe,
                    title,
                    mode: selected_mode(self.input(MODE))?,
                    enabled: true,
                }
            } else {
                let line = draft
                    .lines(JUMP_RULES)
                    .nth(index)
                    .ok_or_else(|| anyhow::anyhow!("所选规则已改变，请重新选择。"))?;
                JumpRule::parse(line).map_err(|e| {
                    anyhow::anyhow!(
                        "第 {} 条独立跳转规则：{e}\r\n请在「高级配置」中修正，或删除该条规则。",
                        index + 1
                    )
                })?
            };
            loop {
                if action == TOGGLE {
                    rule.enabled = !rule.enabled;
                    if !rule.enabled {
                        break;
                    }
                } else {
                    let Some(edited) = jump_editor::edit(self.hwnd, &rule, adding)? else {
                        return Ok(());
                    };
                    rule = edited;
                }
                let duplicate = draft.lines(JUMP_RULES).enumerate().position(|(i, line)| {
                    i != index && JumpRule::parse(line).is_ok_and(|r| r.same_target(&rule))
                });
                let Some(other) = duplicate else { break };
                let message = format!(
                    "第 {} 条规则已使用相同的进程和窗口标题。请编辑已有规则或更改匹配条件。",
                    other + 1
                );
                if action == TOGGLE {
                    bail!(message);
                }
                self.error(&message);
            }
            Some(rule)
        };
        let mut lines: Vec<_> = draft.lines(JUMP_RULES).map(str::to_owned).collect();
        if let Some(rule) = updated {
            show_row(list, index, adding, cells(&rule))?;
            if adding {
                lines.push(rule.line());
            } else {
                lines[index] = rule.line();
            }
        } else {
            ensure!(
                SendMessageW(list, LVM_DELETEITEM, index, 0) != 0,
                "无法删除所选规则。"
            );
            lines.remove(index);
        }
        let before = draft.text();
        draft.set_lines(JUMP_RULES, &lines);
        self.edits.checkpoint(self.page, self.group, before, draft);
        self.sync_undo();
        resize_columns(list, self.scale);
        if !lines.is_empty() {
            let row = index.min(lines.len() - 1);
            let state = LVIS_SELECTED | LVIS_FOCUSED;
            let item = LVITEMW {
                state,
                stateMask: state,
                ..Default::default()
            };
            SendMessageW(list, LVM_SETITEMSTATE, row, &item as *const _ as isize);
            SendMessageW(list, LVM_ENSUREVISIBLE, row, 0);
        }
        sync_actions(self.hwnd, list);
        SetFocus(list);
        Ok(())
    }
}

fn cells(rule: &JumpRule) -> [&str; 4] {
    [
        &rule.exe,
        if rule.title.is_empty() {
            "不限"
        } else {
            &rule.title
        },
        JUMP_MODES[rule.mode as usize - 1],
        if rule.enabled { "是" } else { "否" },
    ]
}

unsafe fn show_row(list: HWND, row: usize, insert: bool, cells: [&str; 4]) -> Result<()> {
    for (column, text) in cells.iter().enumerate() {
        let mut text = wide(text);
        let item = LVITEMW {
            mask: LVIF_TEXT,
            iItem: row as i32,
            iSubItem: column as i32,
            pszText: text.as_mut_ptr(),
            ..Default::default()
        };
        let ptr = &item as *const _ as isize;
        let ok = if insert && column == 0 {
            SendMessageW(list, LVM_INSERTITEMW, 0, ptr) >= 0
        } else {
            SendMessageW(list, LVM_SETITEMTEXTW, row, ptr) != 0
        };
        ensure!(ok, "无法显示独立跳转规则。");
    }
    Ok(())
}

pub(super) unsafe fn resize_columns(list: HWND, scale: i32) {
    let mut client = RECT::default();
    GetClientRect(list, &mut client);
    let mode = (168 * scale + 48) / 96;
    let enabled = (58 * scale + 48) / 96;
    let free = client.right - mode - enabled;
    let exe = free * 43 / 100;
    for (i, width) in [exe, free - exe, mode, enabled].into_iter().enumerate() {
        if SendMessageW(list, LVM_GETCOLUMNWIDTH, i, 0) != width as isize {
            SendMessageW(list, LVM_SETCOLUMNWIDTH, i, width as isize);
        }
    }
}

unsafe fn selected(list: HWND) -> Option<usize> {
    SendMessageW(list, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize)
        .try_into()
        .ok()
}

unsafe fn sync_actions(hwnd: HWND, list: HWND) {
    let enabled = selected(list).is_some();
    for id in [EDIT, DELETE, TOGGLE] {
        EnableWindow(GetDlgItem(hwnd, id), enabled as i32);
    }
}

pub(super) unsafe fn notify(hwnd: HWND, lp: LPARAM) -> isize {
    let header = &*(lp as *const NMHDR);
    match header.code {
        LVN_ITEMCHANGED => sync_actions(hwnd, header.hwndFrom),
        NM_DBLCLK if (*(lp as *const NMITEMACTIVATE)).iItem >= 0 => {
            PostMessageW(hwnd, ACTION, EDIT as usize, 0);
        }
        _ => {}
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_mode_preserves_legacy_overrides_and_manual_history_on_apply() {
        let original = Config::from_text(
            "[基础配置]\n自动跳转到文件管理器路径 = 是\n自动跳转到默认路径=1\n历史路径设为默认路径=true\n默认路径=D:\\固定",
        );
        let mut draft = original.clone();
        set_auto_mode(&mut draft, 1).unwrap();
        assert_eq!(draft.text(), original.text());

        let fields = [Field {
            hwnd: null_mut(),
            key: AUTO_KEYS[0],
            kind: Kind::AutoJump,
        }];
        set_auto_mode(&mut draft, 0).unwrap();
        let saved = edits::project(&original, &draft, &fields);
        assert_eq!(auto_mode(&saved), 0);
        assert_eq!(saved.get(AUTO_KEYS[2], ""), "true");

        set_auto_mode(&mut draft, 2).unwrap();
        assert_eq!(auto_mode(&draft), 2);
        set_auto_mode(&mut draft, 1).unwrap();
        assert!(draft.on(AUTO_KEYS[2], false));
        set_auto_mode(&mut draft, 3).unwrap();
        let fixed = edits::project(&saved, &draft, &fields);
        assert_eq!(auto_mode(&fixed), 3);
        assert_eq!(fixed.get("默认路径", ""), r"D:\固定");
        assert_eq!(
            edits::project(&fixed, &original, &fields).text(),
            original.text()
        );
    }

    #[test]
    fn advanced_rules_reserve_disabled_targets_but_allow_title_overrides() {
        let text = "[基础配置]\n跳转方式=3\n[独立跳转规则]\n开启 | 6 | 进程=QQ.exe\n关闭 | 3 | 进程=qq.exe | 标题=打开";
        let cfg = Config::from_text(text);
        assert_eq!(JumpRule::global_mode(&cfg), 3);
        validate(&cfg, text).unwrap();
        let duplicate = format!("{text}\n开启 | 4 | 进程=QQ.EXE | 标题=打开");
        let error = validate(&Config::from_text(&duplicate), &duplicate).unwrap_err();
        assert!(error.to_string().contains("第 3 条与第 2 条"));
    }

    #[test]
    fn advanced_rules_reject_hidden_sections_and_invalid_modes() {
        for text in [
            "[基础配置]\n跳转方式=6",
            "[基础配置]\n[独立跳转规则]\n关闭 | 0 | 进程=QQ.exe",
            "[基础配置]\n[独立跳转规则]\n开启 | 7 | 进程=QQ.exe",
            "[基础配置]\n[独立跳转规则]\n[独立跳转规则]\n开启 | 4 | 进程=QQ.exe",
        ] {
            assert!(validate(&Config::from_text(text), text).is_err(), "{text}");
        }
    }
}
