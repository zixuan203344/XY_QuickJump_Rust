use super::{path_line, shell_windows, wait_for_export, Export, Window};
use crate::config::Config;
use quick_xml::{escape::unescape, events::Event, Reader};
use std::{
    env, fs,
    os::windows::process::CommandExt,
    path::Path,
    process::Command,
    ptr::null_mut,
    time::{Duration, Instant},
};
use windows::{
    core::{Interface, BSTR},
    Win32::{
        System::{
            Com::{CoCreateGuid, IServiceProvider},
            Variant::VARIANT,
        },
        UI::Shell::{
            IShellBrowser, IShellDispatch2, IShellFolderViewDual, IsUserAnAdmin,
            SID_STopLevelBrowser, SVGIO_BACKGROUND, SWC_DESKTOP, SWFO_NEEDDISPATCH,
        },
    },
};
use windows_sys::Win32::{
    Foundation::CloseHandle,
    Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY},
    System::Threading::{
        OpenProcess, OpenProcessToken, CREATE_NO_WINDOW, PROCESS_QUERY_LIMITED_INFORMATION,
    },
};

pub fn favorites(cfg: &Config) -> Vec<String> {
    if !cfg.on("DO的收藏夹", true) {
        return Vec::new();
    }
    let Some(app_data) = env::var_os("APPDATA") else {
        return Vec::new();
    };
    let file = Path::new(&app_data).join(r"GPSoftware\Directory Opus\ConfigFiles\favorites.ofv");
    fs::read_to_string(file)
        .map(|xml| parse(&xml, "pathstring", true))
        .unwrap_or_default()
}

fn parse(xml: &str, element: &str, all_tabs: bool) -> Vec<String> {
    let mut reader = Reader::from_str(xml);
    let mut primary = Vec::new();
    let mut secondary = Vec::new();
    let mut others = Vec::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(tag)) if tag.name().0 == element => {
                let Ok(content) = reader.read_text(tag.name()) else {
                    break;
                };
                let text = content.into_inner();
                let Ok(value) = unescape(&text) else { continue };
                let Some(path) = path_line(&value) else {
                    continue;
                };
                let state = tag.try_get_attribute("tab_state").ok().flatten();
                let group = match state.as_ref().map(|attr| attr.value.as_ref()) {
                    Some("1") => &mut primary,
                    Some("2") => &mut secondary,
                    _ => &mut others,
                };
                group.push(path.to_owned());
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => (),
        }
    }
    if primary.is_empty() && secondary.is_empty() {
        return others;
    }
    primary.append(&mut secondary);
    if all_tabs {
        primary.append(&mut others);
    }
    primary
}

fn elevated(pid: u32) -> bool {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return false;
        }
        let mut token = null_mut();
        let opened = OpenProcessToken(process, TOKEN_QUERY, &mut token);
        CloseHandle(process);
        if opened == 0 {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut size = 0;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        );
        CloseHandle(token);
        ok != 0 && elevation.TokenIsElevated != 0
    }
}

// 主程序提权而 Opus 未提权时让桌面 Shell 代启动，避免创建不同权限的实例。
fn launch_from_desktop(exe: &str, args: &str) -> windows::core::Result<()> {
    unsafe {
        let empty = VARIANT::default();
        let mut hwnd = 0;
        let location = VARIANT::from(0i32); // CSIDL_DESKTOP
        let desktop = shell_windows()?.FindWindowSW(
            &location,
            &empty,
            SWC_DESKTOP,
            &mut hwnd,
            SWFO_NEEDDISPATCH,
        )?;
        let provider: IServiceProvider = desktop.cast()?;
        let browser: IShellBrowser = provider.QueryService(&SID_STopLevelBrowser)?;
        let background: IShellFolderViewDual = browser
            .QueryActiveShellView()?
            .GetItemObject(SVGIO_BACKGROUND)?;
        let shell: IShellDispatch2 = background.Application()?.cast()?;
        shell.ShellExecute(&BSTR::from(exe), &args.into(), &empty, &empty, &0i32.into())
    }
}

fn export(win: &Window) -> Option<String> {
    let rt = win.exe.with_file_name("dopusrt.exe");
    if !rt.is_file() {
        return None;
    }
    let id = unsafe { CoCreateGuid().ok()? };
    let output = Export(env::temp_dir().join(format!("xyquickjump-{id:?}.xml")));
    let args = format!("/info \"{}\",paths", output.0.to_str()?);
    if unsafe { IsUserAnAdmin().as_bool() } && !elevated(win.pid) {
        launch_from_desktop(rt.to_str()?, &args).ok()?;
        return wait_for_export(&output.0, Duration::from_millis(600));
    }
    let mut child = Command::new(&rt)
        .raw_arg(args)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .ok()?;
    let start = Instant::now();
    while child.try_wait().ok()?.is_none() {
        if start.elapsed() >= Duration::from_millis(300) {
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    fs::read_to_string(&output.0).ok()
}

pub(super) fn tabs(win: &Window, all_tabs: bool) -> Vec<String> {
    export(win)
        .map(|xml| parse(&xml, "path", all_tabs))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dual_panes_are_first_without_losing_other_tabs() {
        let xml = r#"<paths><path>D:\old</path><path tab_state="2">C:\</path>
        <path tab_state="1">D:\A &amp; B&apos;s</path><path>D:\other</path></paths>"#;
        assert_eq!(
            parse(xml, "path", true),
            [r"D:\A & B's", r"C:\", r"D:\old", r"D:\other"]
        );
        assert_eq!(parse(xml, "path", false), [r"D:\A & B's", r"C:\"]);
    }

    #[test]
    fn favorites_skip_virtual_entries_and_decode_once() {
        let xml = r#"<favorites><pathstring>lib://库</pathstring><group>
        <pathstring>/downloads</pathstring><pathstring>\\server\中文&#32;&amp;amp;</pathstring>
        <path>F:\not-a-favorite</path></group></favorites>"#;
        assert_eq!(parse(xml, "pathstring", true), [r"\\server\中文 &amp;"]);
    }
}
