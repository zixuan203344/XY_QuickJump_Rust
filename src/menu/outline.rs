use super::{computer, Command};
use crate::{
    config::{Config, Entry},
    items::custom_slots,
    quick_menu::{Kind, Layout, ALIGN},
    Groups, Target,
};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Row {
    pub label: String,
    pub path: Option<String>,
    pub key: Option<char>,
    pub icon: bool,
    pub checked: bool,
    pub divider: bool,
    pub children: Vec<Row>,
    pub action: Option<Command>,
    pub source: usize,
}

// Allocate automatic shortcuts only after filtering empty sources. Explicit
// shortcuts anywhere on this level take precedence, including later rows.
fn assign_keys(rows: &mut [Row]) {
    let mut used = [false; 128];
    for row in rows.iter_mut() {
        if let Some(key) = row.key {
            if std::mem::replace(&mut used[key as usize], true) {
                row.key = None;
            }
        }
    }
    let mut free = "1234567890ABCDEFGHIJKLMNOPQRSTUVWXYZ"
        .chars()
        .filter(|&c| !used[c as usize]);
    for row in rows {
        if row.key.is_none() && matches!(row.action, Some(Command::Choose(_))) {
            row.key = free.next();
        }
    }
}

struct Catalog<'a> {
    cfg: &'a Config,
    groups: &'a Groups,
    target: Option<&'a Target>,
    global: bool,
    aligned: bool,
    icons: bool,
    only: bool,
    first: bool,
}

