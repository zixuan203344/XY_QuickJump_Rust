use crate::{home, wide};
use chrono::Local;
use std::{collections::HashSet, env, fs, io, ops::Range, path::Path};
use windows::Win32::{System::Com::CoTaskMemFree, UI::Shell::*};
use windows_sys::Win32::{
    Globalization::*, Storage::FileSystem::*, UI::Input::KeyboardAndMouse::*,
};

mod favorites;

const BASE: &str = "基础配置";
const DEFAULT: &str = include_str!("../assets/default.ini");
const CONFIG: &str = "个人配置.ini";
const HISTORY: &str = "ICO/历史跳转.ini";

// A settings Apply and a panel counter/item edit can now run concurrently,
// either in the GUI process or across the GUI/core boundary. Serialize the
// entire read/merge/replace transaction, not just the final file rename.
pub fn edit_settings<T>(edit: impl FnOnce() -> anyhow::Result<T>) -> anyhow::Result<T> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0},
        System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
    };
    struct Lock(OwnedHandle);
    impl Drop for Lock {
        fn drop(&mut self) {
            unsafe {
                ReleaseMutex(self.0.as_raw_handle());
            }
        }
    }
    let _guard = unsafe {
        let name = wide(&format!("Local\\{}.Settings", *crate::CORE_CLASS));
        let raw = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if raw.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        let handle = OwnedHandle::from_raw_handle(raw);
        anyhow::ensure!(
            matches!(
                WaitForSingleObject(raw, 1500),
                WAIT_OBJECT_0 | WAIT_ABANDONED
            ),
            "配置正在写入，请稍后重试"
        );
        Lock(handle)
    };
    edit()
}

fn decode(bytes: &[u8]) -> io::Result<String> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "无效的配置文件编码");
    if let Some(data) = bytes.strip_prefix(&[0xff, 0xfe]) {
        if data.len() % 2 != 0 {
            return Err(invalid());
        }
        return char::decode_utf16(
            data.chunks_exact(2)
                .map(|v| u16::from_le_bytes([v[0], v[1]])),
        )
        .collect::<Result<_, _>>()
        .map_err(|_| invalid());
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return Ok(s.trim_start_matches('\u{feff}').to_owned());
    }
    // 旧脚本默认使用系统 ANSI 代码页；解码失败时绝不覆盖原文件。
    unsafe {
        let len = i32::try_from(bytes.len()).map_err(|_| invalid())?;
        let mut buf = vec![0u16; bytes.len()];
        let n = MultiByteToWideChar(
            CP_ACP,
            MB_ERR_INVALID_CHARS,
            bytes.as_ptr(),
            len,
            buf.as_mut_ptr(),
            len,
        );
        if n == 0 {
            return Err(invalid());
        }
        String::from_utf16(&buf[..n as usize]).map_err(|_| invalid())
    }
}

