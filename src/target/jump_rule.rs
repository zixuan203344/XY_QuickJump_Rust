use super::{Config, Target, WindowRule};
use anyhow::{bail, ensure, Context, Result};
use std::borrow::Cow;

pub const JUMP_RULES: &str = "独立跳转规则";
pub const JUMP_MODES: [&str; 6] = [
    "1 · 智能跳转",
    "2 · 标准对话框优先",
    "3 · 目录树定位并确认",
    "4 · 目录树智能确认",
    "5 · 文件名输入框",
    "6 · Qt 通用跳转",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JumpRule {
    pub exe: String,
    pub title: String,
    pub mode: u8,
    pub enabled: bool,
}

fn validate(exe: &str, title: &str, mode: u8) -> Result<()> {
    ensure!(
        exe.len() > 4
            && exe
                .get(exe.len() - 4..)
                .is_some_and(|s| s.eq_ignore_ascii_case(".exe"))
            && exe.trim() == exe
            && !exe.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
            && !exe.chars().any(char::is_control),
        "请填写进程文件名，例如 QQ.exe"
    );
    ensure!(
        title.trim() == title && !title.contains(['\r', '\n', '\0']),
        "窗口标题不能包含换行或首尾空白"
    );
    ensure!((1..=6).contains(&mode), "独立跳转方式必须是 1–6");
    Ok(())
}

// Keep the existing 进程/标题 syntax, including escaped pipes in titles.
// Borrow the INI strings during matching; only the editor needs owned fields.
fn parts(line: &str) -> Result<(bool, u8, Cow<'_, str>, Cow<'_, str>)> {
    let mut fields = line.splitn(3, '|').map(str::trim);
    let enabled = match fields.next() {
        Some("开启") => true,
        Some("关闭") => false,
        _ => bail!("请用「开启」或「关闭」指定规则状态"),
    };
    let mode = fields
        .next()
        .context("缺少跳转方式")?
        .parse::<u8>()
        .context("独立跳转方式必须是 1–6")?;
    let rule = WindowRule::parse(fields.next().context("缺少进程条件")?)?
        .context("请指定进程，例如 进程=QQ.exe")?;
    ensure!(rule.class.is_none(), "独立跳转规则仅支持进程和窗口标题");
    let exe = rule.exe.context("缺少进程名")?;
    let title = rule.title.unwrap_or_default();
    validate(&exe, &title, mode)?;
    Ok((enabled, mode, exe, title))
}

impl JumpRule {
    pub fn global_mode(cfg: &Config) -> u8 {
        match cfg.get("跳转方式", "1").parse() {
            Ok(mode @ 1..=5) => mode,
            _ => 1,
        }
    }

    pub fn parse(line: &str) -> Result<Self> {
        let (enabled, mode, exe, title) = parts(line)?;
        Ok(Self {
            enabled,
            mode,
            exe: exe.into_owned(),
            title: title.into_owned(),
        })
    }

    pub fn validate(&self) -> Result<()> {
        validate(&self.exe, &self.title, self.mode)
    }

    pub fn same_target(&self, other: &Self) -> bool {
        self.exe.eq_ignore_ascii_case(&other.exe) && self.title == other.title
    }

    pub fn line(&self) -> String {
        let state = if self.enabled { "开启" } else { "关闭" };
        let mut line = format!("{state} | {} | 进程={}", self.mode, self.exe);
        if !self.title.is_empty() {
            line.push_str(" | 标题=");
            line.push_str(&self.title.replace('|', "||"));
        }
        line
    }
}

impl Target {
    pub(crate) fn jump_mode(&self, cfg: &Config) -> u8 {
        // More specific title rules outrank process-wide rules regardless of
        // list order. Equal-length matches keep the first entry in the list.
        let mut best = None;
        for line in cfg.lines(JUMP_RULES) {
            let Ok((true, mode, exe, title)) = parts(line) else {
                continue;
            };
            if self.exe.eq_ignore_ascii_case(&exe) && self.title.contains(title.as_ref()) {
                let rank = title.chars().count();
                if best.is_none_or(|(previous, _)| rank > previous) {
                    best = Some((rank, mode));
                }
            }
        }
        best.map_or_else(|| JumpRule::global_mode(cfg), |(_, mode)| mode)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn target(exe: &str, title: &str) -> Target {
        Target {
            hwnd: std::ptr::null_mut(),
            pid: 1,
            exe: exe.into(),
            title: title.into(),
            class: "#32770".into(),
        }
    }
    #[test]
    fn enabled_specific_rules_precede_process_then_global() {
        let cfg = Config::from_text("[基础配置]\n跳转方式=3\n[独立跳转规则]\n开启 | 4 | 进程=qq.EXE\n开启 | 2 | 进程=QQ.exe | 标题=打开\n开启 | 1 | 进程=QQ.exe | 标题=打开图片\n关闭 | 5 | 进程=QQ.exe | 标题=打开图片窗口\n关闭 | 2 | 进程=Weixin.exe\n开启 | 5 | 进程=WeChat.exe | 标题=选择视频");
        assert_eq!(target("QQ.exe", "打开图片窗口").jump_mode(&cfg), 1);
        assert_eq!(target("QQ.exe", "打开文件").jump_mode(&cfg), 2);
        assert_eq!(target("QQ.exe", "另存为").jump_mode(&cfg), 4);
        for exe in ["Weixin.exe", "WeChat.exe", "OtherQQ.exe", ""] {
            assert_eq!(target(exe, "打开文件").jump_mode(&cfg), 3);
        }
        assert_eq!(target("wechat.EXE", "选择视频附件").jump_mode(&cfg), 5);
    }
    #[test]
    fn malformed_or_disabled_rules_do_not_broaden_matches() {
        let cfg = Config::from_text("[基础配置]\n跳转方式=4\n[独立跳转规则]\n开启 | 3 | 标题=打开\n开启 | 3 | 进程=QQ.exe | 标题=\n开启 | 7 | 进程=QQ.exe\n关闭 | 2 | 进程=QQ.exe");
        assert_eq!(target("QQ.exe", "打开").jump_mode(&cfg), 4);
        assert_eq!(
            target("Weixin.exe", "打开").jump_mode(&Config::from_text("[基础配置]\n跳转方式=0")),
            1
        );
        for line in cfg.lines(JUMP_RULES).take(3) {
            assert!(JumpRule::parse(line).is_err());
        }
    }
    #[test]
    fn qt_adapter_is_an_opt_in_override_not_a_global_method() {
        let cfg = Config::from_text(
            "[基础配置]\n跳转方式=6\n[独立跳转规则]\n开启 | 6 | 进程=App.exe | 标题=导入",
        );
        assert_eq!(target("App.exe", "导入文件").jump_mode(&cfg), 6);
        assert_eq!(target("App.exe", "选项").jump_mode(&cfg), 1);
    }
    #[test]
    fn round_trip_and_literal_title_delimiters() {
        let rule = JumpRule {
            exe: "File App.exe".into(),
            title: "打开 | A=B".into(),
            mode: 3,
            enabled: true,
        };
        assert_eq!(JumpRule::parse(&rule.line()).unwrap(), rule);
        let cfg = Config::from_text(&format!("[独立跳转规则]\n{}", rule.line()));
        assert_eq!(target("file app.EXE", "打开 | A=B").jump_mode(&cfg), 3);
        assert_eq!(target("file app.EXE", "打开").jump_mode(&cfg), 1);
        assert!(rule.same_target(&JumpRule {
            exe: "FILE APP.exe".into(),
            mode: 4,
            ..rule.clone()
        }));
    }
}
