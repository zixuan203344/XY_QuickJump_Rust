use crate::{config::Config, target::Target, wide, CORE_CLASS};
use chrono::{Local, TimeZone, Utc};
use std::{
    fmt::Write,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::null,
    sync::LazyLock,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::HWND as ComHwnd,
    System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER},
    UI::Accessibility::*,
};
use windows_sys::Win32::{
    Foundation::{
        FILETIME, HANDLE, INVALID_HANDLE_VALUE, RPC_E_CHANGED_MODE, WAIT_ABANDONED, WAIT_OBJECT_0,
    },
    System::{
        Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED},
        Memory::{
            CreateFileMappingW, MapViewOfFile, UnmapViewOfFile, FILE_MAP_WRITE, PAGE_READWRITE,
        },
        Threading::{
            CreateMutexW, GetProcessTimes, OpenProcess, ReleaseMutex, WaitForSingleObject,
            PROCESS_QUERY_LIMITED_INFORMATION,
        },
    },
    UI::{
        Input::KeyboardAndMouse::IsWindowEnabled,
        WindowsAndMessaging::{
            FindWindowExW, GetAncestor, GetClassNameW, GetDlgCtrlID, GetWindowLongW,
            IsWindowVisible, ES_PASSWORD, ES_READONLY, GA_ROOT, GWL_STYLE,
        },
    },
};

// Never share the error string. Even a single relative component (e.g. a
// failed tree lookup) can identify a private folder. Only a reason code leaves
// the caller, including for errors supplied by third-party UIA providers.
const CAUSES: &[(&str, &str)] = &[
    (
        "无法访问目录",
        "无法访问目标目录，请检查目录是否存在、共享连接及权限",
    ),
    ("目录不存在", "目标目录不存在"),
    (
        "Java 文件名框已有内容",
        "Java 文件名框已有内容，请先清空再跳转",
    ),
    (
        "请先单击 Java",
        "请先单击 Java 选择器的空白文件名框，再跳转",
    ),
    ("无法读取 Java 文件类型", "无法确认 Java 文件类型过滤器"),
    (
        "未识别到可操作的 Java",
        "未识别到匹配的 Java Swing 文件选择器布局",
    ),
    ("无法确认 Java", "无法确认 Java 目录过滤导航"),
    (
        "Java 输入框未显示",
        "Java 输入框未显示完整的过滤标记，未提交选择",
    ),
    (
        "当前会话看不到盘符",
        "当前会话看不到目标盘符，请检查映射和运行权限",
    ),
    ("无法新建目录", "无法创建目标目录"),
    ("不是目录", "目标不是目录"),
    ("目录项不在可见区域", "Qt 目录项不可见，未提交选择"),
    ("未识别到可操作的 Qt", "Qt 文件选择器缺少可操作的导航控件"),
    (
        "无法确认对话框已切换到目录",
        "无法确认对话框已切换到目标目录",
    ),
    ("目录树中未找到", "目录树中未找到目标目录"),
    ("未找到 WPS 文件名输入框", "未找到 WPS 文件名输入框"),
    ("无法重新定位 WPS", "WPS 文件名输入框已变化，无法还原"),
    (
        "没有可导航的地址栏或目录树",
        "缺少可安全操作的地址栏或目录树，未提交选择",
    ),
    ("文件名已被修改", "文件名已被修改，未覆盖新内容"),
    ("还原", "无法还原原有输入内容"),
    ("已改变", "目标控件内容或焦点已改变"),
    ("聚焦地址栏", "未能聚焦地址栏，未提交选择"),
    ("聚焦", "无法聚焦目标控件"),
    ("焦点", "目标窗口或控件失去焦点"),
    ("激活", "无法激活目标窗口"),
    ("权限", "无法操作目标控件，请检查程序权限"),
    ("0x80070005", "拒绝访问，请检查程序权限"),
    ("0x80040201", "UIA 控件已失效"),
    ("未响应", "目标窗口或控件未响应"),
    ("超时", "等待目标控件或目录更新超时"),
    ("关闭", "目标窗口或控件已关闭"),
    ("拒绝接收按键", "目标窗口拒绝接收按键"),
    ("只能跳转", "发送窗口只能跳转到本地或网络目录"),
    ("无法确认该输入框", "不能确认输入框用途，已取消写入"),
    (
        "未找到可操作的目录树或路径输入框",
        "未找到可操作的目录树或路径输入框",
    ),
    ("未找到目标输入框", "未找到目标输入框"),
    ("只读", "目标输入框只读"),
    ("写入", "无法写入目标控件"),
    ("读取", "无法读取目标窗口或控件信息"),
    ("目录树", "无法定位或验证目录树选择"),
    ("地址栏", "地址栏不可用或无法验证导航"),
    ("文件名", "文件名输入框不可用或无法确认跳转"),
    ("路径无效", "目标路径无效"),
    ("不可用", "目标窗口或控件不可用"),
    ("不支持", "该窗口不支持所选跳转方式"),
    ("Qt", "无法识别或验证 Qt 对话框的导航控件"),
    ("UIA", "无法通过 UIA 访问目标控件"),
    ("未找到", "未找到可操作的目标控件"),
    ("", "窗口操作失败，未保留外部错误原文"),
];

