use super::{header, Config};
use anyhow::{anyhow, ensure, Context, Result};
use chrono::Local;
use std::{
    collections::HashMap,
    fs::{self, File},
    io,
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

const BASE: &str = "基础配置";
const COUNTERS: [&str; 3] = ["自动弹出常驻窗口次数", "自动弹出菜单计数", "手动弹出计数"];

// Keep the original encoding, BOM and line endings. Never truncate another
// backup, including when two resets land in the same clock tick.
fn backup(root: &Path, stamp: &str) -> io::Result<PathBuf> {
    let mut source = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(root.join("个人配置.ini"))?;
    let dir = root.join("backups");
    fs::create_dir_all(&dir)?;
    let mut index = 1;
    loop {
        let path = dir.join(format!("个人配置-{stamp}-{index}.ini"));
        let mut file = match File::options()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(&path)
        {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                index += 1;
                continue;
            }
            Err(e) => return Err(e),
        };
        if let Err(e) = io::copy(&mut source, &mut file).and_then(|_| file.sync_all()) {
            drop(file);
            let _ = fs::remove_file(&path);
            return Err(e);
        }
        return Ok(path);
    }
}

pub(super) fn reset(root: &Path, original: &Config) -> io::Result<(Config, PathBuf)> {
    let path = backup(root, &Local::now().format("%Y%m%d-%H%M%S").to_string())?;
    let mut defaults = Config::from_text(include_str!("../../assets/default.ini"));
    // Keeping the opening values here makes subsequent increments on disk
    // independent changes when we merge at Save. History is a separate file.
    for key in COUNTERS {
        defaults.set(key, original.get(key, "0"));
    }
    Ok((defaults, path))
}

pub(super) fn save(original: &Config, draft: &Config) -> Result<()> {
    xyjump::config::edit_settings(|| save_locked(original, draft))
}

fn save_locked(original: &Config, draft: &Config) -> Result<()> {
    let disk = Config::existing().context("无法读取原文件，未写入或新建配置")?;
    let current = disk.text();
    let edited = draft.text();
    if edited == current {
        return Ok(());
    }
    let initial = original.text();
    if edited == initial {
        return Ok(());
    }
    let merged;
    let output = if current == initial {
        draft
    } else {
        merged = merge(
            &Snapshot::new(original, &initial),
            &Snapshot::new(draft, &edited),
            &Snapshot::new(&disk, &current),
        )?;
        if merged.text() == current {
            return Ok(());
        }
        &merged
    };
    ensure!(
        Config::existing()?.text() == current,
        "保存期间磁盘配置再次变化，未写入文件。请重试。"
    );
    output.save()?;
    Ok(())
}

fn assignments(cfg: &Config) -> impl Iterator<Item = (&str, &str)> {
    cfg.lines(BASE).filter_map(|line| {
        let (key, value) = line.split_once('=')?;
        Some((key.trim(), value.trim()))
    })
}

// Only index concurrent edits. Config::get deliberately conflates an absent
// key and an explicit blank, which are different edits in the INI editor.
struct Snapshot<'a> {
    config: &'a Config,
    text: &'a str,
    values: HashMap<String, &'a str>,
    sections: Vec<&'a str>,
}

impl<'a> Snapshot<'a> {
    fn new(config: &'a Config, text: &'a str) -> Self {
        let mut values = HashMap::new();
        for (key, value) in assignments(config) {
            values.entry(key.to_ascii_lowercase()).or_insert(value);
        }
        Self {
            config,
            text,
            values,
            sections: text.lines().filter_map(header).collect(),
        }
    }

    fn value(&self, key: &str) -> Option<&str> {
        let value = self.values.get(key).copied();
        if COUNTERS.contains(&key) && value.is_none_or(str::is_empty) {
            Some("0")
        } else {
            value
        }
    }

    fn same_list(&self, other: &Self, name: &str) -> bool {
        self.sections.contains(&name) == other.sections.contains(&name)
            && self.config.lines(name).eq(other.config.lines(name))
    }
}

fn conflict(item: &str) -> anyhow::Error {
    anyhow!("「{item}」在设置窗口和磁盘中均有修改，无法安全合并。\r\n文件未被覆盖，窗口中的修改仍保留。请先从「高级配置」复制需要保留的内容，再取消并重新打开设置。")
}

// Replay one side's edits on both the ancestor and the other side. Accept
// only an exact reconstruction of the source: deletions, changed comments,
// duplicate keys and reordered sections must never silently disappear.
fn replay(base: &Snapshot, source: &Snapshot, target: &Snapshot) -> Result<Option<Config>> {
    let mut check = base.config.clone();
    let mut result = target.config.clone();
    for (key, value) in assignments(source.config) {
        let id = key.to_ascii_lowercase();
        let before = base.value(&id);
        let after = source.value(&id);
        if before == after || source.values[&id] != value {
            continue;
        }
        check.set(key, value);
        let current = target.value(&id);
        if current != after {
            ensure!(current == before, conflict(key));
            result.set(key, value);
        }
    }
    for &name in &source.sections {
        if name == BASE || base.same_list(source, name) {
            continue;
        }
        let lines = source
            .config
            .lines(name)
            .map(str::to_owned)
            .collect::<Vec<_>>();
        check.set_lines(name, &lines);
        if !source.same_list(target, name) {
            ensure!(base.same_list(target, name), conflict(name));
            result.set_lines(name, &lines);
        }
    }
    Ok((check.text() == source.text).then_some(result))
}

