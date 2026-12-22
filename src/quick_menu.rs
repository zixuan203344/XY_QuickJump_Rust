//! The same ordered outline drives the Ctrl+G editor, preview and both popup hosts.
use crate::config::Config;
use anyhow::{bail, ensure, Context, Result};

pub const SECTION: &str = "快捷菜单";
pub const ALIGN: &str = "两段式对齐";
pub const THEME: &str = "快捷菜单主题";
pub const MODE: &str = "快捷菜单明暗";
pub const MAX_DEPTH: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Hint,
    Current,
    Add,
    Common,
    Extra,
    Custom(u8),
    Computer,
    History,
    Opus,
    Divider,
    Submenu,
    AutoDefault,
    HistoryDefault,
    AutoManager,
    ShowDefault,
    Include,
    Exclude,
    Unlist,
    Block,
    Info,
    Settings,
    Background,
    Reload,
    Quit,
    Close,
}

// Stable INI identifiers are independent of user labels and display order.
const DEFAULTS: &[(Kind, &str, &str, Option<char>, usize)] = &[
    (Kind::Hint, "提示", "操作提示", None, 0),
    (Kind::Current, "当前", "当前打开", Some('A'), 0),
    (Kind::Add, "加入常用", "将当前路径加入常用", Some('T'), 0),
    (Kind::Divider, "分隔线", "分隔线", None, 0),
    (Kind::Common, "常用", "常用路径", None, 0),
    (Kind::Extra, "更多常用", "更多常用", Some('M'), 0),
    (Kind::Custom(1), "分组1", "常用1", Some('B'), 0),
    (Kind::Custom(2), "分组2", "常用2", Some('D'), 0),
    (Kind::Custom(3), "分组3", "常用3", Some('E'), 0),
    (Kind::Custom(4), "分组4", "常用4", Some('F'), 0),
    (Kind::Custom(5), "分组5", "常用5", Some('G'), 0),
    (Kind::Computer, "此电脑", "此电脑", Some('P'), 0),
    (Kind::History, "历史", "历史打开", Some('H'), 0),
    (Kind::Opus, "DO", "DO 收藏夹", Some('O'), 0),
    (Kind::Divider, "分隔线", "分隔线", None, 0),
    (Kind::Submenu, "子菜单", "更多设置", Some('S'), 0),
    (Kind::AutoDefault, "自动默认", "自动跳到默认路径", None, 1),
    (
        Kind::HistoryDefault,
        "历史默认",
        "历史路径设为默认",
        None,
        1,
    ),
    (
        Kind::AutoManager,
        "自动管理器",
        "自动跳到文件管理器路径",
        None,
        1,
    ),
    (Kind::ShowDefault, "查看默认", "查看默认路径", None, 1),
    (Kind::Include, "允许", "允许当前窗口自动弹出", None, 1),
    (Kind::Exclude, "禁止", "禁止当前窗口自动弹出", None, 1),
    (Kind::Unlist, "移除规则", "从自动弹出列表移除", None, 1),
    (Kind::Block, "禁用", "在该程序中禁用", None, 1),
    (Kind::Info, "窗口信息", "窗口信息", None, 1),
    (Kind::Settings, "设置", "设置", Some('D'), 1),
    (Kind::Background, "后台", "后台控制…", Some('B'), 1),
    (Kind::Reload, "重载", "重载", Some('R'), 1),
    (Kind::Quit, "退出", "退出", Some('E'), 1),
    (Kind::Close, "关闭", "关闭菜单", Some('C'), 0),
];

impl Kind {
    pub fn is_source(self) -> bool {
        matches!(
            self,
            Self::Current
                | Self::Common
                | Self::Extra
                | Self::Custom(_)
                | Self::Computer
                | Self::History
                | Self::Opus
        )
    }
    fn spec(self) -> &'static (Self, &'static str, &'static str, Option<char>, usize) {
        DEFAULTS
            .iter()
            .find(|s| s.0 == self)
            .expect("known menu item")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub kind: Kind,
    pub title: String,
    pub key: Option<char>,
    pub visible: bool,
    pub depth: usize,
    pub inline: bool,
}