fn reason(failure: Option<&str>) -> u32 {
    let Some(message) = failure else { return 0 };
    let prefix = message
        .split(['：', '“', '\r', '\n'])
        .next()
        .unwrap_or_default();
    1 + CAUSES
        .iter()
        .position(|(part, _)| prefix.contains(part))
        .unwrap() as u32
}

fn owned(raw: HANDLE) -> Option<OwnedHandle> {
    (!raw.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(raw) })
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(C)]
struct WindowKey {
    hwnd: u64,
    pid: u32,
    tid: u32,
    created: u64,
}

impl WindowKey {
    fn of(window: super::Target) -> Option<Self> {
        unsafe {
            let process = owned(OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                window.pid,
            ))?;
            let mut created = FILETIME::default();
            if GetProcessTimes(
                process.as_raw_handle(),
                &mut created,
                &mut FILETIME::default(),
                &mut FILETIME::default(),
                &mut FILETIME::default(),
            ) == 0
            {
                return None;
            }
            Some(Self {
                hwnd: window.hwnd as u64,
                pid: window.pid,
                tid: window.tid,
                created: (u64::from(created.dwHighDateTime) << 32)
                    | u64::from(created.dwLowDateTime),
            })
        }
    }
}

// Fixed-size, pointer-free, valid for every bit pattern (including a fresh,
// zero-filled mapping). Keep just the last result, not a history of windows.
#[derive(Clone, Copy)]
#[repr(C)]
struct LastJump {
    key: WindowKey,
    time: i64,
    reason: u32,
    method: [u8; 156],
}

impl LastJump {
    fn new(key: WindowKey, method: &str, failure: Option<&str>) -> Self {
        let mut entry = Self {
            key,
            time: Utc::now().timestamp(),
            reason: reason(failure),
            method: [0; 156],
        };
        // The navigator supplies only static route labels, never its input.
        if method.len() <= entry.method.len() && valid_method(method) {
            entry.method[..method.len()].copy_from_slice(method.as_bytes());
        }
        entry
    }

    fn append(&self, out: &mut String, key: WindowKey) {
        if self.key != key {
            out.push_str("实际执行方式：未执行（本次会话无匹配此窗口的最近跳转记录）\r\n");
            return;
        }
        let method = std::str::from_utf8(&self.method)
            .ok()
            .map(|s| s.trim_end_matches('\0'))
            .filter(|s| valid_method(s))
            .unwrap_or("方式未知");
        let _ = write!(out, "实际执行方式：{method}");
        if let Some(time) = Local.timestamp_opt(self.time, 0).single() {
            let _ = write!(out, "（{}）", time.format("%Y-%m-%d %H:%M:%S"));
        }
        if self.reason == 0 {
            out.push_str("\r\n跳转结果：成功\r\n");
        } else {
            let cause = CAUSES
                .get(self.reason as usize - 1)
                .map_or("原因未知", |(_, text)| *text);
            let _ = write!(out, "\r\n跳转结果：失败\r\n失败原因：{cause}\r\n");
        }
    }
}