fn merge(base: &Snapshot, draft: &Snapshot, disk: &Snapshot) -> Result<Config> {
    ensure!(
        !base.sections.contains(&BASE) || disk.sections.contains(&BASE),
        conflict(BASE)
    );
    if let Some(merged) = replay(base, draft, disk)? {
        return Ok(merged);
    }
    // Advanced edits and a full reset may change the document structure.
    // Retain that document intact and replay independent disk updates on it.
    replay(base, disk, draft)?.ok_or_else(|| conflict("配置结构或注释"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn concurrent(base: &Config, draft: &Config, disk: &Config) -> Result<Config> {
        merge(
            &Snapshot::new(base, &base.text()),
            &Snapshot::new(draft, &draft.text()),
            &Snapshot::new(disk, &disk.text()),
        )
    }

    #[test]
    fn independent_edits_preserve_external_lines_comments_and_counter() {
        let base = Config::from_text(
            "[基础配置]\n热键=^g\n其他=旧\n手动弹出计数=1\n[常用路径]\na\n[窗口列表1]\n进程=a",
        );
        let mut draft = base.clone();
        draft.set("热键", "^k");
        draft.set_lines("常用路径", &["b".into()]);
        let disk = Config::from_text(";新说明\n[基础配置]\n热键=^g\n其他=新\n手动弹出计数=2\n扩展=x=y\n[常用路径]\n;保留注释\na\n[窗口列表1]\n进程=b\n[第三方]\n数据");
        let saved = concurrent(&base, &draft, &disk).unwrap();
        assert_eq!(
            saved.text(),
            disk.text()
                .replace("热键=^g", "热键=^k")
                .replace("\r\na\r\n", "\r\nb\r\n")
        );
    }

    #[test]
    fn identical_concurrent_values_coalesce_but_divergence_or_deletion_conflicts() {
        let base = Config::from_text("[基础配置]\nSDK=\n[常用路径]\na");
        let mut draft = base.clone();
        draft.set("SDK", "x");
        draft.set_lines("常用路径", &["b".into()]);
        let disk = Config::from_text("[基础配置]\nsdk = x\n;说明\n[常用路径]\nb");
        assert_eq!(
            concurrent(&base, &draft, &disk).unwrap().text(),
            disk.text()
        );
        for other in [
            "[基础配置]\nsdk=y\n[常用路径]\na",
            "[基础配置]\n[常用路径]\na",
            "[基础配置]\nSDK=\n[常用路径]\nc",
            "[基础配置]\nSDK=",
        ] {
            assert!(concurrent(&base, &draft, &Config::from_text(other)).is_err());
        }
    }

    #[test]
    fn raw_changes_keep_disk_increments_and_reject_ambiguous_structure() {
        let base = Config::from_text(";旧说明\n[基础配置]\n手动弹出计数=3\n删除=1");
        let draft = Config::from_text(";新说明\n[基础配置]\n手动弹出计数=3");
        let mut disk = base.clone();
        disk.set("手动弹出计数", "4");
        let saved = concurrent(&base, &draft, &disk).unwrap();
        assert_eq!(saved.text(), ";新说明\r\n[基础配置]\r\n手动弹出计数=4\r\n");
        disk.set("删除", "2");
        assert!(concurrent(&base, &draft, &disk).is_err());
        let external = Config::from_text(";另一说明\n[基础配置]\n手动弹出计数=3\n删除=1");
        assert!(concurrent(&base, &draft, &external).is_err());
    }

    #[test]
    fn reset_backs_up_exact_bytes_before_replacing_the_draft() {
        let root = std::env::temp_dir().join(format!(
            "xy-reset-{}-{}",
            std::process::id(),
            Local::now().timestamp_micros()
        ));
        fs::create_dir(&root).unwrap();
        let file = root.join("个人配置.ini");
        let base = Config::from_text("[基础配置]\n界面风格=经典\n手动弹出计数=3");
        assert!(reset(&root, &base).is_err());
        assert!(!file.exists());
        let bytes = b"\xef\xbb\xbf;note\n[custom]\nabc=x\r\n";
        fs::write(&file, bytes).unwrap();
        let dir = root.join("backups");
        fs::write(&dir, b"not a directory").unwrap();
        assert!(reset(&root, &base).is_err());
        fs::remove_file(&dir).unwrap();
        let first = backup(&root, "same-time").unwrap();
        fs::write(&file, b"\xff\xfeA\0").unwrap();
        let second = backup(&root, "same-time").unwrap();
        assert_eq!(fs::read(first).unwrap(), bytes);
        assert_eq!(fs::read(second).unwrap(), b"\xff\xfeA\0");
        let (defaults, path) = reset(&root, &base).unwrap();
        assert_eq!(path.parent(), Some(dir.as_path()));
        assert_eq!(fs::read(path).unwrap(), fs::read(&file).unwrap());
        assert_eq!(defaults.get("手动弹出计数", ""), "3");
        let mut disk = base.clone();
        disk.set("手动弹出计数", "4");
        disk.set("自动弹出菜单计数", "1");
        let saved = concurrent(&base, &defaults, &disk).unwrap();
        assert_eq!(saved.get("手动弹出计数", ""), "4");
        assert_eq!(saved.get("自动弹出菜单计数", ""), "1");
        assert_eq!(saved.get("界面风格", ""), "现代");
        disk.set("界面风格", "自定义");
        assert!(concurrent(&base, &defaults, &disk).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
