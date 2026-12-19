pub mod sdk;
mod worker;

pub use worker::worker_exit_code;

use crate::config::Config;
use std::{
    io::Write,
    os::windows::ffi::OsStrExt,
    path::Path,
    ptr::null_mut,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{FreeLibrary, HMODULE},
    System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
};

const EXCLUSIONS: &str = r"!C:\Windows* !?:\$RECYCLE.BIN* !?:\Users\*\AppData\Local\Temp\* !?:\Users\*\AppData\Roaming\*";

/// Includes starting the isolated SDK process, querying and returning its results.
pub const QUERY_TIMEOUT: Duration = Duration::from_secs(4);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Connected,
    Unavailable,
    MissingSdk,
    Timeout,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchResult {
    pub paths: Vec<String>,
    pub status: Status,
}

struct Library(HMODULE);
impl Drop for Library {
    fn drop(&mut self) {
        unsafe {
            FreeLibrary(self.0);
        }
    }
}

struct Session(unsafe extern "system" fn());
impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            (self.0)();
        }
    }
}

fn request(query: &str, cfg: &Config) -> Option<(String, u32)> {
    let query = query.trim();
    let max = cfg.num("返回的最多结果次数", 150);
    if max <= 0 || query.is_empty() || query.contains('\0') {
        return None;
    }
    let exclude = cfg.get("ev排除列表", EXCLUSIONS);
    if exclude.contains('\0') {
        return None;
    }
    Some((format!("{exclude} {query}"), max as u32))
}

// Only invoked in the disposable worker. Even the SDK's IPC send or cleanup
// can block, so the parent bounds the entire session, not just the reply.
fn run(query: &[u16], limit: u32, dll: &Path, out: &mut impl Write) -> Result<(), Status> {
    let path: Vec<u16> = dll.as_os_str().encode_wide().chain([0]).collect();
    unsafe {
        let module = LoadLibraryExW(path.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if module.is_null() {
            return Err(Status::MissingSdk);
        }
        let _library = Library(module);
        // 每个函数均在使用前校验导出名；仅在持有模块句柄期间调用 SDK。
        macro_rules! proc {
            ($name:literal, $sig:ty) => {
                std::mem::transmute::<unsafe extern "system" fn() -> isize, $sig>(
                    GetProcAddress(module, concat!("Everything_", $name, "\0").as_ptr())
                        .ok_or(Status::MissingSdk)?,
                )
            };
        }
        let set_search = proc!("SetSearchW", unsafe extern "system" fn(*const u16));
        let set_max = proc!("SetMax", unsafe extern "system" fn(u32));
        let execute = proc!("QueryW", unsafe extern "system" fn(i32) -> i32);
        let count = proc!("GetNumResults", unsafe extern "system" fn() -> u32);
        let full_path = proc!(
            "GetResultFullPathNameW",
            unsafe extern "system" fn(u32, *mut u16, u32) -> u32
        );
        let _session = Session(proc!("CleanUp", unsafe extern "system" fn()));
        set_search(query.as_ptr());
        set_max(limit);
        // 未运行 Everything 或 IPC 失败时不能继续读取上次查询的结果。
        if execute(1) == 0 {
            const EVERYTHING_ERROR_IPC: u32 = 2;
            let last_error = proc!("GetLastError", unsafe extern "system" fn() -> u32);
            return Err(if last_error() == EVERYTHING_ERROR_IPC {
                Status::Unavailable
            } else {
                Status::Failed
            });
        }
        let n = count().min(limit);
        if n == 0 {
            return Ok(());
        }
        let mut buffer = vec![0u16; 32768];
        for index in 0..n {
            let len = full_path(index, buffer.as_mut_ptr(), buffer.len() as u32) as usize;
            if len != 0 && len < buffer.len() {
                let path = String::from_utf16_lossy(&buffer[..len]);
                out.write_all(path.as_bytes())
                    .and_then(|_| out.write_all(&[0]))
                    .map_err(|_| Status::Failed)?;
            }
        }
        Ok(())
    }
}

pub fn same_settings(a: &Config, b: &Config) -> bool {
    a.on("启用ev进行搜索", true) == b.on("启用ev进行搜索", true)
        && [sdk::KEY, "ev排除列表", "返回的最多结果次数"]
            .iter()
            .all(|key| a.get(key, "") == b.get(key, ""))
}

/// The worker owns SDK discovery. A burst of keystrokes should not take a
/// process snapshot for every query when Everything isn't running.
#[derive(Default)]
pub struct Engine {
    automatic: Option<(Instant, sdk::Location)>,
}

impl Engine {
    pub fn search(&mut self, query: &str, cfg: &Config) -> SearchResult {
        match self.query(query, cfg) {
            Ok(paths) => SearchResult {
                paths,
                status: Status::Connected,
            },
            Err(status) => SearchResult {
                paths: Vec::new(),
                status,
            },
        }
    }

    fn query(&mut self, query: &str, cfg: &Config) -> Result<Vec<String>, Status> {
        let (text, limit) = request(query, cfg).ok_or(Status::Failed)?;
        let custom = cfg.get(sdk::KEY, "");
        let path = if custom.is_empty() {
            if self
                .automatic
                .as_ref()
                .is_none_or(|(when, _)| when.elapsed() >= Duration::from_secs(2))
            {
                self.automatic = Some((Instant::now(), sdk::detect()));
            }
            self.automatic
                .as_ref()
                .and_then(|(_, location)| location.path())
        } else {
            self.automatic = None;
            let dll = Path::new(custom);
            sdk::local_sdk(dll).then_some(dll)
        };
        worker::search(&text, limit, path.ok_or(Status::MissingSdk)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_preserves_everything_syntax_and_unicode() {
        let cfg = Config::from_text("[基础配置]\nev排除列表=!C:\\系统*\n返回的最多结果次数=9\n");
        assert_eq!(
            request(" folder:\"我的 资料\" ", &cfg),
            Some((r#"!C:\系统* folder:"我的 资料""#.into(), 9))
        );
    }

    #[test]
    fn invalid_queries_do_not_start_global_searches() {
        let cfg = Config::from_text("[基础配置]\n");
        assert!(request(" \t", &cfg).is_none());
        assert!(request("folder:\0data", &cfg).is_none());
        let disabled = Config::from_text("[基础配置]\n返回的最多结果次数=-1\n");
        assert!(request("log", &disabled).is_none());
    }

    #[test]
    fn invalid_custom_dll_never_falls_back_to_global_search() {
        let cfg = Config::from_text("[基础配置]\nEverything64.dll路径=plugin\\Everything64.dll\n");
        let mut engine = Engine::default();
        let result = engine.search("folder:工作", &cfg);
        assert_eq!(result.status, Status::MissingSdk);
        assert!(result.paths.is_empty());
        assert_eq!(engine.search("\t", &cfg).status, Status::Failed);
    }
}
