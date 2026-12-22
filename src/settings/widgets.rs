use super::*;
use std::{cell::OnceCell, collections::BTreeSet};
use windows_sys::Win32::{
    Foundation::{FreeLibrary, HMODULE},
    System::LibraryLoader::{LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
    UI::Controls::{
        Dialogs::{ChooseColorW, CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW},
        InitCommonControlsEx, ICC_LINK_CLASS, ICC_LISTVIEW_CLASSES, ICC_UPDOWN_CLASS,
        INITCOMMONCONTROLSEX, UDM_GETBUDDY, UDM_SETBUDDY, UDM_SETPOS32, UDM_SETRANGE32,
        UDS_ALIGNRIGHT, UDS_ARROWKEYS, UDS_NOTHOUSANDS, UDS_SETBUDDYINT,
    },
};

pub(super) const COLOR: i32 = 70;
pub(super) const PICK: i32 = 74;
pub(super) const FONT: i32 = 78;
pub(super) const SPIN: i32 = 79;

// RICHEDIT50W hides unused scrollbars by default. The class must stay loaded
// until all the child controls in this settings window have been destroyed.
pub(super) struct Controls(HMODULE);
impl Controls {
    pub unsafe fn load() -> Result<Self> {
        ensure!(
            InitCommonControlsEx(&INITCOMMONCONTROLSEX {
                dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
                dwICC: ICC_UPDOWN_CLASS | ICC_LISTVIEW_CLASSES | ICC_LINK_CLASS,
            }) != 0,
            "无法初始化微调、列表和链接控件"
        );
        let lib = LoadLibraryExW(w!("Msftedit.dll"), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        ensure!(
            !lib.is_null(),
            "无法加载 Windows 富文本控件：{}",
            io::Error::last_os_error()
        );
        Ok(Self(lib))
    }
}
impl Drop for Controls {
    fn drop(&mut self) {
        unsafe {
            FreeLibrary(self.0);
        }
    }
}

#[derive(Default)]
pub(super) struct Widgets {
    pub(super) scope: palette::Scope,
    pub(super) look: appearance::Controls,
    custom: [u32; 16],
    fonts: OnceCell<Vec<String>>,
    opacity: [std::ops::Range<usize>; palette::STYLES.len()],
    marquee: std::ops::Range<usize>,
    positions: [std::ops::Range<usize>; 2],
    preset: [String; 6],
    wheel_target: HWND,
    remainder: i32,
}

impl Widgets {
    pub(super) fn inherited(&self, key: &str, value: &str) -> bool {
        self.scope
            .fields()
            .values
            .iter()
            .position(|k| *k == key)
            .is_some_and(|i| self.preset[i] == value)
    }
}

impl Form {
    // A deliberate palette selection replaces overrides. On a brightness or
    // style change only update fields that still follow the previous preset.
    pub(super) unsafe fn fill_palette(&mut self, change: Option<&str>) {
        let fields = self.widgets.scope.fields();
        let menu = self.widgets.scope == palette::Scope::Menu;
        let name = window_text(self.input(fields.theme));
        let theme = &PALETTES[palette::index(&name)];
        let dark = palette::dark(&window_text(self.input(fields.mode)));
        let style = palette::Interface::from_name(&window_text(self.input(fields.style)));
        let colors = if menu {
            palette::menu_preset(theme, dark, style)
        } else {
            theme.colors(dark, style)
        };
        let extra = if menu {
            palette::menu_inks(colors.background, colors.text, colors.accent, None).muted
        } else if style == palette::Interface::Classic {
            colors.background
        } else {
            colors.surface
        };
        theme::swatches(self.hwnd, dark, style);
        let hex = |c: u32| format!("{:06X}", c.swap_bytes() >> 8);
        let values = [
            hex(extra),
            hex(colors.accent),
            hex(colors.background),
            hex(colors.text),
            theme.font.to_owned(),
            theme.points.to_string(),
        ];
        // record_field collects all derived values in a single undo step.
        // Do not enqueue another preview rebuild for each programmatic edit.
        SetPropW(self.hwnd, appearance::FILLING, self.hwnd);
        for (i, key) in fields.values.iter().enumerate() {
            let edit = self.input(key);
            let old = window_text(edit);
            if old != values[i]
                && (old.is_empty()
                    || change == Some(fields.theme)
                    || (change.is_some() && old == self.widgets.preset[i]))
            {
                SetWindowTextW(edit, wide(&values[i]).as_ptr());
            }
        }
        RemovePropW(self.hwnd, appearance::FILLING);
        self.widgets.preset = values;
    }

    unsafe fn tooltips(&self, tools: impl IntoIterator<Item = (HWND, *const u16)>) -> Result<HWND> {
        use windows_sys::Win32::UI::Controls::{
            TOOLTIPS_CLASSW, TTF_IDISHWND, TTF_SUBCLASS, TTM_ADDTOOLW, TTM_SETMAXTIPWIDTH,
            TTS_ALWAYSTIP, TTS_NOPREFIX, TTTOOLINFOW,
        };
        let tips = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            TOOLTIPS_CLASSW,
            null(),
            WS_POPUP | TTS_ALWAYSTIP | TTS_NOPREFIX,
            0,
            0,
            0,
            0,
            self.hwnd,
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        ensure!(!tips.is_null(), "创建设置提示失败");
        SendMessageW(tips, TTM_SETMAXTIPWIDTH, 0, self.px(350) as isize);
        for (hwnd, text) in tools {
            let info = TTTOOLINFOW {
                cbSize: size_of::<TTTOOLINFOW>() as u32,
                hwnd: self.hwnd,
                uFlags: TTF_IDISHWND | TTF_SUBCLASS,
                uId: hwnd as usize,
                lpszText: text as *mut u16,
                ..Default::default()
            };
            ensure!(
                SendMessageW(tips, TTM_ADDTOOLW, 0, &info as *const _ as isize) != 0,
                "设置悬停提示注册失败"
            );
        }
        Ok(tips)
    }

    pub(super) unsafe fn page_tips(
        &mut self,
        tools: impl IntoIterator<Item = (HWND, *const u16)>,
    ) -> Result<()> {
        // Page controls are destroyed on tab changes, search and undo.
        let tips = self.tooltips(tools)?;
        self.children.push(tips);
        Ok(())
    }

    pub(super) unsafe fn footer_tips(&self) -> Result<()> {
        let tools = [
            (
                RESET,
                w!("恢复本页或当前分组的默认值。高级配置页对应整份 INI。"),
            ),
            (
                RESET_ALL,
                w!("先备份个人配置.ini，再恢复所有页面的默认设置，包括常用路径和窗口规则。保留历史和使用统计。"),
            ),
            (APPLY, w!("只保存当前页或当前分组，设置窗口保持打开。高级配置页会写入整份 INI。")),
            (UNDO, w!("撤销上一步修改并回到对应页面（Ctrl+Z）。撤销已应用的修改后，需再次应用或保存。")),
            (IDOK, w!("切换页面保留草稿，保存所有页面并关闭设置（Ctrl+S）。")),
            (IDCANCEL, w!("放弃未保存的修改并关闭设置。已应用的内容保留。")),
        ];
        self.tooltips(tools.map(|(id, text)| (GetDlgItem(self.hwnd, id), text)))?;
        Ok(())
    }

    pub(super) unsafe fn marquee_fields(&mut self, cfg: &Config) -> Result<()> {
        self.check(cfg, "彩虹外框", "彩虹外框", false, [176, 371, 112])?;
        let first = self.children.len();
        for (key, label, default, max, x, width) in [
            ("彩虹外框速度", "速度", "5", 20, 288, 204),
            ("彩虹外框粗细", "粗细", "2", 5, 512, 215),
        ] {
            self.caption(label, x, 371, 72)?;
            self.edit(
                key,
                cfg.get(key, default),
                Kind::Value(default, Rule::Number(1, max)),
                [x + 72, 371, width - 72, 26],
            )?;
        }
        self.widgets.marquee = first..self.children.len();
        self.sync_marquee();
        self.page_tips([
            (
                self.input("彩虹外框"),
                w!("让彩虹沿窗口外框流动，颜色随主题和背景明暗调整。"),
            ),
            (
                self.input("彩虹外框速度"),
                w!("1–20 档，数值越大流动越快。默认 5 档，8 秒一圈。"),
            ),
            (
                self.input("彩虹外框粗细"),
                w!("1–5 像素，默认 2 像素。随显示器缩放比例调整。"),
            ),
        ])
    }

    pub(super) unsafe fn sync_marquee(&self) {
        let enabled = SendMessageW(self.input("彩虹外框"), BM_GETCHECK, 0, 0) != 0;
        for &hwnd in &self.children[self.widgets.marquee.clone()] {
            EnableWindow(hwnd, enabled as i32);
        }
    }

    pub(super) unsafe fn sdk_field(&mut self, cfg: &Config) -> Result<()> {
        let current = cfg.get(sdk::KEY, "");
        self.caption("Everything64.dll 路径", 176, 108, 300)?;
        self.button("自动识别", SDK_AUTO, [523, 108, 102, 26])?;
        self.button("浏览…", SDK_BROWSE, [635, 108, 92, 26])?;
        self.edit(
            sdk::KEY,
            current,
            Kind::Value("", Rule::Sdk),
            [176, 141, 551, 26],
        )?;
        let edit = self.input(sdk::KEY);
        SetWindowLongPtrW(edit, GWLP_ID, SDK_EDIT as isize);
        let info = if current.is_empty() {
            ""
        } else if sdk::local_sdk(std::path::Path::new(current)) {
            "自定义路径 · 优先使用指定文件。"
        } else {
            "指定文件不可用，请重新浏览或点击「自动识别」。"
        };
        self.control(w!("STATIC"), info, 0, SDK_INFO, [176, 175, 551, 22])?;
        if current.is_empty() {
            self.detect_sdk();
        }
        Ok(())
    }

    pub(super) unsafe fn detect_sdk(&self) {
        let sdk = sdk::detect();
        let edit = self.input(sdk::KEY);
        let status = match &sdk {
            sdk::Location::Installed(_) => w!("自动识别 · 来自正在运行的 Everything。"),
            sdk::Location::Bundled(_) => {
                w!("自动识别 · 未找到运行实例的 SDK，使用随附的 plugin 版本。")
            }
            sdk::Location::Missing => {
                w!("未找到 Everything64.dll，请启动 Everything 后重新识别或手动浏览。")
            }
        };
        if let Some(path) = sdk.path() {
            SetWindowTextW(edit, wide(&path.to_string_lossy()).as_ptr());
        } else {
            SetWindowTextW(edit, w!(""));
        }
        SetWindowLongPtrW(edit, GWLP_USERDATA, 1);
        SetWindowTextW(GetDlgItem(self.hwnd, SDK_INFO), status);
    }

    pub(super) unsafe fn sync_path_labels(&self) {
        let only = SendMessageW(self.input("只显示文件夹名"), BM_GETCHECK, 0, 0) != 0;
        EnableWindow(self.input("文件夹名显示在前"), (!only) as i32);
    }

    pub(super) unsafe fn position_fields(&mut self, cfg: &Config) -> Result<()> {
        let first = self.children.len();
        self.label(
            "默认贴在选择器右侧，空间不足时改到左侧。列表宽高决定面板的初始大小。",
            [176, 74, 551, 24],
        )?;
        self.field(
            cfg,
            "窗口初始坐标x",
            "初始坐标 X",
            "父窗口X + 父窗口W",
            Rule::Text,
            [176, 99, 551],
        )?;
        self.field(
            cfg,
            "窗口初始坐标y",
            "初始坐标 Y",
            "父窗口Y + 20",
            Rule::Text,
            [176, 132, 551],
        )?;
        self.label(
            "坐标变量：父窗口X、父窗口Y、父窗口W、父窗口H、鼠标位置X、鼠标位置Y",
            [176, 198, 551, 24],
        )?;
        let middle = self.children.len();
        self.label(
            "工具栏与选择器等宽，优先停靠下方。列表宽度与最高高度沿用两侧设置。",
            [176, 74, 551, 24],
        )?;
        self.field(
            cfg,
            "工具栏水平偏移",
            "工具栏偏移 X",
            "0",
            Rule::Number(-16384, 16384),
            [176, 99, 551],
        )?;
        self.field(
            cfg,
            "工具栏垂直偏移",
            "工具栏间距 Y",
            "0",
            Rule::Number(-16384, 16384),
            [176, 132, 551],
        )?;
        self.label(
            "X 正值向右，负值向左。Y 为 0 时紧贴窗口，正值留空，负值重叠，上下停靠均适用。",
            [176, 198, 551, 24],
        )?;
        self.widgets.positions = [first..middle, middle..self.children.len()];
        Ok(())
    }

    pub(super) unsafe fn sync_panel_fields(&self) {
        let toolbar = window_text(self.input("窗口位置")) == "上下";
        for (i, range) in self.widgets.positions.iter().enumerate() {
            let active = i == usize::from(toolbar);
            for &hwnd in &self.children[range.clone()] {
                EnableWindow(hwnd, active as i32);
                ShowWindow(hwnd, if active { SW_SHOWNA } else { SW_HIDE });
            }
        }
        for key in ["隐藏标题栏", "单击运行跳转"] {
            EnableWindow(self.input(key), (!toolbar) as i32);
        }
    }

    pub(super) unsafe fn opacity_fields(&mut self, cfg: &Config) -> Result<()> {
        self.caption("窗口透明度", 176, 307, 112)?;
        for style in palette::Interface::ALL {
            let (key, alpha, min) = style.opacity();
            let default = if alpha == 245 { "245" } else { "255" };
            let first = self.children.len();
            self.edit(
                key,
                cfg.get(key, default),
                Kind::Value(default, Rule::Number(min, 255)),
                [288, 307, 154, 26],
            )?;
            let hint = if min == 0 {
                "范围 0–255，数值越大越不透明。"
            } else {
                "范围 200–255，数值越大越不透明。"
            };
            self.label(hint, [460, 311, 267, 22])?;
            self.widgets.opacity[style as usize] = first..self.children.len();
        }
        self.sync_opacity();
        Ok(())
    }

    pub(super) unsafe fn sync_opacity(&self) {
        let style = palette::Interface::from_name(&window_text(self.input("界面风格")));
        for (i, range) in self.widgets.opacity.iter().enumerate() {
            let enabled = i == style as usize;
            for &hwnd in &self.children[range.clone()] {
                EnableWindow(hwnd, enabled as i32);
                ShowWindow(hwnd, if enabled { SW_SHOWNA } else { SW_HIDE });
            }
        }
    }

    pub(super) unsafe fn color_field(
        &mut self,
        cfg: &Config,
        key: &'static str,
        label: &str,
        index: i32,
        [x, y, width]: [i32; 3],
    ) -> Result<HWND> {
        let caption = self.control(w!("STATIC"), label, 0, 0, [x, y + 4, 112, 22])?;
        self.edit(
            key,
            cfg.get(key, ""),
            Kind::Value("", Rule::Color),
            [x + 112, y, width - 174, 26],
        )?;
        let edit = self.input(key);
        SetWindowLongPtrW(edit, GWLP_ID, (COLOR + index) as isize);
        self.button("选色", PICK + index, [x + width - 56, y, 56, 26])?;
        Ok(caption)
    }

    pub(super) unsafe fn pick_color(&mut self, id: i32) {
        let edit = GetDlgItem(self.hwnd, COLOR + id - PICK);
        let mut picker = CHOOSECOLORW {
            lStructSize: size_of::<CHOOSECOLORW>() as u32,
            hwndOwner: self.hwnd,
            rgbResult: crate::colorref(&window_text(edit)).unwrap_or(0xffffff),
            lpCustColors: self.widgets.custom.as_mut_ptr(),
            Flags: CC_RGBINIT | CC_FULLOPEN,
            ..Default::default()
        };
        if ChooseColorW(&mut picker) != 0 {
            let rgb = picker.rgbResult.swap_bytes() >> 8;
            SetWindowTextW(edit, wide(&format!("{rgb:06X}")).as_ptr());
        }
    }

    pub(super) unsafe fn font_field(
        &mut self,
        cfg: &Config,
        key: &'static str,
        [x, y, width]: [i32; 3],
    ) -> Result<()> {
        self.caption("字体名称", x, y, 112)?;
        let hwnd = self.control(
            w!("COMBOBOX"),
            "",
            WS_TABSTOP | WS_VSCROLL | (CBS_DROPDOWN | CBS_AUTOHSCROLL) as u32,
            FONT,
            [x + 112, y, width - 112, 246],
        )?;
        let names = self.widgets.fonts.get_or_init(|| font_names(self.hwnd));
        SendMessageW(hwnd, WM_SETREDRAW, 0, 0);
        for name in names {
            SendMessageW(hwnd, CB_ADDSTRING, 0, wide(name).as_ptr() as isize);
        }
        SendMessageW(hwnd, CB_SETDROPPEDWIDTH, self.px(285) as usize, 0);
        SendMessageW(hwnd, CB_LIMITTEXT, 31, 0);
        SetWindowTextW(hwnd, wide(cfg.get(key, "")).as_ptr());
        SendMessageW(hwnd, WM_SETREDRAW, 1, 0);
        self.fields.push(Field {
            hwnd,
            key,
            kind: Kind::Value("", Rule::Text),
        });
        Ok(())
    }

    pub(super) unsafe fn spin(
        &mut self,
        edit: HWND,
        low: i32,
        high: i32,
        value: &str,
    ) -> Result<()> {
        let spinner = self.control(
            w!("msctls_updown32"),
            "",
            (UDS_ALIGNRIGHT | UDS_ARROWKEYS | UDS_NOTHOUSANDS | UDS_SETBUDDYINT) as u32,
            SPIN,
            [0, 0, 18, 26],
        )?;
        SendMessageW(spinner, UDM_SETRANGE32, low as usize, high as isize);
        SendMessageW(spinner, UDM_SETBUDDY, edit as usize, 0);
        // Preserve hand-written expressions and legacy settings until edited.
        if let Ok(n) = value.parse::<i32>() {
            if (low..=high).contains(&n) {
                SendMessageW(spinner, UDM_SETPOS32, 0, n as isize);
            }
        }
        SetWindowTextW(edit, wide(value).as_ptr());
        Ok(())
    }

    pub(super) unsafe fn spin_wheel(&mut self, msg: &MSG) -> bool {
        let p = POINT {
            x: msg.lParam as i16 as i32,
            y: (msg.lParam >> 16) as i16 as i32,
        };
        let hovered = WindowFromPoint(p);
        if GetParent(hovered) != self.hwnd {
            return false;
        }
        let edit = if GetDlgCtrlID(hovered) == SPIN {
            SendMessageW(hovered, UDM_GETBUDDY, 0, 0) as HWND
        } else {
            hovered
        };
        let Some(Field {
            kind: Kind::Value(default, Rule::Number(low, high)),
            ..
        }) = self.fields.iter().find(|f| f.hwnd == edit)
        else {
            return false;
        };
        if IsWindowEnabled(edit) == 0 {
            return true;
        }
        if self.widgets.wheel_target != edit {
            self.widgets.wheel_target = edit;
            self.widgets.remainder = 0;
        }
        self.widgets.remainder += (msg.wParam >> 16) as i16 as i32;
        let steps = self.widgets.remainder / WHEEL_DELTA as i32;
        self.widgets.remainder %= WHEEL_DELTA as i32;
        if steps != 0 {
            let old = window_text(edit);
            let n = old
                .trim()
                .parse()
                .or_else(|_| default.parse())
                .unwrap_or(*low);
            let next = adjust(n, *low, *high, steps, msg.wParam & 8 != 0);
            if n != next || old.is_empty() {
                SetWindowTextW(edit, wide(&next.to_string()).as_ptr());
                SendMessageW(edit, EM_SETSEL, 0, -1);
            }
        }
        true
    }
}

// A valid change still belongs to the draft after switching styles. Only an
// incomplete or out-of-range edit in a disabled field is discarded.
pub(super) fn accept_number(
    key: &str,
    value: &str,
    min: i32,
    max: i32,
    enabled: bool,
) -> Result<bool> {
    let opacity = palette::Interface::ALL
        .iter()
        .any(|style| style.opacity().0 == key);
    if (value.is_empty() && !opacity)
        || value.parse::<i32>().is_ok_and(|n| (min..=max).contains(&n))
    {
        return Ok(true);
    }
    ensure!(
        !enabled
            && (opacity
                || matches!(
                    key,
                    "彩虹外框速度" | "彩虹外框粗细" | "工具栏水平偏移" | "工具栏垂直偏移"
                )),
        "「{key}」应为 {min} 到 {max} 之间的整数。"
    );
    Ok(false)
}

fn adjust(n: i32, min: i32, max: i32, steps: i32, ctrl: bool) -> i32 {
    n.saturating_add(steps * if ctrl { 5 } else { 1 })
        .clamp(min, max)
}

unsafe fn font_names(hwnd: HWND) -> Vec<String> {
    unsafe extern "system" fn family(
        font: *const LOGFONTW,
        _: *const TEXTMETRICW,
        _: u32,
        data: LPARAM,
    ) -> i32 {
        let face = &(*font).lfFaceName;
        let len = face.iter().position(|n| *n == 0).unwrap_or(face.len());
        if len > 0 && face[0] != b'@' as u16 {
            let names = &mut *(data as *mut BTreeSet<String>);
            names.insert(String::from_utf16_lossy(&face[..len]));
        }
        1
    }
    let dc = GetDC(hwnd);
    let desc = LOGFONTW {
        lfCharSet: DEFAULT_CHARSET,
        ..Default::default()
    };
    let mut names = BTreeSet::<String>::new();
    EnumFontFamiliesExW(dc, &desc, Some(family), &mut names as *mut _ as isize, 0);
    ReleaseDC(hwnd, dc);
    names.into_iter().collect()
}

pub(super) unsafe fn complete_font(combo: HWND) {
    if GetKeyState(VK_BACK as i32) < 0 || GetKeyState(VK_DELETE as i32) < 0 {
        return;
    }
    let prefix = window_text(combo);
    let len = prefix.encode_utf16().count() as isize;
    if len == 0 || SendMessageW(combo, CB_GETEDITSEL, 0, 0) != len | (len << 16) {
        return;
    }
    let i = SendMessageW(
        combo,
        CB_FINDSTRING,
        usize::MAX,
        wide(&prefix).as_ptr() as isize,
    );
    if i < 0 {
        return;
    }
    let mut name = [0u16; 32]; // EnumFontFamiliesExW yields at most LF_FACESIZE units.
    let end = SendMessageW(combo, CB_GETLBTEXT, i as usize, name.as_mut_ptr() as isize);
    if end > len {
        SetWindowTextW(combo, name.as_ptr());
        SendMessageW(combo, CB_SETEDITSEL, 0, len | (end << 16));
    }
}

#[cfg(test)]
mod tests {
    use super::{accept_number, adjust};

    #[test]
    fn switching_styles_keeps_valid_opacity_and_only_skips_invalid_inactive_edits() {
        for style in super::palette::Interface::ALL {
            let (key, _, min) = style.opacity();
            let invalid = if min == 0 { "256" } else { "199" };
            for value in [invalid, "", "x"] {
                assert!(!accept_number(key, value, min, 255, false).unwrap());
                assert!(accept_number(key, value, min, 255, true).is_err());
            }
            for value in [min.to_string(), "255".to_owned()] {
                assert!(accept_number(key, &value, min, 255, false).unwrap());
            }
        }
        assert!(accept_number("窗口字体大小", "", 6, 36, true).unwrap());
    }
    #[test]
    fn wheel_steps_respect_bounds() {
        assert_eq!(adjust(20, 6, 36, 1, false), 21);
        assert_eq!(adjust(20, 6, 36, -1, true), 15);
        assert_eq!(adjust(254, 200, 255, 1, true), 255);
        assert_eq!(adjust(202, 200, 255, -1, true), 200);
        assert_eq!(adjust(i32::MAX - 1, 0, i32::MAX, 2, true), i32::MAX);
    }
}
