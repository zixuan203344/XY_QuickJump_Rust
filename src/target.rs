use crate::{config::Config, dialog};
use anyhow::{ensure, Result};
use std::{fs, path::Path};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND},
    System::Threading::*,
    UI::WindowsAndMessaging::*,
};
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
        format!(
            "{} ahk_class {} ahk_exe {}",
            self.title.replace(['\r', '\n'], " "),
            self.class,
            self.exe
        )
    }
    pub fn matches(&self, s: &str) -> bool {
        let mut rest = s.trim();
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
}
