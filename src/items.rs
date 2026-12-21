//! Menu selections are snapshots: a refresh or a sparse set of enabled
//! favorites must never redirect an operation to a different row or section.
use crate::{
    config::{self, identity, Config, Entry},
    Groups,
};
use anyhow::{ensure, Context, Result};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    Favorite(usize),
    History,
    Live(&'static str),
}

pub(crate) fn custom_slots(cfg: &Config) -> impl Iterator<Item = usize> + '_ {
    (1..=5).filter(|i| cfg.on(&format!("常用路径开关{i}"), false))
}

impl Source {
    pub fn from_index(cfg: &Config, index: usize, count: usize) -> Option<Self> {
        if index == count {
            return Some(Self::Live("Everything"));
        }
        Some(match index {
            0 => Self::Live("当前打开"),
            1 => Self::Favorite(0),
            2 => Self::History,
            3 => Self::Live("全部路径"),
            4 => Self::Live("DO收藏夹"),
            _ => Self::Favorite(custom_slots(cfg).nth(index - 5)?),
        })
    }

    pub fn add(self, cfg: &mut Config, exe: &str, entry: &Entry) -> Result<()> {
        match self {
            Self::Favorite(slot) => cfg.copy_favorite(None, slot, exe, entry, false)?,
            Self::History => {
                ensure!(cfg.num("历史跳转保留数", 5) > 0, "请先开启历史记录保留");
                let path = config::expand(&entry.path);
                let key = identity(&path);
                let mut rows = config::history()?;
                ensure!(
                    !key.is_empty() && !rows.iter().any(|e| identity(&e.path) == key),
                    "该路径为空或已存在于历史记录"
                );
                rows.insert(0, Entry::plain(path));
                rows.truncate(cfg.num("历史跳转保留数", 5) as usize);
                return Ok(config::save_history(&rows)?);
            }
            Self::Live(name) => {
                ensure!(
                    !entry.path.contains('\t') && !entry.alias.contains('\t'),
                    "路径和名称不能含制表符"
                );
                let mut lines: Vec<_> = cfg.lines(LOCAL).map(str::to_owned).collect();
                lines.push(format!("{name}\t+\t{}\t{}", entry.path, entry.alias));
                cfg.set_lines(LOCAL, &lines);
            }
        }
        Ok(cfg.save()?)
    }

    pub fn name(self, cfg: &Config) -> String {
        match self {
            Self::Favorite(0) => cfg.get("自定义_常用路径_文本", "常用").into(),
            Self::Favorite(i) => cfg
                .get(&format!("常用路径名称{i}"), &format!("常用{i}"))
                .into(),
            Self::History => "历史".into(),
            Self::Live(name) => name.into(),
        }
    }
}

#[derive(Debug)]
pub(crate) struct Item {
    pub source: Source,
    pub shown: Entry,
    // None denotes a user-added row in a dynamic group.
    pub original: Option<String>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum Change {
    Copy(usize),
    Move(usize),
    Remove,
    Edit,
}

// The file manager, aggregate and disk search are read-only sources. Apply
// overrides to the panel only, never to auto-navigation or the actual folders.
const LOCAL: &str = "分组条目调整";

fn adjustment(line: &str) -> Option<(&str, &str, Option<Entry>)> {
    let mut parts = line.splitn(4, '\t');
    let (group, origin) = (parts.next()?, parts.next()?);
    let entry = parts.next().map(|path| Entry {
        path: path.into(),
        alias: parts.next().unwrap_or_default().into(),
    });
    Some((group, origin, entry))
}

#[derive(Default)]
pub(crate) struct Overrides {
    changed: HashMap<(usize, usize), Option<Entry>>,
    added: HashMap<usize, Vec<Entry>>,
}

impl Overrides {
    pub fn load(cfg: &Config, groups: &Groups, external: &[Entry]) -> Self {
        let mut changes = Self::default();
        let mut by_group = HashMap::<_, HashMap<_, _>>::new();
        for (group, key, replacement) in cfg.lines(LOCAL).filter_map(adjustment) {
            if key == "+" {
                if let Some(entry) = replacement {
                    if let Some(index) = [0, 3, 4].into_iter().find(|&i| i < groups.len() && matches!(Source::from_index(cfg, i, groups.len()), Some(Source::Live(name)) if name == group)) {
                        // A pinned folder can later appear in the live source too.
                        by_group.entry(group).or_default().insert(identity(&entry.path), None);
                        changes.added.entry(index).or_default().push(entry);
                    }
                }
                continue;
            }
            by_group
                .entry(group)
                .or_default()
                .insert(identity(key), replacement);
        }
        if by_group.is_empty() {
            return changes;
        }
        for index in [0, 3, 4, groups.len()] {
            let Some(Source::Live(name)) = Source::from_index(cfg, index, groups.len()) else {
                continue;
            };
            let Some(map) = by_group.get(name) else {
                continue;
            };
            let rows = if index == groups.len() {
                external
            } else if let Some(g) = groups.get(index) {
                &g.1
            } else {
                continue;
            };
            for (i, row) in rows.iter().enumerate() {
                if let Some(value) = map.get(&identity(&row.path)) {
                    changes.changed.insert((index, i), value.clone());
                }
            }
        }
        changes
    }

