//! Look up just the drive selected by the user. Never mount drives, change
//! credentials, or redirect a local volume to a stale network mapping.
use crate::wide;
use std::{
    io,
    path::{Component, Path, Prefix},
    ptr::null_mut,
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        NetworkManagement::WNet::WNetGetConnectionW,
        Storage::FileSystem::GetDriveTypeW,
        System::{
            Registry::*,
            WindowsProgramming::{DRIVE_NO_ROOT_DIR, DRIVE_REMOTE, DRIVE_UNKNOWN},
        },
    },
};

fn drive(path: &str) -> Option<u8> {
    match path.as_bytes() {
        [letter, b':', b'\\' | b'/', ..] if letter.is_ascii_alphabetic() => {
            Some(letter.to_ascii_uppercase())
        }
        _ => None,
    }
}

pub(super) fn missing(err: &io::Error) -> bool {
    err.kind() == io::ErrorKind::NotFound
        || matches!(
            err.raw_os_error().map(|e| e as u32),
            Some(
                ERROR_INVALID_DRIVE
                    | ERROR_BAD_NETPATH
                    | ERROR_BAD_NET_NAME
                    | ERROR_CONNECTION_UNAVAIL
                    | ERROR_NOT_CONNECTED
            )
        )
}

pub(super) fn share_root(path: &Path) -> bool {
    matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..)))
        && path.parent().is_none()
}

// A connection can be absent from the elevated token but still remembered in
// this user's profile. Read only RemotePath and only if the drive is absent.
fn remote(letter: u8) -> Option<String> {
    let root = [letter as u16, b':' as u16, b'\\' as u16, 0];
    let kind = unsafe { GetDriveTypeW(root.as_ptr()) };
    if !matches!(kind, DRIVE_REMOTE | DRIVE_NO_ROOT_DIR | DRIVE_UNKNOWN) {
        return None;
    }
    let local = [root[0], root[1], 0];
    let mut buf = vec![0u16; 512];
    let mut n = buf.len() as u32;
    let query = |buf: &mut [u16], len: &mut u32| unsafe {
        WNetGetConnectionW(local.as_ptr(), buf.as_mut_ptr(), len)
    };
    let mut status = query(&mut buf, &mut n);
    if status == ERROR_MORE_DATA && n <= 32768 {
        buf.resize(n as usize, 0);
        status = query(&mut buf, &mut n);
    }
    if status != ERROR_SUCCESS {
        if kind == DRIVE_REMOTE && status != ERROR_CONNECTION_UNAVAIL {
            return None;
        }
        let key = wide(&format!(r"Network\{}", letter as char));
        let mut bytes = 0;
        let read = |data, size| unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                w!("RemotePath"),
                RRF_RT_REG_SZ,
                null_mut(),
                data,
                size,
            )
        };
        if read(null_mut(), &mut bytes) != ERROR_SUCCESS
            || !(2..=65536).contains(&bytes)
            || bytes % 2 != 0
        {
            return None;
        }
        buf.resize(bytes as usize / 2, 0);
        if read(buf.as_mut_ptr().cast(), &mut bytes) != ERROR_SUCCESS {
            return None;
        }
    }
    String::from_utf16(&buf[..buf.iter().position(|&c| c == 0)?]).ok()
}

fn expand(path: &str, lookup: impl FnOnce(u8) -> Option<String>) -> Option<String> {
    let mut root = lookup(drive(path)?)?;
    let Some(Component::Prefix(prefix)) = Path::new(&root).components().next() else {
        return None;
    };
    if !matches!(prefix.kind(), Prefix::UNC(host, share) if !host.is_empty() && !share.is_empty()) {
        return None;
    }
    let len = root.trim_end_matches(['\\', '/']).len();
    root.truncate(len);
    root.push('\\');
    root.extend(path[3..].trim_start_matches(['\\', '/']).chars().map(|c| {
        if c == '/' {
            '\\'
        } else {
            c
        }
    }));
    Some(root)
}

pub(super) fn alternate(path: &str) -> Option<String> {
    expand(path, remote)
}

pub(super) fn absent_drive(path: &str) -> bool {
    let drives = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
    drives != 0 && drive(path).is_some_and(|d| drives & (1 << (d - b'A')) == 0)
}

pub(crate) fn possibly_remote(path: &str, visible_drives: u32) -> bool {
    path.starts_with(r"\\")
        || path.starts_with("//")
        || drive(path).is_some_and(|d| visible_drives & (1 << (d - b'A')) == 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drive_root_and_subfolders_preserve_the_share_and_unicode() {
        let mapped = |letter| (letter == b'Y').then(|| r"\\NAS\共享资料\部门\".to_owned());
        assert_eq!(
            expand(r"y:\", mapped).as_deref(),
            Some(r"\\NAS\共享资料\部门\")
        );
        assert_eq!(
            expand("Y:/设计/文件 01", mapped).as_deref(),
            Some(r"\\NAS\共享资料\部门\设计\文件 01")
        );
        for input in [
            r"Y:relative",
            r"\\NAS\共享资料",
            r"\\?\Y:\docs",
            r"Z:\",
            "ftp://server/path",
        ] {
            assert_eq!(expand(input, mapped), None);
        }
        for invalid in [r"C:\local", r"\\?\C:\local", r"\\NAS", r"\\.\Y:"] {
            assert!(expand(r"Y:\folder", |_| Some(invalid.into())).is_none());
        }
    }
    #[test]
    fn direct_shares_and_absent_drives_use_the_network_queue() {
        assert!(share_root(Path::new(r"\\server\share\")));
        assert!(!share_root(Path::new(r"\\server\share\child")));
        assert!(possibly_remote(r"\\server\share", u32::MAX));
        assert!(possibly_remote(r"Y:\work", 1 << 2));
        assert!(!possibly_remote(r"C:\work", 1 << 2));
        assert!(!missing(&io::Error::from_raw_os_error(
            ERROR_ACCESS_DENIED as i32
        )));
    }
}
