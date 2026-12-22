use super::*;
use crate::items::Overrides;
use crate::sources::everything::Status;
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Command {
    Group(usize),
    Paste,
    More,
}

pub(super) struct Button {
    pub text: String,
    pub command: Command,
}

pub(super) fn buttons(cfg: &Config, groups: &Groups) -> Vec<Button> {
    let mut buttons = Vec::new();
    for (i, (key, label)) in [
        ("当前打开", "当前"),
        ("常用路径", "常用"),
        ("历史打开", "历史"),
        ("全部路径", "全部"),
        ("do收藏夹", "dopus"),
        ("粘贴", "粘贴"),
        ("更多", "更多"),
    ]
    .into_iter()
    .enumerate()
    {
        // Custom groups follow 常用 in the strip, but have independent switches.
        if i == 2 {
            for (index, (name, _)) in groups.iter().enumerate().skip(5) {
                buttons.push(Button {
                    text: name.clone(),
                    command: Command::Group(index),
                });
            }
        }
        if !cfg.on(&format!("自定义_{key}"), true) || (i < 5 && i >= groups.len()) {
            continue;
        }
        if i == 4 && (!cfg.on("DO的收藏夹", true) || groups[i].1.is_empty()) {
            continue;
        }
        buttons.push(Button {
            text: cfg.get(&format!("自定义_{key}_文本"), label).to_owned(),
            command: match i {
                5 => Command::Paste,
                6 => Command::More,
                _ => Command::Group(i),
            },
        });
    }
    buttons
}

pub(super) fn visible_group(buttons: &[Button], preferred: usize) -> usize {
    let mut first = None;
    for button in buttons {
        if let Command::Group(g) = button.command {
            if g == preferred {
                return g;
            }
            first.get_or_insert(g);
        }
    }
    // Hiding every tab must not disable the list or its cross-group search.
    first.unwrap_or(preferred)
}

pub(super) struct Model {
    pub cfg: Config,
    pub groups: Groups,
    pub buttons: Vec<Button>,
    pub active: usize,
    pub selected: Option<usize>,
    pub query: String,
    pub deadline: Option<Instant>,
    pub awaiting: bool,
    pub(super) loading_current: bool,
    pub status: Option<String>,
    // Rows borrow their data by index. The group immediately after the configured
    // groups holds the current Everything response and is never a selectable tab.
    rows: Vec<(usize, usize)>,
    seen: HashMap<String, usize>,
    external: Vec<Entry>,
    overrides: Overrides,
}

impl Model {
    fn initial_group(cfg: &Config, groups: &Groups, overrides: &Overrides) -> usize {
        let start = cfg.get("初始文本框内容", "当前打开");
        let mut active = groups
            .iter()
            .position(|(name, _)| name.eq_ignore_ascii_case(start))
            .unwrap_or(0);
        if active == 0
            && groups.len() > 1
            && groups[0].1.is_empty()
            && overrides.added(0).is_empty()
        {
            active = 1;
        }
        active
    }

    pub fn new(cfg: &Config, groups: Groups) -> Self {
        Self::with_sources(cfg, groups, false)
    }

    pub(super) fn loading(cfg: &Config, groups: Groups) -> Self {
        Self::with_sources(cfg, groups, true)
    }