fn valid_method(text: &str) -> bool {
    !text.is_empty() && !text.contains(['\\', '/', ':']) && !text.contains(char::is_control)
}

// The GUI and core can start in either order. Both retain a kernel handle so
// the page survives between calls, and Windows reclaims it on the last exit.
// CORE_CLASS already scopes names to the installation directory and version.
fn shared(update: Option<LastJump>) -> Option<LastJump> {
    static OBJECTS: LazyLock<Option<(OwnedHandle, OwnedHandle)>> = LazyLock::new(|| unsafe {
        let name = format!("Local\\{}.LastJump", *CORE_CLASS);
        let lock = owned(CreateMutexW(
            null(),
            0,
            wide(&format!("{name}.Lock")).as_ptr(),
        ))?;
        let page = owned(CreateFileMappingW(
            INVALID_HANDLE_VALUE,
            null(),
            PAGE_READWRITE,
            0,
            size_of::<LastJump>() as u32,
            wide(&name).as_ptr(),
        ))?;
        Some((lock, page))
    });
    let (lock, page) = OBJECTS.as_ref()?;
    unsafe {
        let lock = lock.as_raw_handle();
        let status = WaitForSingleObject(lock, 20);
        if !matches!(status, WAIT_OBJECT_0 | WAIT_ABANDONED) {
            return None;
        }
        let view = MapViewOfFile(
            page.as_raw_handle(),
            FILE_MAP_WRITE,
            0,
            0,
            size_of::<LastJump>(),
        );
        let slot = view.Value.cast::<LastJump>();
        let mut previous = None;
        if !slot.is_null() {
            if let Some(entry) = update {
                slot.write(entry);
            } else {
                // Do not interpret a torn record if the preceding writer died.
                if status == WAIT_ABANDONED {
                    slot.write_bytes(0, 1);
                }
                previous = Some(slot.read());
            }
            UnmapViewOfFile(view);
        }
        ReleaseMutex(lock);
        previous
    }
}

fn live(target: &Target) -> Option<super::Target> {
    let window = super::Target::new(target.hwnd).filter(|w| w.pid == target.pid)?;
    let mut name = [0u16; 256];
    let len = unsafe { GetClassNameW(window.hwnd, name.as_mut_ptr(), name.len() as i32) };
    (len > 0
        && target
            .class
            .encode_utf16()
            .eq(name[..len as usize].iter().copied()))
    .then_some(window)
}

pub(super) fn record(target: &Target, method: &str, failure: Option<&str>) {
    if let Some(key) = live(target).and_then(WindowKey::of) {
        shared(Some(LastJump::new(key, method, failure)));
    }
}

const MAX_NODES: usize = 120;
const MAX_DEPTH: usize = 12;
const MAX_TIME: Duration = Duration::from_secs(2);

// UIA's standard ControlType IDs form a contiguous block starting at Button.
fn kind_name(kind: UIA_CONTROLTYPE_ID) -> &'static str {
    const NAMES: &[&str] = &[
        "Button",
        "Calendar",
        "CheckBox",
        "ComboBox",
        "Edit",
        "Hyperlink",
        "Image",
        "ListItem",
        "List",
        "Menu",
        "MenuBar",
        "MenuItem",
        "ProgressBar",
        "RadioButton",
        "ScrollBar",
        "Slider",
        "Spinner",
        "StatusBar",
        "Tab",
        "TabItem",
        "Text",
        "ToolBar",
        "ToolTip",
        "Tree",
        "TreeItem",
        "Custom",
        "Group",
        "Thumb",
        "DataGrid",
        "DataItem",
        "Document",
        "SplitButton",
        "Window",
        "Pane",
        "Header",
        "HeaderItem",
        "Table",
        "TitleBar",
        "Separator",
        "SemanticZoom",
        "AppBar",
    ];
    NAMES
        .get(kind.0.wrapping_sub(UIA_ButtonControlTypeId.0) as usize)
        .copied()
        .unwrap_or("Unknown")
}

