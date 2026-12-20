use super::*;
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
        if i == 1 {
            for (index, (name, _)) in groups.iter().enumerate().skip(5) {
                buttons.push(Button {
                    text: name.clone(),
                    command: Command::Group(index),
                });
            }
        }
    }
    buttons
}

pub(super) fn title(entry: &Entry) -> &str {
    if !entry.alias.is_empty() {
        return &entry.alias;
    }
    let trimmed = entry.path.trim_end_matches(['\\', '/']);
    let name = trimmed.rsplit(['\\', '/']).next().unwrap_or_default();
    if name.is_empty() || name.ends_with(':') {
        &entry.path
    } else {
        name
    }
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
    pub status: Option<String>,
    // Rows borrow their data by index. The group immediately after the configured
    // groups holds the current Everything response and is never a selectable tab.
    rows: Vec<(usize, usize)>,
    seen: HashMap<String, usize>,
    external: Vec<Entry>,
}

impl Model {
    pub fn new(cfg: &Config, groups: Groups) -> Self {
        let start = cfg.get("初始文本框内容", "当前打开");
        let mut active = groups
            .iter()
            .position(|(name, _)| name.eq_ignore_ascii_case(start))
            .unwrap_or(0);
        if active == 0 && groups.len() > 1 && groups[0].1.is_empty() {
            active = 1;
        }
        let mut model = Self {
            cfg: cfg.clone(),
            buttons: buttons(cfg, &groups),
            active,
            groups,
            selected: None,
            query: String::new(),
            deadline: None,
            awaiting: false,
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

    pub fn get(&self, row: usize) -> Option<&Entry> {
        let &(group, i) = self.rows.get(row)?;
        if group == self.groups.len() {
            self.external.get(i)
        } else {
            self.groups.get(group)?.1.get(i)
        }
    }

    // The manager catalog already puts the active pane/tab first, independently
    // of the currently selected group, search result or highlighted row.
    pub fn active_path(&self) -> Option<&str> {
        self.groups
            .first()?
            .1
            .first()
            .map(|entry| entry.path.as_str())
    }

    pub fn path(&self) -> Option<&str> {
        self.get(self.selected.unwrap_or(0))
            .map(|entry| entry.path.as_str())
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
        self.cfg = cfg.clone();
        self.buttons = buttons(cfg, &groups);
        self.groups = groups;
        self.filter(keep.as_deref());
    }

    pub fn changed(&mut self, query: String) {
        if self.query == query {
            return;
        }
        self.query = query;
        self.awaiting = false;
        self.status = None;
        let delay = if self.query.is_empty() {
            0
        } else {
            self.cfg.num("搜索延迟", 50).max(0) as u64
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
        self.append_external();
        true
    }

    fn append_external(&mut self) {
        let group = self.groups.len();
        for (i, entry) in self.external.iter().enumerate() {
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
                self.rows
                    .extend((0..entries.len()).map(|i| (self.active, i)));
            }
        } else {
            let query = self.query.to_lowercase();
            let path_query = query.replace('/', "\\");
            // A path in 当前打开 can also appear with an alias in 常用路径. Keep
            // the original order while preferring the row with a meaningful alias.
            for (g, (_, entries)) in self.groups.iter().enumerate() {
                for (i, entry) in entries.iter().enumerate() {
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
