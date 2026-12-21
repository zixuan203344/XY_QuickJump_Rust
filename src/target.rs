mod jump_rule;
pub(crate) mod network;
pub use jump_rule::{JumpRule, JUMP_MODES, JUMP_RULES};

use crate::{config::Config, dialog};
use anyhow::{ensure, Context, Result};
use std::{borrow::Cow, fs, io, path::Path};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND},
    System::Threading::*,
    UI::WindowsAndMessaging::*,
};

#[derive(Default)]
struct WindowRule<'a> {
    exe: Option<Cow<'a, str>>,
    class: Option<Cow<'a, str>>,
    title: Option<Cow<'a, str>>,
}

// A single pipe separates conditions. A doubled pipe is literal window text.
fn split_condition(value: &str) -> (&str, Option<&str>) {
    let mut rest = value;
    while let Some((_, tail)) = rest.split_once('|') {
        if let Some(after) = tail.strip_prefix('|') {
            rest = after;
        } else {
            return (&value[..value.len() - tail.len() - 1], Some(tail));
        }
    }
    (value, None)
}

impl<'a> WindowRule<'a> {
    // None means the line uses the original title / AHK-compatible syntax.
    fn parse(line: &'a str) -> Result<Option<Self>> {
        if !matches!(
            line.split_once('=').map(|(key, _)| key.trim()),
            Some("进程" | "类名" | "标题")
        ) {
            return Ok(None);
        }
        let mut rule = Self::default();
        let mut next = Some(line);
        while let Some(part) = next {
            let (condition, tail) = split_condition(part);
            next = tail;
            let (key, value) = condition
                .split_once('=')
                .ok_or_else(|| anyhow::anyhow!("条件应为「字段=值」，标题中的 | 请写成 ||"))?;
            let (key, value) = (key.trim(), value.trim());
            let field = match key {
                "进程" => &mut rule.exe,
                "类名" => &mut rule.class,
                "标题" => &mut rule.title,
                _ => anyhow::bail!("未知字段「{key}」，请使用进程、类名或标题"),
            };
            ensure!(!value.is_empty(), "「{key}」不能为空");
            ensure!(field.is_none(), "重复的「{key}」条件");
            *field = Some(if value.contains("||") {
                Cow::Owned(value.replace("||", "|"))
            } else {
                Cow::Borrowed(value)
            });
        }
        Ok(Some(rule))
    }
}