fn private_contents(kind: UIA_CONTROLTYPE_ID, class: &str) -> bool {
    [
        UIA_ListControlTypeId,
        UIA_ListItemControlTypeId,
        UIA_TreeControlTypeId,
        UIA_TreeItemControlTypeId,
        UIA_TableControlTypeId,
        UIA_DataGridControlTypeId,
        UIA_DataItemControlTypeId,
        UIA_DocumentControlTypeId,
        UIA_EditControlTypeId,
        UIA_TextControlTypeId,
    ]
    .contains(&kind)
        || matches!(
            class,
            "QListView" | "QTreeView" | "QTableView" | "SysListView32" | "SysTreeView32"
        )
}

// Providers may use a file name, label, or even the full path as an AutomationId.
// Only expose small Win32 IDs and known object names from file dialogs.
fn safe_id(id: &str) -> bool {
    (!id.is_empty() && id.len() <= 5 && id.bytes().all(|c| c.is_ascii_digit()))
        || matches!(
            id,
            "fileNameEdit"
                | "fileTypeCombo"
                | "lookInCombo"
                | "buttonBox"
                | "listView"
                | "treeView"
                | "backButton"
                | "forwardButton"
                | "toParentButton"
                | "newFolderButton"
                | "FileNameControlHost"
                | "AddressBandRoot"
                | "BreadcrumbBar"
                | "ItemsView"
        )
}

fn safe_class(class: &str) -> bool {
    !class.is_empty()
        && class.len() <= 96
        && class.split("::").all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_#-".contains(&c))
        })
}

fn property(node: &IUIAutomationElement, id: UIA_PROPERTY_ID) -> Option<bool> {
    let value = unsafe { node.GetCachedPropertyValueEx(id, true) }.ok()?;
    bool::try_from(&value).ok()
}

fn yes_no(value: Option<bool>) -> &'static str {
    match value {
        Some(true) => "是",
        Some(false) => "否",
        None => "?",
    }
}

// UIA providers sometimes flatten native edit/combo hierarchies or expose
// only the window itself. Include control IDs and nesting, never WM_GETTEXT.
fn native_controls(window: super::Target, out: &mut String) {
    use windows_sys::Win32::Foundation::HWND;
    fn children(
        window: super::Target,
        parent: HWND,
        depth: usize,
        left: &mut usize,
        out: &mut String,
    ) {
        let mut child = std::ptr::null_mut();
        while *left > 0 && window.owns(parent) {
            child = unsafe { FindWindowExW(parent, child, null(), null()) };
            if child.is_null() {
                break;
            }
            *left -= 1;
            if !window.owns(child) {
                continue;
            }
            let mut buf = [0; 128];
            let class = super::class_name(child, &mut buf);
            let id = unsafe { GetDlgCtrlID(child) };
            let known = safe_class(class)
                || matches!(
                    class,
                    "Address Band Root"
                        | "Breadcrumb Parent"
                        | "SHBrowseForFolder ShellNameSpace Control"
                );
            let _ = write!(
                out,
                "{:indent$}{}",
                "",
                if known { class } else { "?" },
                indent = depth * 2
            );
            if (1..=65535).contains(&id) {
                let _ = write!(out, " ID={id}");
            }
            if unsafe { IsWindowVisible(child) } == 0 {
                out.push_str(" 隐藏");
            }
            if unsafe { IsWindowEnabled(child) } == 0 {
                out.push_str(" 禁用");
            }
            if matches!(class, "Edit" | "TEdit" | "TMaskEdit" | "TDirectoryEdit") {
                let style = unsafe { GetWindowLongW(child, GWL_STYLE) };
                out.push_str(if style & ES_PASSWORD != 0 {
                    " 受保护"
                } else if style & ES_READONLY != 0 {
                    " 只读"
                } else {
                    " 可编辑"
                });
            }
            out.push_str("\r\n");
            if depth < MAX_DEPTH && !private_contents(UIA_CustomControlTypeId, class) {
                children(window, child, depth + 1, left, out);
            }
        }
    }
    out.push_str("\r\nWin32 子控件（层级、类名、控件 ID）\r\n");
    let mut left = MAX_NODES;
    children(window, window.hwnd, 0, &mut left, out);
    if left == MAX_NODES {
        out.push_str("未发现可读取的原生子控件。\r\n");
    } else if left == 0 {
        out.push_str("[已达到节点上限，结构已截断]\r\n");
    }
}

