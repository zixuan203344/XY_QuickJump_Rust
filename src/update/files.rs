use super::FILES;
use anyhow::{ensure, Context, Result};
use semver::Version;
use std::{
    fs::{self, File},
    io::{self, Cursor, Read},
    os::windows::{ffi::OsStrExt, fs::MetadataExt},
    path::Path,
    ptr::null_mut,
};
use windows_sys::Win32::Storage::FileSystem::*;
use zip::{HasZipMetadata, ZipArchive};

const MAX_UNPACKED: u64 = 64 * 1024 * 1024;

pub(super) fn stage(bytes: &[u8], version: &Version, next: &Path) -> Result<()> {
    unpack(bytes, next)?;
    for name in FILES.into_iter().filter(|name| name.ends_with(".exe")) {
        check_version(&next.join(name), version).with_context(|| format!("无法验证 {name}"))?;
    }
    Ok(())
}

fn unpack(bytes: &[u8], next: &Path) -> Result<()> {
    // zip 6 按名称合并同名条目。先从 ZIP 尾记录读取原始数量，避免遗漏重复文件。
    let (_, end) = bytes
        .windows(22)
        .rev()
        .take(u16::MAX as usize + 1)
        .enumerate()
        .find(|(n, e)| {
            e.starts_with(b"PK\x05\x06") && u16::from_le_bytes([e[20], e[21]]) as usize == *n
        })
        .context("更新包不是有效的 ZIP 文件")?;
    let count = u16::from_le_bytes([end[10], end[11]]) as usize;
    ensure!(
        (FILES.len()..=FILES.len() + 1).contains(&count),
        "更新包文件数量不符"
    );
    let mut zip = ZipArchive::new(Cursor::new(bytes)).context("读取更新包失败")?;
    let directory = zip.index_for_name("plugin/").is_some();
    ensure!(
        zip.len() == count && count == FILES.len() + usize::from(directory),
        "更新包中有重复或多余的文件"
    );
    ensure!(present(next, true)?, "更新目录不存在");
    fs::create_dir(next.join("plugin")).context("无法创建更新包插件目录")?;
    let mut remaining = MAX_UNPACKED;
    // 仅用本地白名单构造路径，不对压缩包中的路径做兼容转换。
    for name in FILES.into_iter().chain(directory.then_some("plugin/")) {
        let mut entry = zip
            .by_name(name)
            .with_context(|| format!("更新包缺少或无法读取 {name}"))?;
        let dir = name == "plugin/";
        let attrs = entry.get_metadata().external_attributes;
        let kind = (attrs >> 16) & 0o170000;
        ensure!(
            attrs & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DEVICE) == 0
                && (dir || attrs & FILE_ATTRIBUTE_DIRECTORY == 0)
                && (kind == 0 || kind == if dir { 0o040000 } else { 0o100000 }),
            "更新包包含链接或异常文件：{name}"
        );
        let size = entry.size();
        if dir {
            ensure!(
                size == 0 && entry.read(&mut [0]).context("读取插件目录失败")? == 0,
                "插件目录异常"
            );
            continue;
        }
        ensure!(
            size > 0 && size <= remaining,
            "更新包文件为空或解压后过大：{name}"
        );
        let mut out =
            File::create_new(next.join(name)).with_context(|| format!("无法创建 {name}"))?;
        // 不信任目录中声明的大小，多读取一个字节以检查实际长度及 CRC。
        let written = io::copy(&mut entry.take(size + 1), &mut out)
            .with_context(|| format!("解压 {name} 失败"))?;
        ensure!(written == size, "更新包文件长度不符：{name}");
        out.sync_all()
            .with_context(|| format!("写入 {name} 失败"))?;
        remaining -= size;
    }
    Ok(())
}

fn wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn check_version(path: &Path, version: &Version) -> Result<()> {
    let path = wide_path(path);
    let size = unsafe { GetFileVersionInfoSizeW(path.as_ptr(), null_mut()) };
    ensure!(
        (1..=MAX_UNPACKED).contains(&u64::from(size)),
        "无有效的 Windows 版本信息"
    );
    let mut data = vec![0u8; size as usize];
    let mut block = null_mut();
    let mut len = 0;
    let info = unsafe {
        ensure!(
            GetFileVersionInfoW(path.as_ptr(), 0, size, data.as_mut_ptr().cast()) != 0
                && VerQueryValueW(
                    data.as_ptr().cast(),
                    windows_sys::core::w!("\\"),
                    &mut block,
                    &mut len
                ) != 0
                && !block.is_null()
                && len as usize >= size_of::<VS_FIXEDFILEINFO>(),
            "无法读取 Windows 文件版本"
        );
        block.cast::<VS_FIXEDFILEINFO>().read_unaligned()
    };
    ensure!(
        info.dwSignature == VS_FFI_SIGNATURE as u32 && info.dwFileType == VFT_APP as u32,
        "不是有效的 Windows 应用程序"
    );
    let actual = Version::new(
        (info.dwFileVersionMS >> 16).into(),
        (info.dwFileVersionMS & 0xffff).into(),
        (info.dwFileVersionLS >> 16).into(),
    );
    let revision = info.dwFileVersionLS & 0xffff;
    ensure!(
        actual == *version && revision == 0,
        "文件版本 {actual}.{revision} 与发布版本 {version} 不符"
    );
    Ok(())
}