pub fn validate_window_rule(line: &str) -> Result<()> {
    if let Some(exception) = line.strip_prefix("例外：") {
        let rule = WindowRule::parse(exception)?
            .ok_or_else(|| anyhow::anyhow!("例外需要完整的窗口规则"))?;
        ensure!(
            rule.exe.is_some() && rule.class.is_some(),
            "例外需要进程和类名"
        );
    } else {
        WindowRule::parse(line)?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub enum RuleAction {
    Allow,
    Block,
    Remove,
}

#[derive(Clone, Debug)]
pub struct Target {
    pub hwnd: HWND,
    pub pid: u32,
    pub exe: String,
    pub class: String,
    pub title: String,
}
fn pid(hwnd: HWND) -> u32 {
    unsafe {
        let mut n = 0;
        GetWindowThreadProcessId(hwnd, &mut n);
        n
    }
}
impl Target {
    pub fn read(hwnd: HWND) -> Option<Self> {
        unsafe {
            let pid = pid(hwnd);
            if pid == 0 || pid == GetCurrentProcessId() {
                return None;
            }
            let mut buf = [0u16; 1024];
            let n = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            let class = String::from_utf16_lossy(&buf[..n as usize]);
            let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            let title = String::from_utf16_lossy(&buf[..n as usize]);
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            let mut exe = String::new();
            if !process.is_null() {
                let mut n = buf.len() as u32;
                if QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut n) != 0 {
                    let path = String::from_utf16_lossy(&buf[..n as usize]);
                    exe = path.rsplit('\\').next()?.to_owned();
                }
                CloseHandle(process);
            }
            Some(Self {
                hwnd,
                pid,
                exe,
                class,
                title,
            })
        }
    }
    pub fn valid(&self) -> bool {
        pid(self.hwnd) == self.pid
    }
    pub fn rule(&self) -> String {
        let mut rule = String::new();
        for (key, value) in [
            ("进程", self.exe.trim()),
            ("类名", self.class.trim()),
            ("标题", self.title.trim()),
        ] {
            if value.is_empty() {
                continue;
            }
            if !rule.is_empty() {
                rule.push_str(" | ");
            }
            rule.push_str(key);
            rule.push('=');
            for ch in value.chars() {
                match ch {
                    '|' => rule.push_str("||"),
                    '\r' | '\n' => rule.push(' '),
                    _ => rule.push(ch),
                }
            }
        }
        rule
    }
    pub fn matches(&self, s: &str) -> bool {
        let s = s.trim();
        if s.is_empty() {
            return false;
        }
        match WindowRule::parse(s) {
            Ok(Some(rule)) => {
                rule.exe
                    .as_deref()
                    .is_none_or(|name| self.exe.eq_ignore_ascii_case(name))
                    && rule
                        .class
                        .as_deref()
                        .is_none_or(|name| self.class.eq_ignore_ascii_case(name))
                    && rule
                        .title
                        .as_deref()
                        .is_none_or(|text| self.title.contains(text))
            }
            Ok(None) => self.matches_legacy(s),
            Err(_) => false,
        }
    }
    fn matches_legacy(&self, s: &str) -> bool {
        let mut rest = s;
        let mut mode = "title";
        loop {
            let next = rest
                .match_indices("ahk_")
                .find(|(i, _)| {
                    rest[*i..].starts_with("ahk_class ") || rest[*i..].starts_with("ahk_exe ")
                })
                .map(|(i, _)| i);
            let value = rest[..next.unwrap_or(rest.len())].trim();
            let ok = match mode {
                "ahk_class" => self.class.eq_ignore_ascii_case(value),
                "ahk_exe" => self.exe.eq_ignore_ascii_case(value),
                _ => self.title.contains(value),
            };
            if !ok {
                return false;
            }
            let Some(i) = next else {
                return true;
            };
            (mode, rest) = rest[i..].split_once(' ').unwrap();
        }
    }
    // A point action targets a single window signature, never a matching
    // process-wide or partial-title rule. Exceptions are visible in the editor.
    fn exact_rule(&self, line: &str) -> bool {
        let Ok(Some(rule)) = WindowRule::parse(line) else {
            return false;
        };
        rule.exe
            .as_deref()
            .is_some_and(|s| self.exe.eq_ignore_ascii_case(s))
            && rule
                .class
                .as_deref()
                .is_some_and(|s| self.class.eq_ignore_ascii_case(s))
            && rule.title.as_deref().unwrap_or("") == self.title.trim()
    }
    fn listed(&self, cfg: &Config, section: &str) -> bool {
        let mut matched = false;
        for line in cfg.lines(section) {
            if let Some(except) = line.strip_prefix("例外：") {
                if self.exact_rule(except) {
                    return false;
                }
            } else if !matched && self.matches(line) {
                matched = true;
            }
        }
        matched
    }
    pub fn auto_blocked(&self, cfg: &Config) -> bool {
        cfg.blocked(&self.exe) || self.listed(cfg, "窗口列表2")
    }
    pub fn edit_rule(&self, cfg: &mut Config, action: RuleAction) {
        let rule = self.rule();
        for (name, enable) in match action {
            RuleAction::Allow => [("窗口列表1", true), ("窗口列表2", false)].as_slice(),
            RuleAction::Block => [("窗口列表2", true)].as_slice(),
            RuleAction::Remove => [("窗口列表1", false)].as_slice(),
        } {
            let mut lines: Vec<_> = cfg
                .lines(name)
                .filter(|s| {
                    if let Some(except) = s.strip_prefix("例外：") {
                        !self.exact_rule(except)
                    } else {
                        *enable || self.title.trim().is_empty() || !self.exact_rule(s)
                    }
                })
                .map(String::from)
                .collect();
            let broad = lines
                .iter()
                .any(|s| !s.starts_with("例外：") && self.matches(s));
            if *enable && !broad {
                lines.push(rule.clone());
            }
            if !*enable && broad {
                lines.push(format!("例外：{rule}"));
            }
            if !lines.iter().map(String::as_str).eq(cfg.lines(name)) {
                cfg.set_lines(name, &lines);
            }
        }
    }

    pub fn supported(&self, cfg: &Config) -> bool {
        if self.class == "#32770" || self.class == "Qt5QWindowIcon" {
            if dialog::detect(self.hwnd, &self.exe, &self.class) {
                return true;
            }
            if self.class == "Qt5QWindowIcon"
                && ["wps.exe", "wpp.exe", "et.exe", "wpspdf.exe"]
                    .iter()
                    .any(|s| self.exe.eq_ignore_ascii_case(s))
            {
                return false;
            }
        }
        self.listed(cfg, "窗口列表1")
    }
}

pub struct Directory {
    // History should continue to use the user's drive letter even when
    // navigation needs the corresponding UNC path in this logon session.
    pub(crate) original: String,
    pub(crate) unc: Option<String>,
}

impl Directory {
    fn from_file(mut original: String, mut unc: Option<String>) -> Result<Self> {
        for file in std::iter::once(&mut original).chain(unc.iter_mut()) {
            let parent = Path::new(file).parent().context("文件缺少上级目录")?;
            file.truncate(parent.as_os_str().len());
        }
        Ok(Self { original, unc })
    }

    pub(crate) fn navigation(&self) -> &str {
        self.unc.as_deref().unwrap_or(&self.original)
    }
}

fn metadata(path: &Path) -> io::Result<fs::Metadata> {
    match fs::metadata(path) {
        // Some SMB providers cannot query a share root by name, but can
        // obtain its attributes by opening the directory itself.
        Err(e) if network::missing(&e) && network::share_root(path) => {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{
                FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES,
            };
            fs::OpenOptions::new()
                .access_mode(FILE_READ_ATTRIBUTES)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
                .open(path)?
                .metadata()
        }
        result => result,
    }
}

fn inspect(path: &str) -> io::Result<(fs::Metadata, Option<String>)> {
    match metadata(Path::new(path)) {
        Ok(meta) => Ok((meta, None)),
        Err(error) if network::missing(&error) => {
            let Some(unc) = network::alternate(path) else {
                return Err(error);
            };
            match metadata(Path::new(&unc)) {
                Ok(meta) => Ok((meta, Some(unc))),
                // Creation, when explicitly enabled, may only use the original
                // drive path, never a potentially stale remembered share.
                Err(e) if e.kind() == io::ErrorKind::NotFound && !network::absent_drive(path) => {
                    Err(error)
                }
                Err(e) => Err(io::Error::other(format!(
                    "共享目录 {unc} 不可用，请检查 NAS 连接与访问权限：{e}"
                ))),
            }
        }
        Err(error) => Err(error),
    }
}

pub(crate) fn available(path: &str) -> bool {
    inspect(path).is_ok()
}

pub(crate) fn directory(path: String, create: bool) -> Result<Directory> {
    ensure!(Path::new(&path).is_absolute(), "需要绝对目录：{path}");
    match inspect(&path) {
        Ok((meta, unc)) if meta.is_dir() => Ok(Directory {
            original: path,
            unc,
        }),
        Ok((meta, unc)) if meta.is_file() => Directory::from_file(path, unc),
        Err(e) if network::missing(&e) && network::absent_drive(&path) => {
            anyhow::bail!(
                r"当前会话看不到盘符 {path}。请检查映射和运行权限，或改用 \\服务器\共享名。{e}"
            )
        }
        Err(e) if create && e.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(&path).with_context(|| format!("无法新建目录 {path}"))?;
            Ok(Directory {
                original: path,
                unc: None,
            })
        }
        Err(e) => anyhow::bail!("无法访问目录 {path}：{e}"),
        _ => anyhow::bail!("不是目录：{path}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mapped_files_keep_original_parent_for_history() {
        let folder = Directory::from_file(
            r"Y:\设计\说明.txt".into(),
            Some(r"\\nas\共享\设计\说明.txt".into()),
        )
        .unwrap();
        assert_eq!(folder.original, r"Y:\设计");
        assert_eq!(folder.navigation(), r"\\nas\共享\设计");
        let root =
            Directory::from_file(r"X:\a.txt".into(), Some(r"\\nas\share\a.txt".into())).unwrap();
        assert_eq!(root.original, r"X:\");
        assert_eq!(Path::new(root.navigation()), Path::new(r"\\nas\share\"));
    }

    #[test]
    fn local_files_resolve_to_parent_and_missing_paths_are_not_silenced() {
        let exe = std::env::current_exe().unwrap();
        let folder = directory(exe.to_string_lossy().into_owned(), false).unwrap();
        assert_eq!(Path::new(folder.navigation()), exe.parent().unwrap());
        assert_eq!(folder.navigation(), folder.original);
        let missing = exe.join("absent").join("old-version");
        assert!(!available(missing.to_str().unwrap()));
        assert!(directory(missing.to_string_lossy().into_owned(), false).is_err());
    }

    #[test]
    fn per_window_actions_do_not_remove_broad_rules() {
        let t = Target {
            hwnd: std::ptr::null_mut(),
            pid: 1,
            exe: "A.exe".into(),
            class: "Picker".into(),
            title: "保存".into(),
        };
        let other = Target {
            title: "保存副本".into(),
            ..t.clone()
        };
        let mut cfg =
            Config::from_text("[窗口列表1]\n标题=保存\n[窗口列表2]\nahk_exe A.exe\n进程=B.exe");
        assert!(t.auto_blocked(&cfg));
        t.edit_rule(&mut cfg, RuleAction::Allow);
        assert!(!t.auto_blocked(&cfg));
        assert!(other.auto_blocked(&cfg));
        assert!(cfg.lines("窗口列表2").any(|s| s == "ahk_exe A.exe"));
        t.edit_rule(&mut cfg, RuleAction::Block);
        assert!(t.auto_blocked(&cfg));
        assert_eq!(
            cfg.lines("窗口列表2").collect::<Vec<_>>(),
            ["ahk_exe A.exe", "进程=B.exe"]
        );
        t.edit_rule(&mut cfg, RuleAction::Remove);
        assert!(!t.supported(&cfg));
        assert!(other.supported(&cfg));
        t.edit_rule(&mut cfg, RuleAction::Allow);
        assert!(t.supported(&cfg));
        cfg.set("屏蔽xiaoyao程序列表", "A.exe");
        assert!(t.auto_blocked(&cfg));
    }

    #[test]
    fn rule_checks_all_fields() {
        let target = Target {
            hwnd: std::ptr::null_mut(),
            pid: 42,
            exe: "my app.exe".into(),
            class: "#32770".into(),
            title: "选择 文件夹".into(),
        };
        assert!(target.matches("文件夹 ahk_class #32770 ahk_exe MY APP.EXE"));
        assert!(target.matches("ahk_exe my app.exe"));
        assert!(!target.matches("选择 ahk_class X"));
        assert!(!target.matches("ahk_exe app.exe"));
        let cfg = Config::from_text("[基础配置]\n屏蔽xiaoyao程序列表=first.exe, MY APP.EXE");
        assert!(cfg.blocked(&target.exe));
    }

    #[test]
    fn window_rules_accept_mixed_versions_without_broadening_matches() {
        let t = Target {
            hwnd: std::ptr::null_mut(),
            pid: 1,
            exe: "Files App.exe".into(),
            class: "#32770".into(),
            title: "另存为 | A=B".into(),
        };
        assert!(t.matches("进程=files app.EXE | 类名=#32770 | 标题=另存为"));
        assert!(t.matches("标题=另存为|进程=Files App.exe"));
        assert!(t.matches("类名=#32770"));
        assert!(t.matches("另存为 ahk_class #32770 ahk_exe Files App.exe"));
        assert!(t.matches("另存为"));
        assert!(!t.matches("标题=另存为 | 进程=Other.exe"));
        assert!(!t.matches("标题=另存为 | 类名=Other"));
        assert!(!t.matches("标题=a=b"));
        assert!(t.matches(&t.rule()));
        assert!(t.matches("标题=另存为 || A=B"));
        for bad in [
            "标题=",
            "进程=Files App.exe | ",
            "类名=#32770 | 标题=",
            "类名=#32770 | 路径=x",
            "类名=#32770|类名=#32770",
        ] {
            assert!(validate_window_rule(bad).is_err());
            assert!(!t.matches(bad));
        }
        let cfg=Config::from_text("[窗口列表1]\nahk_exe Other.exe\n进程=Files App.exe | 标题=另存为\n[窗口列表2]\nahk_exe Files App.exe");
        assert!(cfg.lines("窗口列表1").any(|s| t.matches(s)));
        assert!(cfg.lines("窗口列表2").any(|s| t.matches(s)));
    }
}