    fn with_sources(cfg: &Config, groups: Groups, pending: bool) -> Self {
        let overrides = Overrides::load(cfg, &groups, &[]);
        let buttons = buttons(cfg, &groups);
        // A scan in flight is not evidence that no manager is open. Avoid
        // flashing Favorites and then replacing the row under the pointer.
        let waiting = pending
            && groups.first().is_some_and(|(name, items)| {
                items.is_empty()
                    && cfg
                        .get("初始文本框内容", "当前打开")
                        .eq_ignore_ascii_case(name)
            })
            && overrides.added(0).is_empty();
        let initial = if waiting {
            0
        } else {
            Self::initial_group(cfg, &groups, &overrides)
        };
        let active = visible_group(&buttons, initial);
        let mut model = Self {
            overrides,
            cfg: cfg.clone(),
            buttons,
            active,
            groups,
            selected: None,
            query: String::new(),
            deadline: None,
            awaiting: false,
            loading_current: waiting && active == 0,
            status: None,
            rows: Vec::new(),
            seen: HashMap::new(),
            external: Vec::new(),
        };
        model.filter(None);
        model
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    fn original(&self, (group, i): (usize, usize)) -> Option<&Entry> {
        if group == self.groups.len() {
            self.external.get(i)
        } else {
            let entries = &self.groups.get(group)?.1;
            if i < entries.len() {
                entries.get(i)
            } else {
                self.overrides.added(group).get(i - entries.len())
            }
        }
    }

    pub fn get(&self, row: usize) -> Option<&Entry> {
        let key = *self.rows.get(row)?;
        self.overrides.resolve(key, self.original(key)?)
    }

    pub fn item(&self, row: usize) -> Option<Item> {
        let key = *self.rows.get(row)?;
        let source = Source::from_index(&self.cfg, key.0, self.groups.len())?;
        let original = self.original(key)?;
        Some(Item {
            source,
            shown: self.overrides.resolve(key, original)?.clone(),
            original: (matches!(source, Source::Live(_))
                && self.groups.get(key.0).is_none_or(|g| key.1 < g.1.len()))
            .then(|| original.path.clone()),
        })
    }

    pub fn has_live_path(&self, source: Source, path: &str) -> bool {
        let key = crate::config::identity(path);
        self.groups.iter().enumerate().any(|(g, (_, entries))| {
            Source::from_index(&self.cfg, g, self.groups.len()) == Some(source)
                && entries
                    .iter()
                    .chain(self.overrides.added(g))
                    .enumerate()
                    .any(|(i, e)| {
                        self.overrides
                            .resolve((g, i), e)
                            .is_some_and(|row| crate::config::identity(&row.path) == key)
                    })
        })
    }

    // The manager catalog already puts the active pane/tab first, independently
    // of the currently selected group, search result or highlighted row.
    pub fn active_entry(&self) -> Option<&Entry> {
        self.groups.first()?.1.first()
    }

    pub fn active_path(&self) -> Option<&str> {
        self.active_entry().map(|entry| entry.path.as_str())
    }

    pub fn path(&self) -> Option<&str> {
        self.get(self.selected.unwrap_or(0))
            .map(|entry| entry.path.as_str())
    }

    pub(super) fn cancel_initial(&mut self) {
        self.loading_current = false;
    }

    pub(super) fn finish_initial(&mut self, entries: &[Entry]) -> bool {
        let waiting = std::mem::take(&mut self.loading_current);
        if waiting && entries.is_empty() {
            self.active = visible_group(
                &self.buttons,
                Self::initial_group(&self.cfg, &self.groups, &self.overrides),
            );
            self.filter(None);
            return true;
        }
        self.update_current(entries)
    }

    // Update only the dynamic group and its derived union. Do not reset the
    // active tab, pending search, Everything response or keyboard selection.
    pub(super) fn update_current(&mut self, entries: &[Entry]) -> bool {
        if self.groups[0].1 == entries {
            return false;
        }
        let keep = self
            .selected
            .and_then(|i| self.get(i))
            .map(|e| e.path.clone());
        entries.clone_into(&mut self.groups[0].1);
        crate::availability::populate_all(&mut self.groups);
        self.overrides = Overrides::load(&self.cfg, &self.groups, &self.external);
        self.filter(keep.as_deref());
        true
    }

    pub fn update(&mut self, cfg: &Config, groups: Groups) {
        let keep = self
            .selected
            .and_then(|i| self.get(i))
            .map(|e| e.path.clone());
        if self.active >= 5 {
            let name = &self.groups[self.active].0;
            self.active = groups
                .iter()
                .enumerate()
                .skip(5)
                .find(|(_, g)| &g.0 == name)
                .map_or(1, |(i, _)| i);
        }
        if self.active >= groups.len() {
            self.active = 0;
        }
        if !self.query.is_empty() && !crate::sources::everything::same_settings(cfg, &self.cfg) {
            self.external.clear();
            self.awaiting = false;
            self.status = None;
            self.deadline = Some(Instant::now());
        }
        self.overrides = Overrides::load(cfg, &groups, &self.external);
        let initial_changed =
            self.cfg.get("初始文本框内容", "当前打开") != cfg.get("初始文本框内容", "当前打开");
        if initial_changed {
            self.cancel_initial();
            self.active = Self::initial_group(cfg, &groups, &self.overrides);
        }
        self.cfg.clone_from(cfg);
        self.buttons = buttons(cfg, &groups);
        self.groups = groups;
        self.active = visible_group(&self.buttons, self.active);
        self.filter(if initial_changed && self.query.is_empty() {
            None
        } else {
            keep.as_deref()
        });
    }

    pub fn changed(&mut self, query: String) {
        if self.query == query {
            return;
        }
        self.cancel_initial();
        self.query = query;
        self.awaiting = false;
        self.status = None;
        let delay = if self.query.is_empty() {
            0
        } else {
            self.cfg.num("搜索延迟", 200).max(0) as u64
        };
        self.deadline = Some(Instant::now() + Duration::from_millis(delay));
    }

    pub fn search(&mut self) {
        self.deadline = None;
        self.external.clear();
        self.awaiting = !self.query.is_empty() && self.cfg.on("启用ev进行搜索", true);
        self.status = (!self.awaiting && !self.query.is_empty())
            .then(|| "Everything 已关闭 · 本地搜索".to_owned());
        self.filter(None);
    }

    pub fn results(
        &mut self,
        query: &str,
        rows: Vec<Entry>,
        status: Status,
        elapsed: Duration,
    ) -> bool {
        if !self.awaiting || self.query != query {
            return false;
        }
        self.awaiting = false;
        let state = match status {
            Status::Connected => "已连接",
            Status::Unavailable => "未连接 · 仅本地",
            Status::MissingSdk => "SDK 不可用 · 仅本地",
            Status::Timeout => "超时 · 仅本地",
            Status::Failed => "查询失败 · 仅本地",
        };
        self.status = Some(format!("Everything {state} · {} ms", elapsed.as_millis()));
        self.external = rows;
        self.overrides = Overrides::load(&self.cfg, &self.groups, &self.external);
        self.append_external();
        true
    }

    fn append_external(&mut self) {
        let group = self.groups.len();
        for (i, original) in self.external.iter().enumerate() {
            let Some(entry) = self.overrides.resolve((group, i), original) else {
                continue;
            };
            let key = crate::config::identity(&entry.path);
            if !key.is_empty() && !self.seen.contains_key(&key) {
                self.seen.insert(key, self.rows.len());
                self.rows.push((group, i));
            }
        }
    }

    fn filter(&mut self, keep: Option<&str>) {
        self.rows.clear();
        self.seen.clear();
        self.selected = None;
        if self.query.is_empty() {
            if let Some((_, entries)) = self.groups.get(self.active) {
                self.rows.extend(
                    entries
                        .iter()
                        .chain(self.overrides.added(self.active))
                        .enumerate()
                        .filter_map(|(i, e)| {
                            let key = (self.active, i);
                            self.overrides.resolve(key, e).map(|_| key)
                        }),
                );
            }
        } else {
            let query = self.query.to_lowercase();
            let path_query = query.replace('/', "\\");
            // A path in 当前打开 can also appear with an alias in 常用路径. Keep
            // the original order while preferring the row with a meaningful alias.
            for (g, (_, entries)) in self.groups.iter().enumerate() {
                // 全部 is a derived union, not an independent search source.
                // Resolving to it would mask a custom group's real slot.
                for (i, original) in entries.iter().chain(self.overrides.added(g)).enumerate() {
                    if g == 3 && i < entries.len() {
                        continue;
                    }
                    let Some(entry) = self.overrides.resolve((g, i), original) else {
                        continue;
                    };
                    let path = crate::config::identity(&entry.path);
                    if path.is_empty()
                        || (!path.contains(&path_query)
                            && (entry.alias.is_empty()
                                || !entry.alias.to_lowercase().contains(&query)))
                    {
                        continue;
                    }
                    let index = *self.seen.entry(path).or_insert(self.rows.len());
                    if index == self.rows.len() {
                        self.rows.push((g, i));
                    } else if !entry.alias.is_empty()
                        && self.get(index).is_some_and(|old| old.alias.is_empty())
                    {
                        self.rows[index] = (g, i);
                    }
                }
            }
            if self.deadline.is_none() {
                self.append_external();
            }
        }
        if let Some(path) = keep {
            self.selected = (0..self.len()).find(|&i| self.get(i).is_some_and(|e| e.path == path));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, alias: &str) -> Entry {
        Entry {
            path: path.into(),
            alias: alias.into(),
        }
    }

    #[test]
    fn first_scan_waits_for_current_and_falls_back_only_when_really_empty() {
        let cfg = Config::from_text("[基础配置]\n启用ev进行搜索=关闭");
        let mut groups = vec![(String::new(), Vec::new()); 5];
        groups[0].0 = "当前打开".into();
        groups[1] = ("常用路径".into(), vec![entry(r"C:\favorite", "")]);
        let make = || Model::loading(&cfg, groups.clone());
        let mut empty = make();
        assert_eq!(empty.path(), None);
        assert!(empty.finish_initial(&[]));
        assert_eq!(empty.path(), Some(r"C:\favorite"));
        let mut current = make();
        current.finish_initial(&[entry(r"D:\manager", "")]);
        assert_eq!(current.path(), Some(r"D:\manager"));
        let mut manual = make();
        manual.cancel_initial();
        manual.finish_initial(&[]);
        assert_eq!(manual.active, 0);
        let mut searching = make();
        searching.changed("manager".into());
        searching.search();
        searching.finish_initial(&[entry(r"D:\manager", "")]);
        assert_eq!(searching.query, "manager");
        assert_eq!(searching.path(), Some(r"D:\manager"));
    }

    #[test]
    fn hiding_common_preserves_custom_groups_and_search_without_tabs() {
        let mut cfg = Config::from_text(
            "[基础配置]\n初始文本框内容=常用路径\n常用路径开关1=开启\n启用ev进行搜索=关闭",
        );
        let mut groups = vec![(String::new(), Vec::new()); 6];
        groups[1] = ("常用路径".into(), vec![entry(r"D:\work", "")]);
        groups[5] = ("项目".into(), vec![entry(r"C:\project", "")]);
        let mut model = Model::new(&cfg, groups.clone());
        assert_eq!(model.path(), Some(r"D:\work"));

        cfg.set("自定义_当前打开", "关闭");
        cfg.set("自定义_常用路径", "关闭");
        model.update(&cfg, groups.clone());
        assert!(model.buttons.iter().any(|b| b.command == Command::Group(5)));
        assert_eq!(model.path(), Some(r"C:\project"));
        assert_eq!(Model::new(&cfg, groups.clone()).active, 5);

        groups.pop();
        cfg.set("常用路径开关1", "关闭");
        for key in ["自定义_历史打开", "自定义_全部路径"] {
            cfg.set(key, "关闭");
        }
        model.update(&cfg, groups);
        assert!(!model
            .buttons
            .iter()
            .any(|b| matches!(b.command, Command::Group(_))));
        model.changed("work".into());
        model.search();
        assert_eq!(model.path(), Some(r"D:\work"));
    }

    #[test]
    fn search_edits_the_matching_custom_slot_not_the_union_or_active_tab() {
        let cfg = Config::from_text("[基础配置]\n常用路径开关4=开启");
        let mut groups = vec![(String::new(), Vec::new()); 6];
        groups[0].1.push(entry(r"D:\work", ""));
        groups[5].1.push(entry(r"D:\work", "项目"));
        crate::availability::populate_all(&mut groups);
        let mut model = Model::new(&cfg, groups);
        model.changed("work".into());
        model.search();
        let selected = model.item(0).unwrap();
        assert_eq!(selected.source, Source::Favorite(4));
        assert_eq!(selected.shown.alias, "项目");
    }

    #[test]
    fn local_edits_do_not_change_the_manager_or_the_same_path_in_history() {
        let cfg = Config::from_text(
            "[基础配置]\n[分组条目调整]\n当前打开\tD:\\work\tC:\\new\t新名\n全部路径\tD:\\work",
        );
        let mut groups = vec![(String::new(), Vec::new()); 5];
        groups[0].1.push(entry(r"D:\work", ""));
        groups[2].1.push(entry(r"D:\work", ""));
        crate::availability::populate_all(&mut groups);
        let mut model = Model::new(&cfg, groups);
        assert_eq!(model.active_path(), Some(r"D:\work"));
        assert_eq!(model.path(), Some(r"C:\new"));
        assert_eq!(model.item(0).unwrap().original.as_deref(), Some(r"D:\work"));
        model.active = 3;
        model.search();
        assert_eq!(model.len(), 0);
        model.active = 2;
        model.search();
        assert_eq!(model.path(), Some(r"D:\work"));
    }

    #[test]
    fn added_current_rows_survive_refresh_without_becoming_the_manager_path() {
        let cfg = Config::from_text("[基础配置]\n[分组条目调整]\n当前打开\t+\tD:\\extra\t手动添加");
        let mut groups = vec![(String::new(), vec![]); 5];
        let mut model = Model::new(&cfg, groups.clone());
        assert_eq!(model.active_path(), None);
        assert_eq!(model.get(0).unwrap().alias, "手动添加");
        groups[0].1.push(entry(r"D:\extra", ""));
        model.update(&cfg, groups);
        assert_eq!(model.len(), 1);
        assert_eq!(model.item(0).unwrap().original, None);
        assert_eq!(model.active_path(), Some(r"D:\extra"));
    }

    #[test]
    fn live_refresh_reorders_current_and_union_without_stealing_a_selection_or_search() {
        let cfg = Config::from_text("[基础配置]\n启用ev进行搜索=关闭");
        let mut groups = vec![(String::new(), Vec::new()); 5];
        groups[0] = (
            "当前打开".into(),
            vec![entry(r"D:\keep", ""), entry(r"D:\closed", "")],
        );
        groups[1] = ("常用路径".into(), vec![entry(r"D:\favorite", "")]);
        let mut model = Model::new(&cfg, groups);
        model.selected = Some(0);
        let incoming = [entry(r"D:\new", ""), entry(r"D:\keep", "")];
        assert!(model.update_current(&incoming));
        assert_eq!(model.active_path(), Some(r"D:\new"));
        assert_eq!(model.selected, Some(1));
        assert_eq!(model.path(), Some(r"D:\keep"));
        assert!(!model.update_current(&incoming));
        model.active = 3;
        model.changed("new".into());
        model.search();
        assert_eq!(model.len(), 1);
        model.update_current(&[entry(r"D:\other", "")]);
        assert_eq!(model.active, 3);
        assert_eq!(model.query, "new");
        assert_eq!(model.len(), 0);
        model.changed(String::new());
        model.search();
        assert_eq!(model.get(0).unwrap().path, r"D:\other");
        assert_eq!(model.get(1).unwrap().path, r"D:\favorite");
        assert_eq!(model.len(), 2);
    }

    #[test]
    fn live_apply_switches_the_start_group_only_when_it_changes() {
        let mut cfg = Config::from_text("[基础配置]\n初始文本框内容=当前打开");
        let groups = vec![
            ("当前打开".into(), vec![entry(r"D:\active", "")]),
            ("常用路径".into(), vec![entry(r"D:\favorite", "")]),
            ("历史打开".into(), vec![entry(r"D:\history", "")]),
        ];
        let mut model = Model::new(&cfg, groups.clone());
        model.active = 2;
        model.search();
        cfg.set("界面风格", "经典");
        model.update(&cfg, groups.clone());
        assert_eq!(model.path(), Some(r"D:\history"));
        cfg.set("初始文本框内容", "常用路径");
        model.update(&cfg, groups.clone());
        assert_eq!(model.path(), Some(r"D:\favorite"));
        model.changed("history".into());
        model.search();
        cfg.set("初始文本框内容", "当前打开");
        model.update(&cfg, groups);
        assert_eq!(model.query, "history");
        assert_eq!(model.path(), Some(r"D:\history"));
        assert_eq!(model.active, 0);
    }

    #[test]
    fn manager_button_ignores_selected_group_and_search() {
        let cfg = Config::from_text("[基础配置]\n初始文本框内容=常用路径");
        let mut model = Model::new(
            &cfg,
            vec![
                (
                    "当前打开".into(),
                    vec![entry(r"D:\active", ""), entry(r"C:\other", "")],
                ),
                ("常用路径".into(), vec![entry(r"C:\favorite", "")]),
            ],
        );
        assert_eq!(model.path(), Some(r"C:\favorite"));
        assert_eq!(model.active_path(), Some(r"D:\active"));
        model.changed("other".into());
        model.search();
        assert_eq!(model.path(), Some(r"C:\other"));
        assert_eq!(model.active_path(), Some(r"D:\active"));
        model.update(&cfg, vec![("当前打开".into(), vec![])]);
        assert_eq!(model.active_path(), None);
    }

    #[test]
    fn changing_sdk_drops_external_hits_and_requeries_the_current_text() {
        let mut cfg = Config::from_text("[基础配置]\n启用ev进行搜索=开启");
        let groups = vec![("当前打开".into(), vec![entry(r"C:\资料", "")])];
        let mut m = Model::new(&cfg, groups.clone());
        m.changed("资料".into());
        m.search();
        assert!(m.results(
            "资料",
            vec![entry(r"D:\资料", "")],
            Status::Connected,
            Duration::ZERO
        ));
        assert_eq!(m.len(), 2);
        cfg.set(
            crate::sources::everything::sdk::KEY,
            r"C:\搜索\Everything64.dll",
        );
        m.update(&cfg, groups);
        assert_eq!(m.len(), 1);
        assert_eq!(m.path(), Some(r"C:\资料"));
        assert!(m.deadline.is_some());
        assert!(!m.results(
            "资料",
            vec![entry(r"D:\资料", "")],
            Status::Connected,
            Duration::ZERO
        ));
    }

    #[test]
    fn stale_disk_results_do_not_replace_local_or_selected_paths() {
        let cfg = Config::from_text("[基础配置]\n启用ev进行搜索=开启\n");
        let mut m = Model::new(
            &cfg,
            vec![
                ("当前打开".into(), vec![]),
                ("常用路径".into(), vec![entry(r"D:\Reports", "年报")]),
            ],
        );
        assert_eq!(m.path(), Some(r"D:\Reports"));
        m.changed("旧词".into());
        m.search();
        m.changed("年报".into());
        assert!(!m.results(
            "旧词",
            vec![entry("错误", "")],
            Status::Timeout,
            Duration::from_secs(4)
        ));
        m.search();
        m.selected = Some(0);
        assert!(m.results(
            "年报",
            vec![entry("d:/reports/", ""), entry(r"E:\年报", "")],
            Status::Connected,
            Duration::from_millis(60)
        ));
        assert_eq!(m.len(), 2);
        assert_eq!(m.selected, Some(0));
        assert_eq!(m.get(0).unwrap().alias, "年报");
        m.changed(String::new());
        m.search();
        assert_eq!(m.len(), 1);
        assert_eq!(m.path(), Some(r"D:\Reports"));
    }
}