// 只有确实不存在才返回 false；目录联接点也不能作为插件目录。
fn present(path: &Path, directory: bool) -> Result<bool> {
    let meta = match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        result => result.with_context(|| format!("无法检查 {}", path.display()))?,
    };
    ensure!(
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
            && if directory {
                meta.is_dir()
            } else {
                meta.is_file()
            },
        "更新路径为链接或类型不符：{}",
        path.display()
    );
    Ok(true)
}

// 同卷移动，不允许覆盖已有目标（包括回滚时新出现的文件）。
fn move_file(from: &Path, to: &Path) -> io::Result<()> {
    if unsafe {
        MoveFileExW(
            wide_path(from).as_ptr(),
            wide_path(to).as_ptr(),
            MOVEFILE_WRITE_THROUGH,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[derive(Debug)]
pub(super) struct IncompleteRollback;

impl std::fmt::Display for IncompleteRollback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("回滚未完成，请先恢复旧版文件再启动")
    }
}

pub(super) fn install(
    root: &Path,
    next: &Path,
    backup: &Path,
    restart: impl FnOnce() -> Result<()>,
) -> Result<()> {
    for dir in [root, next, backup, &next.join("plugin")] {
        ensure!(present(dir, true)?, "缺少更新目录：{}", dir.display());
    }
    ensure!(
        present(&backup.join(FILES[0]), false)?,
        "缺少旧版主程序备份"
    );
    fs::create_dir(backup.join("plugin")).context("无法创建插件备份目录")?;
    let plugin = root.join("plugin");
    let created = !present(&plugin, true)?;
    if created {
        fs::create_dir(&plugin).context("无法创建插件目录")?;
    }
    let paths = FILES.map(|name| {
        // 备份中的主程序副本正在执行本次更新，原件暂存在 next，供失败时还原。
        let saved = if name == FILES[0] {
            next.join("previous.exe")
        } else {
            backup.join(name)
        };
        (next.join(name), root.join(name), saved)
    });
    let mut undo = Vec::with_capacity(FILES.len() * 2);
    let result = (|| {
        for (name, (source, target, saved)) in FILES.into_iter().zip(&paths) {
            ensure!(present(source, false)?, "缺少新版文件：{name}");
            if present(target, false)? {
                move_file(target, saved).with_context(|| format!("备份 {name} 失败"))?;
                undo.push((saved, target));
            } else {
                ensure!(name.starts_with("plugin/"), "缺少原程序：{name}");
            }
            move_file(source, target).with_context(|| format!("替换 {name} 失败"))?;
            undo.push((target, source));
        }
        restart().context("启动新版程序失败")
    })();
    if let Err(mut error) = result {
        let mut incomplete = false;
        for (from, to) in undo.into_iter().rev() {
            if let Err(e) = move_file(from, to) {
                incomplete = true;
                error = error.context(format!("回滚失败，无法还原 {}：{e}", to.display()));
            }
        }
        if created {
            if let Err(e) = fs::remove_dir(&plugin) {
                error = error.context(format!("回滚失败，无法移除新建的插件目录：{e}"));
            }
        }
        return Err(if incomplete {
            error.context(IncompleteRollback)
        } else {
            error
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Write, os::windows::fs::OpenOptionsExt};
    use zip::{write::SimpleFileOptions, ZipWriter};

    fn temporary(test: impl FnOnce(&Path)) {
        let dir = std::env::temp_dir().join(format!(
            "xy-update-{}-{:?}-{}",
            std::process::id(),
            std::thread::current().id(),
            chrono::Local::now().timestamp_micros()
        ));
        fs::create_dir(&dir).unwrap();
        test(&dir);
        fs::remove_dir_all(dir).unwrap();
    }

    fn archive(names: &[&str], link: Option<&str>) -> Vec<u8> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default();
        for &name in names {
            if Some(name) == link {
                zip.add_symlink(name, "../个人配置.ini", options).unwrap();
            } else if name == "plugin/" {
                zip.add_directory(name, options).unwrap();
            } else {
                zip.start_file(name, options).unwrap();
                zip.write_all(name.as_bytes()).unwrap();
            }
        }
        zip.finish().unwrap().into_inner()
    }

    #[test]
    fn zip_only_accepts_the_distribution_files() {
        let mut names = FILES.to_vec();
        names.push("plugin/");
        temporary(|next| {
            unpack(&archive(&names, None), next).unwrap();
            for name in FILES {
                assert_eq!(fs::read(next.join(name)).unwrap(), name.as_bytes());
            }
        });
        for extra in [
            "../个人配置.ini",
            "plugin\\get_tabs.lua",
            "ICO/历史跳转.ini",
        ] {
            names[FILES.len()] = extra;
            temporary(|dir| {
                let next = dir.join("next");
                fs::create_dir(&next).unwrap();
                assert!(unpack(&archive(&names, None), &next).is_err());
                assert!(!dir.join("个人配置.ini").exists());
            });
        }
        temporary(|next| assert!(unpack(&archive(&FILES, Some(FILES[3])), next).is_err()));
        temporary(|next| assert!(unpack(&archive(&FILES[..3], None), next).is_err()));
        temporary(|next| {
            let err = stage(&archive(&FILES, None), &Version::new(1, 2, 3), next).unwrap_err();
            assert!(format!("{err:#}").contains("Windows"));
        });
    }

    #[test]
    fn zip_rejects_false_or_excessive_expanded_sizes() {
        let mut bytes = archive(&FILES, None);
        let start = ZipArchive::new(Cursor::new(&bytes))
            .unwrap()
            .central_directory_start() as usize;
        for size in [1u32, MAX_UNPACKED as u32 + 1] {
            bytes[start + 24..start + 28].copy_from_slice(&size.to_le_bytes());
            temporary(|next| assert!(unpack(&bytes, next).is_err()));
        }
    }

    fn prepared(test: impl FnOnce(&Path, &Path, &Path)) {
        temporary(|dir| {
            let [root, next, backup] = ["root", "next", "backup"].map(|name| dir.join(name));
            for path in [&root, &next, &backup] {
                fs::create_dir(path).unwrap();
            }
            unpack(&archive(&FILES, None), &next).unwrap();
            for name in &FILES[..2] {
                fs::write(root.join(name), b"old").unwrap();
            }
            fs::copy(root.join(FILES[0]), backup.join(FILES[0])).unwrap();
            let _helper = lock(&backup.join(FILES[0]));
            test(&root, &next, &backup);
            assert_eq!(fs::read(backup.join(FILES[0])).unwrap(), b"old");
        });
    }

    fn lock(path: &Path) -> File {
        File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(path)
            .unwrap()
    }

    #[test]
    fn install_preserves_user_files_and_backs_up_only_existing_files() {
        prepared(|root, next, backup| {
            let personal = ["个人配置.ini", "ICO/历史跳转.ini", "plugin/custom.lua"];
            for name in personal {
                let path = root.join(name);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, b"user").unwrap();
            }
            fs::write(root.join(FILES[2]), b"old dll").unwrap();
            install(root, next, backup, || {
                for name in FILES {
                    assert_eq!(fs::read(root.join(name))?, name.as_bytes());
                }
                Ok(())
            })
            .unwrap();
            assert_eq!(fs::read(backup.join(FILES[1])).unwrap(), b"old");
            assert_eq!(fs::read(backup.join(FILES[2])).unwrap(), b"old dll");
            assert!(!backup.join(FILES[3]).exists());
            for name in personal {
                assert_eq!(fs::read(root.join(name)).unwrap(), b"user");
            }
        });
    }

    #[test]
    fn locked_replacement_restores_even_the_file_just_backed_up() {
        prepared(|root, next, backup| {
            fs::create_dir(root.join("plugin")).unwrap();
            fs::write(root.join(FILES[3]), b"old lua").unwrap();
            let _blocked = lock(&next.join(FILES[3]));
            assert!(install(root, next, backup, || panic!("不能启动不完整的新版")).is_err());
            assert_eq!(fs::read(root.join(FILES[0])).unwrap(), b"old");
            assert_eq!(fs::read(root.join(FILES[1])).unwrap(), b"old");
            assert!(!root.join(FILES[2]).exists());
            assert_eq!(fs::read(root.join(FILES[3])).unwrap(), b"old lua");
        });
    }

    #[test]
    fn restart_failure_restores_old_files_and_removes_new_directory() {
        prepared(|root, next, backup| {
            let err = install(root, next, backup, || {
                assert_eq!(fs::read(root.join(FILES[3]))?, FILES[3].as_bytes());
                anyhow::bail!("启动被拒绝")
            })
            .unwrap_err();
            assert!(format!("{err:#}").contains("启动被拒绝"));
            for name in &FILES[..2] {
                assert_eq!(fs::read(root.join(name)).unwrap(), b"old");
            }
            assert!(!root.join("plugin").exists());
        });
    }

    #[test]
    fn rollback_reports_locked_backup_and_keeps_restoring_other_files() {
        prepared(|root, next, backup| {
            let mut blocked = None;
            let err = install(root, next, backup, || {
                blocked = Some(lock(&backup.join(FILES[1])));
                anyhow::bail!("启动失败")
            })
            .unwrap_err();
            assert!(format!("{err:#}").contains("回滚失败"));
            assert!(err.is::<IncompleteRollback>());
            assert_eq!(fs::read(backup.join(FILES[1])).unwrap(), b"old");
            assert_eq!(fs::read(root.join(FILES[0])).unwrap(), b"old");
        });
    }
}