pub fn replace(path: &Path, text: &str) -> io::Result<()> {
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut data = Vec::with_capacity(text.len() + 2);
    for word in std::iter::once(0xfeff).chain(text.encode_utf16()) {
        data.extend_from_slice(&word.to_le_bytes());
    }
    let result = fs::write(&tmp, data).and_then(|_| unsafe {
        if MoveFileExW(
            wide(&tmp.to_string_lossy()).as_ptr(),
            wide(&path.to_string_lossy()).as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    });
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

#[derive(Clone)]
pub struct Config {
    raw: Vec<String>,
    base: Range<usize>,
}
fn header(line: &str) -> Option<&str> {
    line.trim()
        .strip_prefix('[')?
        .strip_suffix(']')
        .map(str::trim)
}
fn section(raw: &[String], name: &str) -> Option<Range<usize>> {
    let start = raw.iter().position(|s| header(s) == Some(name))? + 1;
    let end = raw[start..]
        .iter()
        .position(|s| header(s).is_some())
        .map_or(raw.len(), |i| i + start);
    Some(start..end)
}
fn content(s: &str) -> bool {
    !s.trim().is_empty() && !s.trim_start().starts_with(';')
}
impl Config {
    pub fn existing() -> io::Result<Self> {
        Ok(Self::from_text(&decode(&fs::read(home().join(CONFIG))?)?))
    }
    pub fn load() -> io::Result<Self> {
        match Self::existing() {
            Ok(cfg) => Ok(cfg),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let cfg = Self::from_text(DEFAULT);
                cfg.save()?;
                Ok(cfg)
            }
            Err(e) => Err(e),
        }
    }
    pub fn save(&self) -> io::Result<()> {
        replace(&home().join(CONFIG), &self.text())
    }
    pub fn from_text(text: &str) -> Self {
        let mut raw: Vec<_> = text
            .trim_start_matches('\u{feff}')
            .lines()
            .map(String::from)
            .collect();
        let mut base = section(&raw, BASE).unwrap_or_default();
        // Migrate the old switch on the next normal save, without changing
        // comments, path entries, or a newer explicit setting.
        if text.contains("外框跑马灯") {
            let key = |i: usize| raw[i].split_once('=').map(|(k, _)| k.trim());
            if let Some(i) = base.clone().find(|&i| key(i) == Some("外框跑马灯")) {
                if base.clone().any(|j| key(j) == Some("彩虹外框")) {
                    raw.remove(i);
                    base.end -= 1;
                } else {
                    let start = raw[i].len() - raw[i].trim_start().len();
                    raw[i].replace_range(start..start + "外框跑马灯".len(), "彩虹外框");
                }
            }
        }
        Self { raw, base }
    }
    pub fn text(&self) -> String {
        self.raw.join("\r\n") + "\r\n"
    }
    pub fn lines(&self, name: &str) -> impl Iterator<Item = &str> {
        self.raw[section(&self.raw, name).unwrap_or_default()]
            .iter()
            .map(|s| s.trim())
            .filter(|s| content(s))
    }
    // Some shortcuts distinguish an absent key (use the original binding)
    // from an explicitly cleared binding (do not send a key).
    pub fn value(&self, key: &str) -> Option<&str> {
        self.raw[self.base.clone()].iter().find_map(|s| {
            let (k, v) = s.split_once('=')?;
            k.trim().eq_ignore_ascii_case(key).then(|| v.trim())
        })
    }
    pub fn get<'a>(&'a self, key: &str, default: &'a str) -> &'a str {
        self.value(key).filter(|v| !v.is_empty()).unwrap_or(default)
    }
    pub fn on(&self, key: &str, default: bool) -> bool {
        match self.get(key, "") {
            "开启" | "是" | "1" | "true" => true,
            "关闭" | "否" | "0" | "false" => false,
            _ => default,
        }
    }
    pub fn num(&self, key: &str, default: i32) -> i32 {
        self.get(key, "").parse().unwrap_or(default)
    }
    pub fn set(&mut self, key: &str, value: &str) {
        let line = format!("{key}={value}");
        if let Some(old) = self.raw[self.base.clone()].iter_mut().find(|s| {
            s.split_once('=')
                .is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(key))
        }) {
            *old = line;
            return;
        }
        if self.base.start == 0 {
            self.raw.push(format!("[{BASE}]"));
            self.base = self.raw.len()..self.raw.len();
        }
        self.raw.insert(self.base.end, line);
        self.base.end += 1;
    }
    pub fn set_lines(&mut self, name: &str, lines: &[String]) {
        if let Some(range) = section(&self.raw, name) {
            let mut entries = lines.iter();
            let mut new = Vec::new();
            for line in &self.raw[range.clone()] {
                if !content(line) {
                    new.push(line.clone());
                } else if let Some(s) = entries.next() {
                    new.push(s.clone());
                }
            }
            new.extend(entries.cloned());
            self.raw.splice(range, new);
        } else {
            self.raw.push(format!("[{name}]"));
            self.raw.extend_from_slice(lines);
        }
        self.base = section(&self.raw, BASE).unwrap_or_default();
    }
    // An applied change can be undone to an absent key or section. Copy its
    // original representation instead of manufacturing a blank override.
    pub fn copy_setting(&mut self, from: &Self, key: &str, list: bool) {
        if list {
            let range = |cfg: &Self| section(&cfg.raw, key).map(|r| r.start - 1..r.end);
            let target = range(self).unwrap_or(self.raw.len()..self.raw.len());
            let source = range(from).map_or(&[][..], |r| &from.raw[r]);
            if self.raw[target.clone()] != *source {
                self.raw.splice(target, source.iter().cloned());
                self.base = section(&self.raw, BASE).unwrap_or_default();
            }
            return;
        }
        let index = |cfg: &Self| {
            cfg.base.clone().find(|&i| {
                cfg.raw[i]
                    .split_once('=')
                    .is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(key))
            })
        };
        match (index(self), index(from)) {
            (Some(i), Some(j)) => {
                if self.raw[i] != from.raw[j] {
                    self.raw[i].clone_from(&from.raw[j]);
                }
            }
            (Some(i), None) => {
                self.raw.remove(i);
                self.base.end -= 1;
            }
            (None, Some(j)) => {
                if self.base.start == 0 {
                    self.raw.push(format!("[{BASE}]"));
                    self.base = self.raw.len()..self.raw.len();
                }
                self.raw.insert(self.base.end, from.raw[j].clone());
                self.base.end += 1;
            }
            (None, None) => {}
        }
    }
    pub fn blocked(&self, exe: &str) -> bool {
        !exe.is_empty()
            && self
                .get("屏蔽xiaoyao程序列表", "")
                .split([',', '，'])
                .any(|s| exe.eq_ignore_ascii_case(s.trim()))
    }
    pub fn common(&self, section: &str, exe: &str) -> Vec<Entry> {
        let clean = self.on("替换双斜杠单反斜杠双引号", false);
        unique(
            self.lines(section)
                .filter_map(|s| parse_entry(s, exe, clean)),
        )
    }
    pub fn add_common(&mut self, path: &str, exe: &str) {
        let id = identity(path);
        let clean = self.on("替换双斜杠单反斜杠双引号", false);
        if self
            .lines("常用路径")
            .filter_map(|s| parse_entry(s, exe, clean))
            .any(|e| identity(&e.path) == id)
        {
            return;
        }
        let mut lines = vec![path.to_owned()];
        lines.extend(self.lines("常用路径").map(String::from));
        self.set_lines("常用路径", &lines);
    }
}

