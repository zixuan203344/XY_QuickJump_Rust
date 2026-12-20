use super::LATEST;
use crate::wide;
use anyhow::{ensure, Context, Result};
use semver::Version;
use sha2::{Digest, Sha256};
use std::{
    ffi::c_void,
    io,
    mem::size_of_val,
    ptr::{from_ref, null, null_mut},
    sync::atomic::{AtomicU8, Ordering},
    time::{Duration, Instant},
};
use windows_sys::{core::w, Win32::Networking::WinHttp::*};

const RELEASES: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases");
const MAX_ZIP: usize = 64 * 1024 * 1024;

pub(super) enum Release {
    Current(String),
    New(Version, Vec<u8>),
}

enum Notice<'a> {
    Current(String),
    New(Version, &'a str),
}

pub(super) fn fetch(install: bool, progress: &AtomicU8) -> Result<Release> {
    let session = unsafe {
        Handle::new(WinHttpOpen(
            w!("XY-QuickJump"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            null(),
            null(),
            0,
        ))?
    };
    unsafe {
        ensure!(
            WinHttpSetTimeouts(session.0, 5000, 5000, 5000, 15000) != 0,
            "无法设置下载超时"
        );
    }
    let github = session.connect(w!("github.com"))?;
    let (request, status) = github.request(w!("HEAD"), github_path(LATEST)?)?;
    ensure!(redirect(status), "查询最新版本失败（HTTP {status}）");
    let url = request.location()?;
    let (version, tag) = match notice(&url, env!("CARGO_PKG_VERSION"))? {
        Notice::Current(message) => return Ok(Release::Current(message)),
        Notice::New(version, tag) => (version, tag),
    };

    if !install {
        return Ok(Release::Current(format!(
            "发现新版 v{version}，可立即更新。"
        )));
    }
    progress.store(1, Ordering::Relaxed);
    let name = format!("XY_QuickJump_Rust-{tag}-windows-x64.zip");
    let path = format!("{}/download/{tag}/{name}", github_path(RELEASES)?);
    let checksum = session.asset(&github, &format!("{path}.sha256"), 1024)?;
    let zip = session.asset(&github, &path, MAX_ZIP)?;
    progress.store(2, Ordering::Relaxed);
    verify(&zip, &checksum, &name)?;
    Ok(Release::New(version, zip))
}

fn github_path(url: &str) -> Result<&str> {
    url.strip_prefix("https://github.com")
        .filter(|path| path.starts_with('/'))
        .context("项目地址不是 GitHub HTTPS 地址")
}

fn notice<'a>(url: &'a str, current: &str) -> Result<Notice<'a>> {
    if url == RELEASES {
        return Ok(Notice::Current("暂未发布正式版。".into()));
    }
    let tag = url
        .strip_prefix(RELEASES)
        .and_then(|s| s.strip_prefix("/tag/"))
        .context("未找到项目版本标签")?;
    let latest = Version::parse(tag.strip_prefix('v').unwrap_or(tag)).context("版本标签无效")?;
    ensure!(latest.pre.is_empty(), "最新版本不是正式版");
    Ok(match latest.cmp_precedence(&Version::parse(current)?) {
        std::cmp::Ordering::Greater => Notice::New(latest, tag),
        std::cmp::Ordering::Equal => Notice::Current(format!("已是最新正式版 v{latest}。")),
        std::cmp::Ordering::Less => Notice::Current(format!("当前版本高于正式版 v{latest}。")),
    })
}

fn verify(zip: &[u8], checksum: &[u8], name: &str) -> Result<()> {
    let expected = std::str::from_utf8(checksum)
        .context("校验文件编码无效")?
        .trim_end_matches(['\r', '\n'])
        .strip_suffix(name)
        .and_then(|s| s.strip_suffix("  "))
        .context("校验文件与更新包名称不匹配")?;
    ensure!(
        expected.eq_ignore_ascii_case(&format!("{:x}", Sha256::digest(zip))),
        "更新包 SHA-256 校验失败"
    );
    Ok(())
}

fn redirect(status: u32) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

struct Handle(*mut c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}

impl Handle {
    fn new(raw: *mut c_void) -> Result<Self> {
        if raw.is_null() {
            Err(io::Error::last_os_error()).context("无法创建 HTTPS 连接")
        } else {
            Ok(Self(raw))
        }
    }

    fn connect(&self, host: *const u16) -> Result<Self> {
        unsafe { Self::new(WinHttpConnect(self.0, host, 443, 0)) }
    }

