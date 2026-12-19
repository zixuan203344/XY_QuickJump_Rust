use crate::home;
use std::{
    ffi::{OsStr, OsString},
    os::windows::ffi::OsStringExt,
    path::{Component, Path, PathBuf, Prefix},
    ptr::null,
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::{
            Diagnostics::ToolHelp::*,
            Threading::{
                OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
            },
        },
        UI::WindowsAndMessaging::{FindWindowW, GetWindowThreadProcessId},
    },
};

pub const KEY: &str = "Everything64.dll路径";
const DLL: &str = "Everything64.dll";

pub enum Location {
    Installed(PathBuf),
    Bundled(PathBuf),
    Missing,
}

impl Location {
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::Installed(p) | Self::Bundled(p) => Some(p),
            Self::Missing => None,
        }
    }
}

pub fn local_sdk(path: &Path) -> bool {
    path.is_absolute()
        && matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)|Prefix::VerbatimDisk(_)))
        && path
            .file_name()
            .is_some_and(|s| s.eq_ignore_ascii_case(OsStr::new(DLL)))
        && path.is_file()
}

fn everything_exe(name: &str) -> bool {
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    if !ext.eq_ignore_ascii_case("exe") {
        return false;
    }
    let stem = stem.split_once('-').map_or(stem, |(base, version)| {
        if version.starts_with("1.") {
            base
        } else {
            stem
        }
    });
    ["Everything", "Everything64", "Everything32"]
        .iter()
        .any(|n| stem.eq_ignore_ascii_case(n))
}

fn sdk_in(dir: &Path) -> Option<PathBuf> {
    ["SDK", "", r"SDK\dll", r"SDK\x64", r"SDK\bin", "Plugins"]
        .into_iter()
        .map(|sub| dir.join(sub).join(DLL))
        .find(|p| local_sdk(p))
}

fn for_process(pid: u32) -> Option<PathBuf> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut n);
        CloseHandle(process);
        if ok == 0 {
            return None;
        }
        let exe = PathBuf::from(OsString::from_wide(&buf[..n as usize]));
        if !everything_exe(exe.file_name()?.to_str()?) {
            return None;
        }
        sdk_in(exe.parent()?)
    }
}

fn running_sdk() -> Option<PathBuf> {
    unsafe {
        // Prefer the tray instance used by the default Everything IPC endpoint.
        let window = FindWindowW(w!("EVERYTHING_TASKBAR_NOTIFICATION"), null());
        let mut primary = 0;
        if !window.is_null() {
            GetWindowThreadProcessId(window, &mut primary);
            if let Some(path) = for_process(primary) {
                return Some(path);
            }
        }
        // Named instances and background-only installations may have no such window.
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = None;
        let mut ok = Process32FirstW(snapshot, &mut entry);
        while ok != 0 {
            let name = &entry.szExeFile;
            if entry.th32ProcessID != primary && matches!(name[0], 69 | 101) {
                let length = name.iter().position(|&u| u == 0).unwrap_or(name.len());
                if everything_exe(&String::from_utf16_lossy(&name[..length])) {
                    found = for_process(entry.th32ProcessID);
                    if found.is_some() {
                        break;
                    }
                }
            }
            ok = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
        found
    }
}

pub fn detect() -> Location {
    if let Some(path) = running_sdk() {
        return Location::Installed(path);
    }
    let bundled = home().join("plugin").join(DLL);
    if local_sdk(&bundled) {
        Location::Bundled(bundled)
    } else {
        Location::Missing
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn handles_release_and_alpha_executables() {
        for exe in ["Everything.exe", "everything64.EXE", "Everything-1.5a.exe"] {
            assert!(everything_exe(exe));
        }
        for other in [
            "EverythingToolbar.exe",
            "Everything-setup.exe",
            "Everything64.dll",
        ] {
            assert!(!everything_exe(other));
        }
    }
    #[test]
    fn supports_standalone_sdk_and_rejects_other_files() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
        assert_eq!(sdk_in(&assets), Some(assets.join(DLL)));
        assert!(!local_sdk(&assets.join("get_tabs.lua")));
        assert!(!local_sdk(Path::new(r"plugin\Everything64.dll")));
        assert!(!local_sdk(Path::new(r"\\fileserver\SDK\Everything64.dll")));
    }
}