struct Tree<'a> {
    window: super::Target,
    walker: IUIAutomationTreeWalker,
    cache: IUIAutomationCacheRequest,
    out: &'a mut String,
    deadline: Instant,
    visited: usize,
}

impl Tree<'_> {
    fn limit(&self) -> Result<(), &'static str> {
        if self.visited >= MAX_NODES {
            Err("已达到节点上限，结构已截断")
        } else if Instant::now() >= self.deadline {
            Err("读取 UIA 超时，结构已截断")
        } else if !self.window.owns(self.window.hwnd) {
            Err("目标窗口已关闭或被替换")
        } else {
            Ok(())
        }
    }

    fn visit(&mut self, node: &IUIAutomationElement, depth: usize) -> Result<(), &'static str> {
        self.limit()?;
        self.visited += 1;
        let _ = write!(self.out, "{:indent$}", "", indent = depth * 2);
        unsafe {
            let hwnd = node
                .CachedNativeWindowHandle()
                .ok()
                .map(|h| h.0)
                .unwrap_or_default();
            if node.CachedProcessId().ok().map(|p| p as u32) != Some(self.window.pid)
                || (!hwnd.is_null()
                    && (GetAncestor(hwnd, GA_ROOT) != self.window.hwnd
                        || (depth == 0 && hwnd != self.window.hwnd)))
            {
                self.out.push_str("[无法确认属于目标窗口，已省略]\r\n");
                return Ok(());
            }
            let Ok(kind) = node.CachedControlType() else {
                self.out.push_str("[控件类型不可读取，已省略]\r\n");
                return Ok(());
            };
            let _ = write!(self.out, "{}", kind_name(kind));
            if node.CachedIsPassword().map_or(true, |v| v.as_bool()) {
                self.out.push_str(" [受保护或无法判断，已省略]\r\n");
                return Ok(());
            }
            let class = node
                .CachedClassName()
                .ok()
                .filter(|s| s.len() <= 96)
                .map(|s| s.to_string())
                .unwrap_or_default();
            let _ = write!(
                self.out,
                " Class={}",
                if safe_class(&class) { &class } else { "?" }
            );
            if let Ok(id) = node.CachedAutomationId() {
                if id.len() <= 192 {
                    let full = id.to_string();
                    let id = full.rsplit('.').next().unwrap_or_default();
                    if safe_id(id) && (id == full || !id.bytes().all(|b| b.is_ascii_digit())) {
                        let _ = write!(self.out, " AutomationId={id}");
                    }
                }
            }
            let value = match property(node, UIA_IsValuePatternAvailablePropertyId) {
                Some(true) => match property(node, UIA_ValueIsReadOnlyPropertyId) {
                    Some(true) => "只读",
                    Some(false) => "可写",
                    None => "读写未知",
                },
                Some(false) => "无",
                None => "?",
            };
            let _ = write!(
                self.out,
                " 启用={} 可见={} Value={value} Invoke={}\r\n",
                yes_no(property(node, UIA_IsEnabledPropertyId)),
                yes_no(property(node, UIA_IsOffscreenPropertyId).map(|v| !v)),
                yes_no(property(node, UIA_IsInvokePatternAvailablePropertyId))
            );
            if private_contents(kind, &class) {
                return Ok(());
            }
            if depth == MAX_DEPTH {
                let _ = write!(
                    self.out,
                    "{:indent$}[已达到深度上限]\r\n",
                    "",
                    indent = depth * 2
                );
                return Ok(());
            }
            self.limit()?;
            let mut next = self
                .walker
                .GetFirstChildElementBuildCache(node, &self.cache);
            loop {
                match next {
                    Ok(child) => {
                        self.visit(&child, depth + 1)?;
                        self.limit()?;
                        next = self
                            .walker
                            .GetNextSiblingElementBuildCache(&child, &self.cache);
                    }
                    // windows-rs represents S_OK + a null interface at the end
                    // of the sibling chain as Error::empty() (HRESULT zero).
                    Err(e) if e.code().0 == 0 => return Ok(()),
                    Err(e) => {
                        let _ = write!(
                            self.out,
                            "{:indent$}[分支不可访问：0x{:08X}]\r\n",
                            "",
                            e.code().0,
                            indent = depth * 2 + 2
                        );
                        return Ok(());
                    }
                }
            }
        }
    }
}