pub fn folder(id: &windows::core::GUID) -> Option<String> {
    unsafe {
        // A redirected Desktop or Documents folder can be on an offline share.
        let ptr = SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, None).ok()?;
        let text = ptr.to_string().ok();
        CoTaskMemFree(Some(ptr.0.cast()));
        text
    }
}
fn variable(name: &str) -> Option<String> {
    let format = match name.to_ascii_lowercase().as_str() {
        "a_desktop" => return folder(&FOLDERID_Desktop),
        "a_mydocuments" => return folder(&FOLDERID_Documents),
        "a_programs" => return folder(&FOLDERID_Programs),
        "a_startup" => return folder(&FOLDERID_Startup),
        "a_appdata" => return folder(&FOLDERID_RoamingAppData),
        "a_appdatacommon" => return folder(&FOLDERID_ProgramData),
        "a_desktopcommon" => return folder(&FOLDERID_PublicDesktop),
        "a_windir" => return env::var("WINDIR").ok(),
        "a_scriptdir" | "a_workingdir" => return Some(home().to_string_lossy().into_owned()),
        "a_temp" => return Some(env::temp_dir().to_string_lossy().into_owned()),
        "a_username" => return env::var("USERNAME").ok(),
        "a_computername" => return env::var("COMPUTERNAME").ok(),
        "a_yyyy" => "%Y",
        "a_mm" => "%m",
        "a_dd" => "%d",
        "a_hour" => "%H",
        "a_min" => "%M",
        "a_sec" => "%S",
        "a_now" => "%Y%m%d%H%M%S",
        _ => return env::var(name).ok(),
    };
    Some(Local::now().format(format).to_string())
}
pub fn expand(mut text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    while let Some((prefix, rest)) = text.split_once('%') {
        let Some((name, tail)) = rest.split_once('%') else {
            break;
        };
        out.push_str(prefix);
        if name.is_empty() {
            out.push('%');
        } else if let Some(v) = variable(name) {
            out.push_str(&v);
        } else {
            out.push('%');
            out.push_str(name);
            out.push('%');
        }
        text = tail;
    }
    out.push_str(text);
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub path: String,
    pub alias: String,
}
impl Entry {
    pub fn plain(path: String) -> Self {
        Self {
            path,
            alias: String::new(),
        }
    }
    pub fn title(&self) -> &str {
        if !self.alias.is_empty() {
            return &self.alias;
        }
        let trimmed = self.path.trim_end_matches(['\\', '/']);
        let name = trimmed.rsplit(['\\', '/']).next().unwrap_or_default();
        if name.is_empty() || name.ends_with(':') {
            &self.path
        } else {
            name
        }
    }

    pub fn heading(&self) -> Option<&str> {
        let name = self.title();
        (name != self.path).then_some(name)
    }