    fn request(&self, method: *const u16, path: &str) -> Result<(Self, u32)> {
        let mut status = 0u32;
        let mut bytes = size_of_val(&status) as u32;
        unsafe {
            let request = Self::new(WinHttpOpenRequest(
                self.0,
                method,
                wide(path).as_ptr(),
                null(),
                null(),
                null(),
                WINHTTP_FLAG_SECURE,
            ))?;
            let flags = WINHTTP_DISABLE_REDIRECTS;
            ensure!(
                WinHttpSetOption(
                    request.0,
                    WINHTTP_OPTION_DISABLE_FEATURE,
                    from_ref(&flags).cast(),
                    size_of_val(&flags) as u32
                ) != 0,
                "无法禁用自动重定向"
            );
            ensure!(
                WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0) != 0
                    && WinHttpReceiveResponse(request.0, null_mut()) != 0
                    && WinHttpQueryHeaders(
                        request.0,
                        WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                        null(),
                        (&mut status as *mut u32).cast(),
                        &mut bytes,
                        null_mut()
                    ) != 0,
                "GitHub 请求失败：{}",
                io::Error::last_os_error()
            );
            Ok((request, status))
        }
    }

    fn location(&self) -> Result<String> {
        let mut location = [0u16; 4096];
        let mut bytes = size_of_val(&location) as u32;
        unsafe {
            ensure!(
                WinHttpQueryHeaders(
                    self.0,
                    WINHTTP_QUERY_LOCATION,
                    null(),
                    location.as_mut_ptr().cast(),
                    &mut bytes,
                    null_mut()
                ) != 0,
                "无法读取 GitHub 重定向地址"
            );
        }
        String::from_utf16(&location[..bytes as usize / 2]).context("重定向地址编码无效")
    }

    fn asset(&self, github: &Self, path: &str, limit: usize) -> Result<Vec<u8>> {
        let (request, status) = github.request(w!("GET"), path)?;
        if !redirect(status) {
            return request.body(status, limit);
        }
        // GitHub signs the query string. Keep it intact, but never let it choose the host.
        let url = request.location()?;
        let path = url
            .strip_prefix("https://release-assets.githubusercontent.com")
            .filter(|s| s.starts_with('/'))
            .context("更新包重定向地址不是 GitHub 发布资源")?;
        let assets = self.connect(w!("release-assets.githubusercontent.com"))?;
        let (request, status) = assets.request(w!("GET"), path)?;
        request.body(status, limit)
    }

    fn body(&self, status: u32, limit: usize) -> Result<Vec<u8>> {
        ensure!(status == 200, "下载更新文件失败（HTTP {status}）");
        let start = Instant::now();
        let mut data = Vec::new();
        let mut buffer = [0u8; 32768];
        loop {
            ensure!(
                start.elapsed() < Duration::from_secs(120),
                "下载更新文件超时"
            );
            let mut count = 0;
            unsafe {
                ensure!(
                    WinHttpReadData(
                        self.0,
                        buffer.as_mut_ptr().cast(),
                        buffer.len() as u32,
                        &mut count
                    ) != 0,
                    "读取更新文件失败：{}",
                    io::Error::last_os_error()
                );
            }
            if count == 0 {
                ensure!(!data.is_empty(), "下载的更新文件为空");
                return Ok(data);
            }
            ensure!(data.len() + count as usize <= limit, "更新文件超过大小限制");
            data.extend_from_slice(&buffer[..count as usize]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_redirects_only_and_numeric_order() {
        let status = |tag: &str| {
            let url = format!("{RELEASES}/tag/{tag}");
            notice(&url, "0.2.9").map(|result| match result {
                Notice::New(version, _) => version.to_string(),
                Notice::Current(message) => message,
            })
        };
        assert_eq!(status("v0.2.10").unwrap(), "0.2.10");
        assert!(status("0.2.9").unwrap().contains("已是最新"));
        assert!(status("v0.2.9+build.1").unwrap().contains("已是最新"));
        assert!(status("v0.2.8").unwrap().contains("高于"));
        assert!(status("v1.0.0-beta.1").is_err());
        assert!(status("v1.0.0/other").is_err());
        assert!(notice("https://example.org/releases/tag/v1.0.0", "0.2.9").is_err());
        assert!(
            matches!(notice(RELEASES, "0.2.9"), Ok(Notice::Current(s)) if s.contains("暂未发布"))
        );
    }

    #[test]
    fn checksum_binds_bytes_and_exact_filename() {
        let checksum =
            b"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  update.zip\r\n";
        verify(b"abc", checksum, "update.zip").unwrap();
        assert!(verify(b"abd", checksum, "update.zip").is_err());
        assert!(verify(b"abc", checksum, "other.zip").is_err());
        assert!(verify(b"abc", &checksum[1..], "update.zip").is_err());
        assert!(verify(b"abc", b"\xff", "update.zip").is_err());
    }
}