impl Item {
    pub fn default_label<'a>(&self, cfg: &'a Config) -> &'a str {
        let label = self.kind.spec().2;
        if let Kind::Custom(i) = self.kind {
            cfg.get(&format!("常用路径名称{i}"), label)
        } else {
            label
        }
    }
    pub fn label<'a>(&'a self, cfg: &'a Config) -> &'a str {
        if self.title.trim().is_empty() {
            self.default_label(cfg)
        } else {
            self.title.trim()
        }
    }
    fn parse(line: &str) -> Result<Self> {
        let mut parts = line.splitn(6, '|');
        let mut next = || parts.next().map(str::trim).context("缺少字段");
        let depth = next()?.parse::<usize>().context("层级不是整数")?;
        let visible = match next()? {
            "1" => true,
            "0" => false,
            _ => bail!("显示状态应为 1 或 0"),
        };
        let id = next()?;
        let kind = DEFAULTS
            .iter()
            .find(|s| s.1 == id)
            .with_context(|| format!("未知菜单项 {id}"))?
            .0;
        let key = match next()? {
            "" => None,
            s if s.len() == 1 && s.as_bytes()[0].is_ascii_alphanumeric() => {
                Some(s.as_bytes()[0].to_ascii_uppercase() as char)
            }
            _ => bail!("快捷键应为一个英文字母或数字"),
        };
        let inline = match next()? {
            "1" => true,
            "0" => false,
            _ => bail!("直接展开应为 1 或 0"),
        };
        Ok(Self {
            kind,
            title: next()?.to_owned(),
            key,
            visible,
            depth,
            inline,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    pub items: Vec<Item>,
}

impl Layout {
    pub fn defaults(cfg: &Config) -> Self {
        // Legacy menus assigned B/D/E/F/G by visible slot order, not slot ID.
        let enabled =
            std::array::from_fn::<_, 5, _>(|i| cfg.on(&format!("常用路径开关{}", i + 1), false));
        let mut order = [0, 1, 2, 3, 4];
        order.sort_by_key(|&i| !enabled[i]);
        let mut keys = [' '; 5];
        for (slot, key) in order.into_iter().zip("BDEFG".chars()) {
            keys[slot] = key;
        }
        let items = DEFAULTS
            .iter()
            .map(|&(kind, _, _, key, depth)| Item {
                kind,
                title: String::new(),
                key: match kind {
                    Kind::Custom(slot) => Some(keys[slot as usize - 1]),
                    _ => key,
                },
                depth,
                visible: kind != Kind::Computer || cfg.on("显示此电脑子菜单", true),
                inline: matches!(kind, Kind::Current | Kind::Common),
            })
            .collect();
        Self { items }
    }

    fn parse(cfg: &Config) -> Result<Self> {
        let mut items = Vec::new();
        for (i, line) in cfg.lines(SECTION).enumerate() {
            items.push(Item::parse(line).with_context(|| format!("快捷菜单第 {} 行无效", i + 1))?);
        }
        if items.is_empty() {
            return Ok(Self::defaults(cfg));
        }
        let layout = Self { items };
        layout.structure()?;
        Ok(layout)
    }
    // While editing, a duplicate hotkey may be temporary. Never discard that
    // draft just because it isn't ready to be applied yet.
    pub fn load(cfg: &Config) -> Self {
        Self::parse(cfg).unwrap_or_else(|_| Self::defaults(cfg))
    }
    pub fn checked(cfg: &Config) -> Result<Self> {
        let layout = Self::parse(cfg)?;
        layout.validate()?;
        Ok(layout)
    }
    pub fn save(&self, cfg: &mut Config) {
        let lines: Vec<_> = self
            .items
            .iter()
            .map(|item| {
                format!(
                    "{}|{}|{}|{}|{}|{}",
                    item.depth,
                    item.visible as u8,
                    item.kind.spec().1,
                    item.key
                        .map(|k| k.to_ascii_uppercase().to_string())
                        .unwrap_or_default(),
                    item.inline as u8,
                    item.title.trim()
                )
            })
            .collect();
        cfg.set_lines(SECTION, &lines);
    }
    fn structure(&self) -> Result<()> {
        let mut allowed = 0;
        for (i, item) in self.items.iter().enumerate() {
            ensure!(
                item.depth <= allowed && item.depth <= MAX_DEPTH,
                "快捷菜单第 {} 行的层级无效。",
                i + 1
            );
            allowed = item.depth + usize::from(item.kind == Kind::Submenu);
        }
        Ok(())
    }
    pub fn validate(&self) -> Result<()> {
        self.structure()?;
        let mut used = [0u64; MAX_DEPTH + 1];
        for (i, item) in self.items.iter().enumerate() {
            if item.kind == Kind::Submenu && item.depth < MAX_DEPTH {
                used[item.depth + 1] = 0;
            }
            ensure!(
                !item.title.contains(['\r', '\n', '\t', '\0']),
                "第 {} 项的名称不能包含换行或制表符。",
                i + 1
            );
            let Some(key) = item.key else { continue };
            ensure!(
                key.is_ascii_alphanumeric(),
                "第 {} 项的快捷键应为一个英文字母或数字。",
                i + 1
            );
            if !item.visible || matches!(item.kind, Kind::Divider | Kind::Hint) {
                continue;
            }
            let key = key.to_ascii_uppercase();
            let mask = 1u64 << (key as u8 - b'0');
            ensure!(
                used[item.depth] & mask == 0,
                "快捷菜单第 {} 项的快捷键 {key} 与同级项目重复，请更换或留空。",
                i + 1
            );
            used[item.depth] |= mask;
        }
        Ok(())
    }
    pub fn end(&self, index: usize) -> usize {
        let depth = self.items[index].depth;
        index
            + 1
            + self.items[index + 1..]
                .iter()
                .take_while(|v| v.depth > depth)
                .count()
    }
    fn sibling_before(&self, index: usize) -> Option<usize> {
        let depth = self.items[index].depth;
        self.items[..index]
            .iter()
            .rposition(|row| row.depth <= depth)
            .filter(|&i| self.items[i].depth == depth)
    }
    // Rotate a complete subtree in place. `before` always refers to the old list.
    fn relocate(&mut self, index: usize, before: usize, depth: usize) -> usize {
        let end = self.end(index);
        if (index + 1..end).contains(&before) || before > self.items.len() {
            return index;
        }
        let old = self.items[index].depth;
        let branch = &mut self.items[index..end];
        if branch
            .iter()
            .any(|item| item.depth - old + depth > MAX_DEPTH)
        {
            return index;
        }
        for item in branch {
            item.depth = item.depth - old + depth;
        }
        if before <= index {
            self.items[before..end].rotate_right(end - index);
            before
        } else {
            self.items[index..before].rotate_left(end - index);
            before - (end - index)
        }
    }
    pub fn move_to(&mut self, index: usize, before: usize) -> usize {
        let depth = self.items.get(before).map_or(0, |v| v.depth);
        self.relocate(index, before, depth)
    }
    pub fn up(&mut self, index: usize) -> usize {
        let Some(prev) = self.sibling_before(index) else {
            return index;
        };
        self.relocate(index, prev, self.items[index].depth)
    }
    pub fn down(&mut self, index: usize) -> usize {
        let next = self.end(index);
        let d = self.items[index].depth;
        if next == self.items.len() || self.items[next].depth != d {
            return index;
        }
        self.relocate(index, self.end(next), d)
    }
    pub fn indent(&mut self, index: usize) -> usize {
        let Some(prev) = self.sibling_before(index) else {
            return index;
        };
        if self.items[prev].kind != Kind::Submenu {
            return index;
        }
        self.relocate(index, index, self.items[index].depth + 1)
    }
    pub fn outdent(&mut self, index: usize) -> usize {
        let d = self.items[index].depth;
        let Some(parent) = self.items[..index].iter().rposition(|v| v.depth < d) else {
            return index;
        };
        self.relocate(index, self.end(parent), d - 1)
    }
    pub fn insert_after(&mut self, index: usize, kind: Kind) -> usize {
        let at = self.end(index);
        self.items.insert(
            at,
            Item {
                kind,
                depth: self.items[index].depth,
                title: if kind == Kind::Submenu {
                    "新子菜单".into()
                } else {
                    String::new()
                },
                key: None,
                visible: true,
                inline: false,
            },
        );
        at
    }
    pub fn delete(&mut self, index: usize) -> usize {
        if self.items.len() <= 1 || !matches!(self.items[index].kind, Kind::Submenu | Kind::Divider)
        {
            return index;
        }
        let end = self.end(index);
        for item in &mut self.items[index + 1..end] {
            item.depth -= 1;
        }
        self.items.remove(index);
        index.min(self.items.len() - 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn cfg() -> Config {
        Config::from_text("[基础配置]\n显示此电脑子菜单=关闭\n常用路径名称3=文档")
    }
    #[test]
    fn nesting_moves_whole_groups_and_promotes_on_removal() {
        let mut layout = Layout::defaults(&cfg());
        let added = layout.insert_after(0, Kind::Submenu);
        let current = layout.indent(added + 1);
        layout.indent(current + 1);
        assert_eq!(layout.end(added), added + 3);
        let moved = layout.down(added);
        assert_eq!(layout.items[moved + 1].kind, Kind::Current);
        assert_eq!(layout.move_to(moved, moved + 2), moved);
        let popped = layout.outdent(moved + 1);
        assert_eq!(layout.items[popped].kind, Kind::Current);
        assert_eq!(layout.items[popped].depth, 0);
        layout.delete(moved);
        assert_eq!(layout.items[moved].kind, Kind::Add);
        assert_eq!(layout.items[moved].depth, 0);
        layout.validate().unwrap();
    }
    #[test]
    fn layout_roundtrip_and_sibling_key_conflicts() {
        let mut c = cfg();
        let mut layout = Layout::checked(&c).unwrap();
        assert!(
            !layout
                .items
                .iter()
                .find(|i| i.kind == Kind::Computer)
                .unwrap()
                .visible
        );
        layout.items[1].title = "图纸 | 文档 & 图像".into();
        layout.save(&mut c);
        assert_eq!(Layout::checked(&c).unwrap(), layout);
        layout.items[2].key = Some('a');
        assert!(layout.validate().is_err());
        layout.items[1].visible = false;
        layout.validate().unwrap();
        assert!(Layout::checked(&Config::from_text("[快捷菜单]\n1|1|关闭|C|0|")).is_err());
    }
}