    pub fn added(&self, group: usize) -> &[Entry] {
        self.added.get(&group).map_or(&[], Vec::as_slice)
    }

    pub fn resolve<'a>(&'a self, key: (usize, usize), original: &'a Entry) -> Option<&'a Entry> {
        self.changed
            .get(&key)
            .map_or(Some(original), Option::as_ref)
    }
}

impl Item {
    pub fn editable(&self, cfg: &Config, exe: &str) -> Result<Entry> {
        match self.source {
            Source::Favorite(slot) => cfg.favorite_source(slot, exe, &self.shown),
            _ => Ok(self.shown.clone()),
        }
    }

    fn change_live(&self, cfg: &mut Config, name: &str, replacement: Option<&Entry>) -> Result<()> {
        let key = self.original.as_deref().map(identity);
        let mut output = Vec::new();
        let mut found = false;
        for line in cfg.lines(LOCAL) {
            if let Some((group, origin, previous)) = adjustment(line) {
                let matches = match &key {
                    Some(key) => &identity(origin) == key,
                    None => origin == "+" && previous.as_ref() == Some(&self.shown),
                };
                if group == name && matches {
                    found = true;
                    ensure!(
                        previous.as_ref() == Some(&self.shown),
                        "该条目已改变，请刷新后重试"
                    );
                    continue;
                }
            }
            output.push(line.to_owned());
        }
        if key.is_none() {
            ensure!(found, "新增条目已变更，请刷新后重试");
            if replacement.is_none() {
                cfg.set_lines(LOCAL, &output);
                return Ok(());
            }
        }
        let original = self.original.as_deref().unwrap_or("+");
        let mut line = format!("{name}\t{original}");
        if let Some(entry) = replacement {
            line.push_str(&format!("\t{}\t{}", entry.path, entry.alias));
        }
        ensure!(
            !original.contains('\t')
                && !line.contains(['\r', '\n'])
                && replacement.is_none_or(|e| !e.path.contains('\t') && !e.alias.contains('\t')),
            "路径或别名不能包含换行或制表符"
        );
        output.push(line);
        cfg.set_lines(LOCAL, &output);
        Ok(())
    }

    // Favorites and local adjustments share a single atomic INI save. For a
    // move out of history, commit the destination before removing the source.
    pub fn commit(
        &self,
        cfg: &mut Config,
        exe: &str,
        change: Change,
        edited: Option<&Entry>,
    ) -> Result<()> {
        ensure!(
            matches!(change, Change::Edit) == edited.is_some(),
            "编辑内容不完整"
        );
        let mut write_config = self.source != Source::History;
        if let Change::Copy(dest) | Change::Move(dest) = change {
            let source = match self.source {
                Source::Favorite(i) => Some(i),
                _ => None,
            };
            let moving = matches!(change, Change::Move(_));
            cfg.copy_favorite(source, dest, exe, &self.shown, moving)?;
            if !moving || source.is_some() {
                return Ok(cfg.save()?);
            }
            write_config = true;
        }
        let mut history = None;
        match self.source {
            Source::Favorite(i) => cfg.change_favorite(i, exe, &self.shown, edited)?,
            Source::Live(name) => self.change_live(cfg, name, edited)?,
            Source::History => {
                let mut rows = config::history()?;
                let index = rows
                    .iter()
                    .position(|e| e == &self.shown)
                    .context("该历史记录已改变，请刷新后重试")?;
                if let Some(entry) = edited {
                    let path = config::expand(&entry.path);
                    let id = identity(&path);
                    ensure!(
                        !id.is_empty()
                            && !rows
                                .iter()
                                .enumerate()
                                .any(|(i, e)| i != index && identity(&e.path) == id),
                        "该路径为空或已存在于历史记录"
                    );
                    rows[index] = Entry::plain(path);
                } else {
                    rows.remove(index);
                }
                history = Some(rows);
            }
        }
        if write_config {
            cfg.save()?;
        }
        if let Some(rows) = history {
            config::save_history(&rows).context(if write_config {
                "已复制到目标分组，但历史记录未移除"
            } else {
                "保存历史记录失败"
            })?;
        }
        Ok(())
    }
}
