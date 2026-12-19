use crate::{config::Config, home};
use std::{os::windows::ffi::OsStrExt, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{FreeLibrary, HMODULE},
    System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
};

const EXCLUSIONS: &str = r"!C:\Windows* !?:\$RECYCLE.BIN* !?:\Users\*\AppData\Local\Temp\* !?:\Users\*\AppData\Roaming\*";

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

fn request(query: &str, cfg: &Config) -> Option<(Vec<u16>, u32)> {
    let query = query.trim();
    let max = cfg.num("返回的最多结果次数", 150);
    if max <= 0 || query.is_empty() || query.contains('\0') {
        return None;
    }
    let exclude = cfg.get("ev排除列表", EXCLUSIONS);
    if exclude.contains('\0') {
        return None;
    }
    let text = exclude
        .encode_utf16()
        .chain([b' ' as u16])
        .chain(query.encode_utf16())
        .chain([0])
        .collect();
    Some((text, max as u32))
}

fn run(query: &[u16], limit: u32) -> Option<Vec<String>> {
    let dll = home().join(r"辅助\Everything64.dll");
    let path: Vec<u16> = dll.as_os_str().encode_wide().chain([0]).collect();
    unsafe {
        let module = LoadLibraryExW(path.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if module.is_null() {
            return None;
        }
        let _library = Library(module);
        // 每个函数均在使用前校验导出名；仅在持有模块句柄期间调用 SDK。
        macro_rules! proc {
            ($name:literal, $sig:ty) => {
                std::mem::transmute::<unsafe extern "system" fn() -> isize, $sig>(GetProcAddress(
                    module,
                    concat!("Everything_", $name, "\0").as_ptr(),
                )?)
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
            return None;
        }
        let n = count().min(limit);
        if n == 0 {
            return None;
        }
        let mut buffer = vec![0u16; 32768];
        let mut results = Vec::new();
        for index in 0..n {
            let len = full_path(index, buffer.as_mut_ptr(), buffer.len() as u32) as usize;
            if len != 0 && len < buffer.len() {
                results.push(String::from_utf16_lossy(&buffer[..len]));
            }
        }
        Some(results)
    }
}

/// Everything SDK 使用全局查询状态；由独立的搜索线程串行调用。
pub fn search(query: &str, cfg: &Config) -> Vec<String> {
    request(query, cfg)
        .and_then(|(text, limit)| run(&text, limit))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wide;

    #[test]
    fn query_preserves_everything_syntax_and_unicode() {
        let cfg = Config::from_text("[基础配置]\nev排除列表=!C:\\系统*\n返回的最多结果次数=9\n");
        assert_eq!(
            request(" folder:\"我的 资料\" ", &cfg),
            Some((wide(r#"!C:\系统* folder:"我的 资料""#), 9))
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
}