impl Catalog<'_> {
    fn entries(&self, kind: Kind) -> &[Entry] {
        let common = &self.groups[1].1;
        let split = common
            .len()
            .min(self.cfg.num("常用路径最多显示数量", 9).max(0) as usize);
        match kind {
            Kind::Current => &self.groups[0].1,
            Kind::Common => &common[..split],
            Kind::Extra => &common[split..],
            Kind::History => &self.groups[2].1,
            Kind::Opus => &self.groups[4].1,
            Kind::Custom(slot) => custom_slots(self.cfg)
                .position(|i| i == slot as usize)
                .and_then(|i| self.groups.get(i + 5))
                .map_or(&[], |g| g.1.as_slice()),
            _ => &[],
        }
    }

    fn paths<'a>(
        &self,
        rows: &mut Vec<Row>,
        entries: &'a [Entry],
        source: usize,
        key: Option<char>,
        names: &mut HashMap<&'a str, usize>,
    ) {
        rows.reserve(entries.len());
        for (i, entry) in entries.iter().enumerate() {
            let label = if self.aligned {
                entry.title().to_owned()
            } else {
                entry.label(self.only, self.first, names).into_owned()
            };
            rows.push(Row {
                label,
                path: self.aligned.then(|| entry.path.clone()),
                icon: self.icons,
                key: if i == 0 { key } else { None },
                action: Some(Command::Choose(entry.path.clone())),
                source,
                ..Row::default()
            });
        }
    }

    fn command(&self, kind: Kind) -> Option<Command> {
        if self.global
            && matches!(
                kind,
                Kind::AutoDefault
                    | Kind::HistoryDefault
                    | Kind::AutoManager
                    | Kind::ShowDefault
                    | Kind::Include
                    | Kind::Exclude
                    | Kind::Unlist
                    | Kind::Block
                    | Kind::Info
            )
        {
            return None;
        }
        Some(match kind {
            Kind::Add => Command::Add(self.groups[0].1.first().map(|e| e.path.clone()).or_else(
                || {
                    if self.global {
                        None
                    } else {
                        self.target.and_then(|t| crate::dialog::current(t.hwnd))
                    }
                },
            )?),
            Kind::AutoDefault => Command::Toggle("自动跳转到默认路径"),
            Kind::HistoryDefault => Command::Toggle("历史路径设为默认路径"),
            Kind::AutoManager => Command::Toggle("自动跳转到文件管理器路径"),
            Kind::ShowDefault => Command::ShowDefault,
            Kind::Include => Command::Include,
            Kind::Exclude => Command::Exclude,
            Kind::Unlist => Command::Unlist,
            Kind::Block => Command::Block,
            Kind::Info => Command::Info,
            Kind::Settings => Command::Settings,
            Kind::Background if self.cfg.on("只保留核心后台", false) => {
                Command::Background(crate::CORE_MENU)
            }
            Kind::Reload => Command::Reload,
            Kind::Quit => Command::Quit,
            Kind::Close => Command::Close,
            _ => return None,
        })
    }

    fn level(&self, layout: &Layout, mut i: usize, end: usize) -> Vec<Row> {
        let mut rows: Vec<Row> = Vec::new();
        let mut names = HashMap::new();
        let drives = std::cell::OnceCell::new();
        while i < end {
            let source = i;
            let item = &layout.items[i];
            i = layout.end(source);
            if !item.visible {
                continue;
            }
            let mut row = Row {
                source,
                key: item.key,
                ..Row::default()
            };
            match item.kind {
                Kind::Divider => {
                    if rows.last().is_none_or(|r| r.divider) {
                        continue;
                    }
                    row.divider = true;
                    row.key = None;
                }
                Kind::Hint => {
                    let action = if self.global {
                        self.cfg.get("全局性菜单项功能", "复制到剪切板")
                    } else {
                        "跳转"
                    };
                    row.label = if item.title.is_empty() {
                        format!("{action}   ·   Shift 复制   Ctrl 打开")
                    } else {
                        item.title.clone()
                    };
                    row.key = None;
                }
                Kind::Submenu => {
                    row.children = self.level(layout, source + 1, i);
                    if row.children.is_empty() {
                        continue;
                    }
                    row.label = item.label(self.cfg).to_owned();
                }
                kind if kind.is_source() => {
                    let entries = if kind == Kind::Computer {
                        drives
                            .get_or_init(|| {
                                if self.target.is_none() {
                                    vec![Entry::plain(r"C:\".into()), Entry::plain(r"D:\".into())]
                                } else {
                                    computer()
                                }
                            })
                            .as_slice()
                    } else {
                        self.entries(kind)
                    };
                    if entries.is_empty() {
                        continue;
                    }
                    if item.inline {
                        if !item.title.is_empty() {
                            rows.push(Row {
                                source,
                                label: item.title.clone(),
                                ..Row::default()
                            });
                        }
                        self.paths(&mut rows, entries, source, item.key, &mut names);
                        continue;
                    }
                    row.label = item.label(self.cfg).to_owned();
                    self.paths(
                        &mut row.children,
                        entries,
                        source,
                        None,
                        &mut HashMap::new(),
                    );
                    assign_keys(&mut row.children);
                }
                kind => {
                    let Some(command) = self.command(kind) else {
                        continue;
                    };
                    if let Command::Toggle(key) = &command {
                        row.checked = self.cfg.on(key, false);
                    }
                    row.label = item.label(self.cfg).to_owned();
                    row.action = Some(command);
                }
            }
            rows.push(row);
        }
        if rows.last().is_some_and(|r| r.divider) {
            rows.pop();
        }
        assign_keys(&mut rows);
        rows
    }
}

pub(super) fn build(
    cfg: &Config,
    groups: &Groups,
    global: bool,
    target: Option<&Target>,
) -> Vec<Row> {
    let layout = Layout::load(cfg);
    let catalog = Catalog {
        cfg,
        groups,
        global,
        target,
        aligned: cfg.on(ALIGN, false),
        icons: cfg.on("是否加载图标", true),
        only: cfg.on("只显示文件夹名", false),
        first: cfg.on("文件夹名显示在前", false),
    };
    let mut rows = catalog.level(&layout, 0, layout.items.len());
    if rows.is_empty() {
        rows.push(Row {
            source: usize::MAX,
            label: "没有可显示的菜单项".into(),
            ..Row::default()
        });
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    fn data() -> Groups {
        let mut data = vec![(String::new(), vec![]); 6];
        data[1].1 = vec![
            Entry::plain(r"C:\one\A&B".into()),
            Entry::plain(r"D:\two\A&B".into()),
        ];
        data[5].1 = vec![Entry {
            path: r"D:\weekly".into(),
            alias: "周报".into(),
        }];
        data
    }
    #[test]
    fn aligned_paths_keep_real_targets_even_with_short_names_and_hidden_panel_tabs() {
        let cfg=Config::from_text("[基础配置]\n两段式对齐=开启\n只显示文件夹名=开启\n是否加载图标=关闭\n自定义_常用路径=0\n常用路径开关3=1\n常用路径名称3=工作");
        let groups = data();
        let rows = build(&cfg, &groups, false, None);
        let dirs: Vec<_> = rows.iter().filter(|r| r.path.is_some()).collect();
        assert_eq!(dirs.len(), 2);
        for (row, entry) in dirs.iter().zip(&groups[1].1) {
            assert!(!row.icon);
            assert_eq!(row.label, "A&B");
            assert_eq!(row.path.as_ref(), Some(&entry.path));
            assert!(matches!(&row.action,Some(Command::Choose(p)) if p==&entry.path));
        }
        let group = rows.iter().find(|r| r.label == "工作").unwrap();
        assert_eq!(group.key, Some('B'));
        let work = &group.children[0];
        assert_eq!(work.label, "周报");
        assert_eq!(work.path.as_deref(), Some(r"D:\weekly"));
    }
    #[test]
    fn dynamic_rows_skip_reserved_letters_and_omit_empty_submenus_and_dividers() {
        let cfg=Config::from_text("[基础配置]\n只显示文件夹名=开启\n[快捷菜单]\n0|1|分隔线||0|\n0|1|常用||1|\n0|1|历史|H|0|\n0|1|分隔线||0|\n0|1|分隔线||0|\n0|1|关闭|1|0|完成\n0|1|分隔线||0|");
        let rows = build(&cfg, &data(), false, None);
        assert_eq!(rows.len(), 4);
        assert!(rows[0].icon);
        assert_eq!(rows[1].label, "A&B (2)");
        assert_eq!(rows[0].key, Some('2'));
        assert_eq!(rows[1].key, Some('3'));
        assert!(rows[2].divider);
        assert_eq!(rows[3].key, Some('1'));
    }
}