    // Inline labels for menus, the active-path button and single-line lists.
    // Only duplicate short names and combined labels need their own storage.
    pub fn label<'a>(
        &'a self,
        only: bool,
        first: bool,
        names: &mut std::collections::HashMap<&'a str, usize>,
    ) -> std::borrow::Cow<'a, str> {
        if only {
            let name = self.title();
            let count = names.entry(name).or_default();
            *count += 1;
            return if *count == 1 {
                name.into()
            } else {
                format!("{name} ({count})").into()
            };
        }
        if first || !self.alias.is_empty() {
            if let Some(name) = self.heading() {
                return format!("{name}  ·  {}", self.path).into();
            }
        }
        self.path.as_str().into()
    }
}
fn entry_parts<'a>(line: &'a str, exe: &str) -> Option<(&'a str, &'a str, &'a str)> {
    let (prefix, line) = if line
        .get(..8)
        .is_some_and(|s| s.eq_ignore_ascii_case("ahk_exe "))
    {
        let (filter, path) = line[8..].split_once('=')?;
        if !filter.trim().eq_ignore_ascii_case(exe) {
            return None;
        }
        let body = path.trim_start();
        (&line[..line.len() - body.len()], body)
    } else {
        ("", line)
    };
    let (raw, alias) = line
        .rsplit_once('?')
        .filter(|(p, _)| *p != r"\\" && !line.contains("://"))
        .unwrap_or((line, ""));
    Some((prefix, raw.trim(), alias.trim()))
}
fn parse_entry(line: &str, exe: &str, clean: bool) -> Option<Entry> {
    let (_, raw, alias) = entry_parts(line, exe)?;
    let mut path = expand(raw);
    if clean && !path.contains("://") {
        path = path.replace('"', "").replace('/', r"\");
        let unc = path.starts_with(r"\\");
        path = path
            .split('\\')
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(r"\");
        if unc {
            path.insert_str(0, r"\\");
        }
        if path.ends_with(':') {
            path.push('\\');
        }
    }
    (!path.is_empty()).then(|| Entry {
        path,
        alias: alias.to_owned(),
    })
}
pub fn identity(s: &str) -> String {
    s.trim()
        .trim_end_matches(['\\', '/'])
        .replace('/', r"\")
        .to_lowercase()
}
pub fn unique(entries: impl IntoIterator<Item = Entry>) -> Vec<Entry> {
    let mut seen = HashSet::new();
    entries
        .into_iter()
        .filter(|e| !e.path.trim().is_empty() && seen.insert(identity(&e.path)))
        .collect()
}
pub fn history() -> io::Result<Vec<Entry>> {
    match fs::read(home().join(HISTORY)) {
        Ok(data) => Ok(unique(
            decode(&data)?
                .lines()
                .map(|s| Entry::plain(s.trim().to_owned())),
        )),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}
// Applying a smaller limit updates open panels without deleting the old
// history file while the user may still undo the setting.
pub(crate) fn visible_history(cfg: &Config) -> Vec<Entry> {
    let limit = cfg.num("历史跳转保留数", 5).max(0) as usize;
    if limit == 0 {
        return Vec::new();
    }
    let mut rows = history().unwrap_or_default();
    rows.truncate(limit);
    rows
}

fn recent(path: &str, old: Vec<Entry>, limit: usize) -> Vec<Entry> {
    let mut list = unique(std::iter::once(Entry::plain(path.to_owned())).chain(old));
    list.truncate(limit);
    list
}
pub fn record(path: &str, cfg: &Config) -> io::Result<()> {
    let limit = cfg.num("历史跳转保留数", 5).max(0) as usize;
    let rows = recent(path, history()?, limit);
    save_history(&rows)
}
pub(crate) fn save_history(rows: &[Entry]) -> io::Result<()> {
    fs::create_dir_all(home().join("ICO"))?;
    replace(
        &home().join(HISTORY),
        &rows
            .iter()
            .map(|e| e.path.as_str())
            .collect::<Vec<_>>()
            .join("\r\n"),
    )
}

pub fn hotkey(text: &str) -> Option<(u32, u32)> {
    let mut key = text.trim();
    let mut mods = 0;
    while let Some(c) = key.as_bytes().first() {
        mods |= match c {
            b'^' => MOD_CONTROL,
            b'!' => MOD_ALT,
            b'+' => MOD_SHIFT,
            b'#' => MOD_WIN,
            _ => break,
        };
        key = &key[1..];
    }
    let k = key.trim_matches(['{', '}']).to_ascii_uppercase();
    let vk = match k.as_str() {
        "SPACE" => VK_SPACE,
        "TAB" => VK_TAB,
        "ENTER" => VK_RETURN,
        "ESC" | "ESCAPE" => VK_ESCAPE,
        "HOME" => VK_HOME,
        "END" => VK_END,
        "PGUP" => VK_PRIOR,
        "PGDN" => VK_NEXT,
        "INSERT" | "INS" => VK_INSERT,
        "DELETE" | "DEL" => VK_DELETE,
        "UP" => VK_UP,
        "DOWN" => VK_DOWN,
        "LEFT" => VK_LEFT,
        "RIGHT" => VK_RIGHT,
        "BACKSPACE" => VK_BACK,
        "APPSKEY" => VK_APPS,
        _ if k.len() == 1 && k.as_bytes()[0].is_ascii_alphanumeric() => k.as_bytes()[0] as u16,
        _ if k.starts_with('F') => {
            VK_F1
                + k[1..]
                    .parse::<u16>()
                    .ok()
                    .filter(|n| (1..=24).contains(n))?
                - 1
        }
        _ if k.starts_with("NUMPAD") => {
            VK_NUMPAD0 + k[6..].parse::<u16>().ok().filter(|n| *n < 10)?
        }
        _ => return None,
    };
    Some((mods, vk as u32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rainbow_switch_migrates_without_overriding_new_value_or_renaming_paths() {
        let old = "[基础配置]\n;外框跑马灯=关闭\n  外框跑马灯 = 开启\n[常用路径]\nD:\\外框跑马灯";
        let cfg = Config::from_text(old);
        assert!(cfg.on("彩虹外框", false));
        assert_eq!(cfg.lines("常用路径").next(), Some(r"D:\外框跑马灯"));
        let cfg = Config::from_text(
            "[基础配置]\n外框跑马灯=开启\n彩虹外框=关闭\n彩虹外框速度=12\n[常用路径]\nD:\\",
        );
        assert!(!cfg.on("彩虹外框", true));
        assert_eq!(cfg.num("彩虹外框速度", 5), 12);
        assert_eq!(cfg.lines("基础配置").count(), 2);
    }
    #[test]
    fn utf16_and_utf8() {
        let s = "[常用路径]\r\nD:\\资料";
        let data: Vec<_> = std::iter::once(0xfeff)
            .chain(s.encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(decode(&data).unwrap(), s);
        assert_eq!(decode(s.as_bytes()).unwrap(), s);
        assert!(decode(&data[..data.len() - 1]).is_err());
    }
    #[test]
    fn scoped_paths_and_comments() {
        let mut c=Config::from_text("[常用路径]\n;说明\nahk_exe QQ.exe=D:\\a=b?文档\nahk_exe Other.exe=D:\\a=b\n[基础配置]\n未知=保留\n空=\n");
        let shown = Entry {
            path: r"D:\a=b".into(),
            alias: "文档".into(),
        };
        assert_eq!(c.common("常用路径", "qq.EXE"), std::slice::from_ref(&shown));
        c.change_favorite(0, "qq.exe", &shown, None).unwrap();
        c.set("默认路径", r"C:\");
        assert_eq!(
            c.lines("常用路径").collect::<Vec<_>>(),
            [r"ahk_exe Other.exe=D:\a=b"]
        );
        assert!(c.text().contains(";说明"));
        assert_eq!(c.get("未知", ""), "保留");
        assert_eq!(c.get("空", "回退"), "回退");
    }
    #[test]
    fn normalize_unc_and_roots() {
        for (s, p) in [
            (
                r#""\\server\share\\foo/bar"?共享"#,
                r"\\server\share\foo\bar",
            ),
            (r"C:\\", r"C:\"),
            (r"\\?\C:\long", r"\\?\C:\long"),
            ("ftp://host/a", "ftp://host/a"),
        ] {
            assert_eq!(parse_entry(s, "", true).unwrap().path, p);
        }
    }
    #[test]
    fn mru_is_case_insensitive_and_bounded() {
        let old = [r"D:\b", r"C:\a", r"D:\c"]
            .map(|s| Entry::plain(s.into()))
            .to_vec();
        let now = recent(r"c:\A\", old, 2);
        assert_eq!(
            now.iter().map(|e| e.path.as_str()).collect::<Vec<_>>(),
            [r"c:\A\", r"D:\b"]
        );
        assert!(recent("C:\\", now, 0).is_empty());
    }
    #[test]
    fn keys() {
        assert_eq!(
            hotkey("^+{F12}"),
            Some((MOD_CONTROL | MOD_SHIFT, VK_F12 as u32))
        );
        assert_eq!(hotkey("^g"), Some((MOD_CONTROL, 71)));
        assert_eq!(hotkey("^F25"), None);
        assert_eq!(hotkey(""), None);
    }
}