fn structure(window: super::Target, out: &mut String) -> windows::core::Result<()> {
    let deadline = Instant::now() + MAX_TIME;
    unsafe {
        let ui: IUIAutomation2 = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        ui.SetConnectionTimeout(300)?;
        ui.SetTransactionTimeout(300)?;
        let cache = ui.CreateCacheRequest()?;
        // Element scope only. Never cache a subtree, Name, Value.Value, text,
        // help, selection or a whole pattern (which can include user data).
        for id in [
            UIA_ProcessIdPropertyId,
            UIA_NativeWindowHandlePropertyId,
            UIA_ControlTypePropertyId,
            UIA_IsPasswordPropertyId,
            UIA_ClassNamePropertyId,
            UIA_AutomationIdPropertyId,
            UIA_IsEnabledPropertyId,
            UIA_IsOffscreenPropertyId,
            UIA_IsValuePatternAvailablePropertyId,
            UIA_ValueIsReadOnlyPropertyId,
            UIA_IsInvokePatternAvailablePropertyId,
        ] {
            cache.AddProperty(id)?;
        }
        let root = ui.ElementFromHandleBuildCache(ComHwnd(window.hwnd), &cache)?;
        let mut tree = Tree {
            window,
            walker: ui.RawViewWalker()?,
            cache,
            out,
            deadline,
            visited: 0,
        };
        if let Err(reason) = tree.visit(&root, 0) {
            let _ = write!(tree.out, "[{reason}]\r\n");
        }
    }
    Ok(())
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

/// Read-only report for the explicitly selected window. No focus changes,
/// navigation attempts, or requests for the contents of controls.
pub fn diagnose(target: &Target, cfg: &Config) -> String {
    let mut out = format!(
        "XYJump {} 窗口诊断　{}\r\n",
        env!("CARGO_PKG_VERSION"),
        Local::now().format("%Y-%m-%d %H:%M:%S")
    );
    let Some(window) = live(target) else {
        out.push_str("目标窗口已关闭、已被替换或不可访问，未执行诊断。\r\n");
        return out;
    };
    let exe = target
        .exe
        .rsplit(['\\', '/'])
        .next()
        .filter(|s| !s.is_empty() && !s.contains(char::is_control))
        .unwrap_or("不可读取");
    let class = if target.class.contains(char::is_control) || target.class.contains(['\\', '/']) {
        "不可显示"
    } else {
        &target.class
    };
    let _ = write!(
        out,
        "进程：{exe}　PID：{}　HWND：0x{:X}\r\nWin32 类：{class}\r\n",
        window.pid, window.hwnd as usize
    );
    match (WindowKey::of(window), shared(None)) {
        (Some(key), Some(last)) => last.append(&mut out, key),
        _ => out.push_str("实际执行方式：无法读取最近跳转记录\r\n"),
    }
    // S_FALSE also owns a reference; RPC_E_CHANGED_MODE borrows the caller's STA.
    let _apartment = match unsafe { CoInitializeEx(null(), COINIT_MULTITHREADED as u32) } {
        hr if hr >= 0 => Some(Apartment),
        RPC_E_CHANGED_MODE => None,
        hr => {
            let _ = write!(
                out,
                "COM 初始化失败，无法进行窗口识别和 UIA 诊断（0x{hr:08X}）\r\n"
            );
            native_controls(window, &mut out);
            return out;
        }
    };
    for line in super::describe(target, cfg).lines() {
        let _ = write!(out, "{line}\r\n");
    }
    native_controls(window, &mut out);
    out.push_str("\r\nUIA 结构（? 表示未知；省略列表、目录树和输入内容）\r\n");
    if !window.owns(window.hwnd) {
        out.push_str("目标窗口已关闭或被替换。\r\n");
    } else if let Err(e) = structure(window, &mut out) {
        let cause = match e.code().0 as u32 {
            0x80070005 => "访问被拒绝，请检查程序权限",
            UIA_E_ELEMENTNOTAVAILABLE => "目标元素不可用",
            UIA_E_TIMEOUT => "提供程序响应超时",
            _ => "提供程序不可访问或不支持所需接口",
        };
        let _ = write!(out, "无法读取 UIA：{cause}（0x{:08X}）\r\n", e.code().0);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: WindowKey = WindowKey {
        hwnd: 42,
        pid: 15,
        tid: 90,
        created: 100,
    };

    #[test]
    fn closed_target_does_not_expose_captured_window_text() {
        let target = Target {
            hwnd: std::ptr::null_mut(),
            pid: 0,
            exe: "secret.exe".into(),
            class: "secretClass".into(),
            title: "secret filename".into(),
        };
        let out = diagnose(&target, &Config::from_text(""));
        assert!(out.contains("已关闭") && !out.contains("secret"));
    }

    #[test]
    fn stale_or_other_window_never_inherits_a_result() {
        let last = LastJump::new(KEY, "Qt 地址栏", None);
        for key in [
            WindowKey { hwnd: 43, ..KEY },
            WindowKey { pid: 16, ..KEY },
            WindowKey { tid: 91, ..KEY },
            WindowKey {
                created: 101,
                ..KEY
            },
        ] {
            let mut out = String::new();
            last.append(&mut out, key);
            assert!(out.contains("未执行"));
            assert!(!out.contains("Qt 地址栏") && !out.contains("成功"));
        }
    }

    #[test]
    fn failures_explain_what_failed_without_the_directory_or_leaf() {
        for (error, cause) in [
            (r"无法确认对话框已切换到目录：C:\机密\合同", "无法确认"),
            ("目录树中未找到“机密合同”", "目录树中未找到"),
            (r"\\nas\机密\合同 (0x80070005)", "拒绝访问"),
        ] {
            let last = LastJump::new(KEY, "目录树", Some(error));
            let mut out = String::new();
            last.append(&mut out, KEY);
            assert!(out.contains("失败原因") && out.contains(cause));
            assert!(!out.contains("机密") && !out.contains("合同"));
        }
    }

    #[test]
    fn suppress_provider_data_and_prune_file_collections() {
        for id in [
            "private.pdf",
            "secret",
            "123456",
            r"C:\项目",
            "fileNameEdit\r\nsecret",
        ] {
            assert!(!safe_id(id));
        }
        assert!(safe_id("fileNameEdit") && safe_id("1148"));
        assert!(!safe_class(r"C:\Folder") && safe_class("kd::KDTextField"));
        assert!(private_contents(UIA_CustomControlTypeId, "QTreeView"));
        assert!(private_contents(UIA_ListControlTypeId, ""));
        assert!(private_contents(UIA_EditControlTypeId, "QLineEdit"));
        assert!(!private_contents(
            UIA_GroupControlTypeId,
            "KcfdFilterWidget"
        ));
    }
}
