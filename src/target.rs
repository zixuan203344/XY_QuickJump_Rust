use crate::{config::Config, dialog};
use anyhow::{ensure, Result};
use std::{borrow::Cow, fs, path::Path};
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
    WindowRule::parse(line).map(|_| ())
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
        cfg.lines("窗口列表1").any(|s| self.matches(s))
    }
}

pub fn directory(path: &str, cfg: &Config) -> Result<String> {
    let path = Path::new(path);
    ensure!(path.is_absolute(), "需要绝对目录：{}", path.display());
    if path.is_file() {
        return Ok(path.parent().unwrap().to_string_lossy().into_owned());
    }
    if !path.is_dir() && cfg.on("不存在时新建", false) {
        fs::create_dir_all(path)?;
    }
    ensure!(path.is_dir(), "目录不存在或不可访问：{}", path.display());
    Ok(path.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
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
