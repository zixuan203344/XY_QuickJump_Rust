//! Matching light and dark colors for the jump panel and the settings accents.

use crate::config::Config;

pub fn colorref(text: &str) -> Option<u32> {
    let text = text.trim();
    let digits = text
        .strip_prefix('#')
        .or_else(|| text.strip_prefix("0x"))
        .or_else(|| text.strip_prefix("0X"))
        .unwrap_or(text);
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(digits, 16)
        .ok()
        .map(|rgb| rgb.swap_bytes() >> 8)
}
use windows_sys::{
    core::w,
    Win32::{
        Graphics::Gdi::{GetSysColor, COLOR_WINDOW},
        System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD},
    },
};

pub const KEY: &str = "配色主题";
pub const DEFAULT: &str = "默认";

pub const STYLES: [&str; 7] = [
    "现代",
    "经典",
    "WPF UI",
    "WinUI 3",
    "MahApps.Metro",
    "WPFDevelopers",
    "Rubyer WPF",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interface {
    Modern,
    Classic,
    Fluent,
    WinUI,
    Metro,
    Developers,
    Rubyer,
}

impl Interface {
    pub const ALL: [Self; STYLES.len()] = [
        Self::Modern,
        Self::Classic,
        Self::Fluent,
        Self::WinUI,
        Self::Metro,
        Self::Developers,
        Self::Rubyer,
    ];

    pub fn from_name(name: &str) -> Self {
        Self::ALL[STYLES.iter().position(|s| *s == name).unwrap_or(0)]
    }

    /// INI key, default alpha and minimum accepted by both the editor and panel.
    pub const fn opacity(self) -> (&'static str, i32, i32) {
        match self {
            Self::Classic => ("窗口透明度", 245, 0),
            Self::Modern => ("现代UI透明度", 255, 200),
            Self::Fluent => ("WPF UI透明度", 255, 200),
            Self::WinUI => ("WinUI 3透明度", 255, 200),
            Self::Metro => ("MahApps.Metro透明度", 255, 200),
            Self::Developers => ("WPFDevelopers透明度", 255, 200),
            Self::Rubyer => ("Rubyer WPF透明度", 255, 200),
        }
    }

    pub fn next(self) -> &'static str {
        STYLES[(self as usize + 1) % STYLES.len()]
    }
}

#[derive(Clone, Copy)]
pub struct Colors {
    pub background: u32,
    pub surface: u32,
    pub text: u32,
    pub accent: u32,
}

const fn bgr(rgb: u32) -> u32 {
    rgb.swap_bytes() >> 8
}

// Author the table in RRGGBB. All consumers use Win32 COLORREF byte order.
const fn colors(background: u32, surface: u32, text: u32, accent: u32) -> Colors {
    Colors {
        background: bgr(background),
        surface: bgr(surface),
        text: bgr(text),
        accent: bgr(accent),
    }
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub name: &'static str,
    pub font: &'static str,
    pub points: i32,
    pub light: Colors,
    pub dark: Colors,
}

pub const PALETTES: [Palette; 7] = [
    Palette {
        name: DEFAULT,
        font: "Microsoft YaHei UI",
        points: 9,
        light: colors(0xf7f8fa, 0xffffff, 0x1f2329, 0x2864dc),
        dark: colors(0x1e2128, 0x262b34, 0xe7eaf0, 0x78acff),
    },
    Palette {
        name: "晴海",
        font: "Segoe UI",
        points: 9,
        light: colors(0xddeffc, 0xf6fbff, 0x102e4d, 0x075799),
        dark: colors(0x0b1d33, 0x122e49, 0xe1f1ff, 0x73d5ff),
    },
    Palette {
        name: "松石",
        font: "Microsoft YaHei UI",
        points: 9,
        light: colors(0xd9f1ed, 0xf4fdfa, 0x153934, 0x006459),
        dark: colors(0x0d2626, 0x153633, 0xe2faf4, 0x62e4c7),
    },
    Palette {
        name: "紫藤",
        font: "Microsoft JhengHei UI",
        points: 9,
        light: colors(0xebe5fa, 0xfcf9ff, 0x342846, 0x6633a5),
        dark: colors(0x201a32, 0x2f2647, 0xf1e9ff, 0xd2b5ff),
    },
    Palette {
        name: "琥珀",
        font: "微软雅黑",
        points: 9,
        light: colors(0xfaebd2, 0xfffbf1, 0x462f1b, 0x934209),
        dark: colors(0x291f19, 0x392a1f, 0xffefd9, 0xffc36c),
    },
    Palette {
        name: "蔷薇",
        font: "Microsoft YaHei UI",
        points: 9,
        light: colors(0xfbe3eb, 0xfff8fa, 0x492532, 0xa32650),
        dark: colors(0x301c26, 0x422535, 0xffe9ef, 0xffabc4),
    },
    Palette {
        name: "青苔",
        font: "等线",
        points: 9,
        light: colors(0xe8efd7, 0xfbfcf2, 0x29351b, 0x46621b),
        dark: colors(0x1b261a, 0x2a3623, 0xf0f7da, 0xb9e57d),
    },
];

pub fn index(name: &str) -> usize {
    PALETTES.iter().position(|p| p.name == name).unwrap_or(0)
}

fn system_dark() -> bool {
    let mut light = 1u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut light as *mut u32).cast(),
            &mut 4,
        ) == 0
            && light == 0
    }
}

pub fn dark(mode: &str) -> bool {
    match mode {
        "深色" => true,
        "浅色" => false,
        _ => system_dark(),
    }
}

pub fn selected(cfg: &Config) -> &'static Palette {
    &PALETTES[index(cfg.get(KEY, DEFAULT))]
}

impl Palette {
    pub fn colors(&self, dark: bool, style: Interface) -> Colors {
        let mut tint = if dark { self.dark } else { self.light };
        // Each style has its own paper and raised surface. Keep named palettes'
        // ink and accent, tinting the two layers independently (parts of 16).
        let (light, night, background, surface) = match style {
            Interface::Modern => return tint,
            Interface::Classic => {
                if self.name == DEFAULT {
                    tint.background = if dark {
                        0x202020
                    } else {
                        unsafe { GetSysColor(COLOR_WINDOW) }
                    };
                }
                return tint;
            }
            Interface::Fluent => (
                colors(0xf3f3f3, 0xffffff, 0x1a1a1a, 0x0067c0),
                colors(0x202020, 0x2c2c2c, 0xffffff, 0x60cdff),
                10,
                7,
            ),
            Interface::WinUI => (
                colors(0xf3f3f3, 0xfdfdfd, 0x1b1b1b, 0x005fb8),
                colors(0x202020, 0x292929, 0xf5f5f5, 0x60cdff),
                6,
                3,
            ),
            Interface::Metro => (
                colors(0xffffff, 0xf5f5f5, 0x202020, 0x006da8),
                colors(0x171717, 0x212121, 0xffffff, 0x53c4ff),
                3,
                5,
            ),
            Interface::Developers => (
                colors(0xf2f6fb, 0xffffff, 0x25334a, 0x165dbb),
                colors(0x171f2e, 0x232f44, 0xf0f5ff, 0x82bcff),
                12,
                4,
            ),
            Interface::Rubyer => (
                colors(0xf8f8f8, 0xffffff, 0x252526, 0x0069c0),
                colors(0x1e1e1e, 0x2d2d2d, 0xe6e6e6, 0x6ec6ff),
                14,
                10,
            ),
        };
        let base = if dark { night } else { light };
        if self.name == DEFAULT {
            return base;
        }
        tint.background = mix(base.background, tint.background, background);
        tint.surface = mix(base.surface, tint.surface, surface);
        tint
    }

    pub fn menu(&self, dark: bool) -> u32 {
        let tones = if dark { self.dark } else { self.light };
        mix(tones.surface, tones.background, 5)
    }
}

#[derive(Clone, Copy)]
pub struct MenuColors {
    pub bg: u32,
    pub fg: u32,
    pub muted: u32,
    pub accent: u32,
    pub hover: u32,
    pub divider: u32,
    pub key_bg: u32,
}

pub(crate) fn contrast(a: u32, b: u32) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

use crate::quick_menu::{MODE, THEME};

pub const SCOPE: &str = "外观模式";
pub const SCOPES: [&str; 3] = ["跳转窗口", "快捷菜单", "联动设置"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    Panel,
    Menu,
    #[default]
    Linked,
}

#[derive(Clone, Copy)]
pub struct Fields {
    pub style: &'static str,
    pub theme: &'static str,
    pub mode: &'static str,
    // Secondary surface/path, accent, background, foreground, font, point size.
    pub values: [&'static str; 6],
}

pub const PANEL: Fields = Fields {
    style: "界面风格",
    theme: KEY,
    mode: "深浅主题切换",
    values: [
        "窗口列表底色",
        "现代UI强调色",
        "窗口背景颜色",
        "窗口字体颜色",
        "窗口字体名称",
        "窗口字体大小",
    ],
};
pub const MENU: Fields = Fields {
    style: "快捷菜单风格",
    theme: THEME,
    mode: MODE,
    values: [
        "菜单路径颜色",
        "菜单强调色",
        "菜单背景颜色",
        "菜单文字颜色",
        "菜单字体名称",
        "菜单字体大小",
    ],
};

impl Fields {
    pub fn keys(self) -> impl Iterator<Item = &'static str> {
        [self.style, self.theme, self.mode]
            .into_iter()
            .chain(self.values)
    }
}

impl Scope {
    pub fn read(cfg: &Config) -> Self {
        match cfg.get(SCOPE, "") {
            "跳转窗口" => Self::Panel,
            "快捷菜单" => Self::Menu,
            "联动设置" => Self::Linked,
            _ if cfg.get(THEME, "跟随外观") != "跟随外观"
                || cfg.get(MODE, "跟随外观") != "跟随外观"
                || MENU.values.iter().any(|key| !cfg.get(key, "").is_empty()) =>
            {
                Self::Menu
            }
            _ => Self::Linked,
        }
    }

    pub fn fields(self) -> Fields {
        if self == Self::Menu {
            MENU
        } else {
            PANEL
        }
    }

    pub fn select(self, cfg: &mut Config) {
        // Resolve the old partial-inheritance settings once, before an
        // independent edit can change their source. Linking never erases them.
        if cfg.get(MENU.style, "").is_empty()
            && (self != Self::Linked || Self::read(cfg) == Self::Menu)
        {
            let legacy = Self::read(cfg) == Self::Menu;
            let theme = cfg.get(THEME, "跟随外观");
            let mode = cfg.get(MODE, "跟随外观");
            let inherited = theme == "跟随外观" && mode == "跟随外观";
            let style = if legacy {
                "现代"
            } else {
                cfg.get(PANEL.style, "现代")
            }
            .to_owned();
            let theme = if theme == "跟随外观" {
                cfg.get(KEY, DEFAULT)
            } else {
                theme
            }
            .to_owned();
            let mode = if mode == "跟随外观" {
                cfg.get(PANEL.mode, "跟随系统")
            } else {
                mode
            }
            .to_owned();
            if legacy && !inherited && !cfg.get("菜单背景颜色", "").is_empty() {
                // Older explicit menu themes ignored the panel background picker.
                cfg.set("菜单背景颜色", "");
            }
            // v0.2.31 always used the panel's typeface even if the menu
            // palette was independent. Preserve that effective face on split.
            if legacy
                && cfg.get("菜单字体名称", "").is_empty()
                && cfg.get("窗口字体名称", "").is_empty()
                && selected(cfg).font != PALETTES[index(&theme)].font
            {
                cfg.set("菜单字体名称", selected(cfg).font);
            }
            for i in (if legacy { 4 } else { 1 })..6 {
                let value = cfg.get(PANEL.values[i], "");
                if !value.is_empty() && cfg.get(MENU.values[i], "").is_empty() {
                    cfg.set(MENU.values[i], &value.to_owned());
                }
            }
            if cfg.get("菜单名称列宽", "").is_empty() && !cfg.get("名称列最大宽度", "").is_empty()
            {
                cfg.set("菜单名称列宽", &cfg.get("名称列最大宽度", "").to_owned());
            }
            cfg.set(MENU.style, &style);
            cfg.set(THEME, &theme);
            cfg.set(MODE, &mode);
        }
        cfg.set(SCOPE, SCOPES[self as usize]);
    }
}

pub struct MenuAppearance<'a> {
    pub colors: MenuColors,
    pub style: Interface,
    pub face: &'a str,
    pub points: i32,
    pub spacing: i32,
    pub name_width: i32,
}

pub fn menu_preset(theme: &Palette, dark: bool, style: Interface) -> Colors {
    let mut c = theme.colors(dark, style);
    c.background = if style == Interface::Modern {
        theme.menu(dark)
    } else {
        mix(c.surface, c.background, 5)
    };
    c
}

pub fn menu_appearance(cfg: &Config) -> MenuAppearance<'_> {
    let linked = Scope::read(cfg) == Scope::Linked;
    let fields = if linked { PANEL } else { MENU };
    let legacy = cfg.value(SCOPE).is_none() && !linked;
    let name = cfg.get(fields.theme, "跟随外观");
    let mode = cfg.get(fields.mode, "跟随外观");
    let scheme = if name == "跟随外观" {
        selected(cfg)
    } else {
        &PALETTES[index(name)]
    };
    let dark = dark(if mode == "跟随外观" {
        cfg.get(PANEL.mode, "跟随系统")
    } else {
        mode
    });
    let style = Interface::from_name(cfg.get(fields.style, "现代"));
    let c = menu_preset(scheme, dark, style);
    let [path, accent, bg, fg, font, points] = fields.values;
    let custom = |key| colorref(cfg.get(key, ""));
    let bg = if legacy && (name != "跟随外观" || mode != "跟随外观") {
        None
    } else {
        custom(bg)
    }
    .unwrap_or(c.background);
    let fg = custom(fg).unwrap_or(c.text);
    let accent = custom(accent).unwrap_or(c.accent);
    let path = if linked { None } else { custom(path) };
    let font_theme = if legacy { selected(cfg) } else { scheme };
    let face = cfg.get(
        font,
        if legacy {
            cfg.get(PANEL.values[4], font_theme.font)
        } else {
            font_theme.font
        },
    );
    let default_points = if legacy {
        cfg.num(PANEL.values[5], font_theme.points)
    } else {
        font_theme.points
    };
    MenuAppearance {
        colors: menu_inks(bg, fg, accent, path),
        style,
        face,
        points: cfg.num(points, default_points).clamp(6, 36),
        spacing: cfg.num("菜单行内留白", 10).clamp(0, 40),
        name_width: cfg
            .num(
                "菜单名称列宽",
                if legacy || linked {
                    cfg.num("名称列最大宽度", 200)
                } else {
                    200
                },
            )
            .clamp(1, 4096),
    }
}

pub fn menu_inks(bg: u32, text: u32, highlight: u32, path: Option<u32>) -> MenuColors {
    let fg = if contrast(text, bg) >= 4.5 {
        text
    } else if luminance(bg) > 0.179 {
        0
    } else {
        0xffffff
    };
    let accent = if contrast(highlight, bg) >= 4.5 {
        highlight
    } else {
        fg
    };
    let hover = mix(bg, accent, 3);
    let hover = if contrast(fg, hover) >= 4.5 {
        hover
    } else {
        // A mid-tone custom background can be just above the text threshold.
        mix(
            bg,
            if luminance(fg) > luminance(bg) {
                0
            } else {
                0xffffff
            },
            3,
        )
    };
    let muted = path.unwrap_or_else(|| mix(bg, fg, 12));
    let key_bg = mix(bg, accent, 1);
    MenuColors {
        bg,
        fg,
        accent,
        hover,
        muted: if contrast(muted, bg) >= 4.5 && contrast(muted, hover) >= 4.5 {
            muted
        } else {
            fg
        },
        divider: mix(bg, fg, 3),
        key_bg: if contrast(accent, key_bg) >= 4.5 {
            key_bg
        } else {
            bg
        },
    }
}

pub fn mix(base: u32, tint: u32, parts: u32) -> u32 {
    let channel = |mask: u32| ((base & mask) * (16 - parts) + (tint & mask) * parts) / 16 & mask;
    channel(0xff) | channel(0xff00) | channel(0xff0000)
}

fn luminance(c: u32) -> f64 {
    let linear = |v: u32| {
        let s = f64::from(v & 255) / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(c) + 0.7152 * linear(c >> 8) + 0.0722 * linear(c >> 16)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn linked_look_temporarily_uses_panel_fields_without_erasing_menu_preferences() {
        let mut cfg=Config::from_text("[基础配置]\n界面风格=WPF UI\n配色主题=琥珀\n深浅主题切换=浅色\n窗口字体名称=Tahoma\n窗口字体大小=15");
        Scope::Menu.select(&mut cfg);
        cfg.set(MENU.style, "经典");
        cfg.set(THEME, "松石");
        cfg.set(MODE, "深色");
        cfg.set("菜单字体名称", "Consolas");
        cfg.set("菜单字体大小", "12");
        cfg.set("菜单背景颜色", "102030");
        let before = menu_appearance(&cfg);
        assert_eq!(
            (before.face, before.points, before.style, before.colors.bg),
            ("Consolas", 12, Interface::Classic, 0x302010)
        );
        Scope::Linked.select(&mut cfg);
        cfg.set("窗口背景颜色", "FAFBFC");
        cfg.set("现代UI强调色", "014E76");
        let linked = menu_appearance(&cfg);
        assert_eq!(
            (linked.face, linked.points, linked.style),
            ("Tahoma", 15, Interface::Fluent)
        );
        assert_eq!(
            (linked.colors.bg, linked.colors.accent),
            (0xfcfbfa, 0x764e01)
        );
        Scope::Panel.select(&mut cfg);
        cfg.set("窗口字体大小", "26");
        let restored = menu_appearance(&cfg);
        assert_eq!(
            (
                restored.face,
                restored.points,
                restored.style,
                restored.colors.bg
            ),
            ("Consolas", 12, Interface::Classic, 0x302010)
        );
    }

    #[test]
    fn first_split_freezes_inherited_menu_values_before_editing_the_panel() {
        let mut cfg=Config::from_text("[基础配置]\n配色主题=晴海\n深浅主题切换=浅色\n窗口字体大小=11\n快捷菜单主题=跟随外观\n快捷菜单明暗=跟随外观");
        let bg = menu_appearance(&cfg).colors.bg;
        Scope::Panel.select(&mut cfg);
        cfg.set(KEY, "紫藤");
        cfg.set(PANEL.mode, "深色");
        cfg.set("窗口字体大小", "22");
        let menu = menu_appearance(&cfg);
        assert_eq!(menu.colors.bg, bg);
        assert_eq!((menu.face, menu.points), ("Segoe UI", 11));
    }

    #[test]
    fn legacy_separate_palette_keeps_its_original_typeface_when_linked_and_restored() {
        let mut cfg = Config::from_text(
            "[基础配置]\n配色主题=晴海\n快捷菜单主题=松石\n快捷菜单明暗=深色\n窗口字体大小=13",
        );
        let bg = menu_appearance(&cfg).colors.bg;
        Scope::Linked.select(&mut cfg);
        cfg.set(KEY, "紫藤");
        Scope::Menu.select(&mut cfg);
        let restored = menu_appearance(&cfg);
        assert_eq!(
            (restored.face, restored.points, restored.colors.bg),
            ("Segoe UI", 13, bg)
        );
    }

    #[test]
    fn menu_legibility_and_independent_theme() {
        use crate::quick_menu::{MODE, THEME};
        let mut cfg = Config::from_text("[基础配置]\n菜单背景颜色=171717");
        for p in PALETTES {
            cfg.set(THEME, p.name);
            for dark in [false, true] {
                cfg.set(MODE, if dark { "深色" } else { "浅色" });
                let c = menu_appearance(&cfg).colors;
                assert_eq!(c.bg, p.menu(dark));
                for (fg, bg) in [
                    (c.fg, c.bg),
                    (c.muted, c.bg),
                    (c.fg, c.hover),
                    (c.muted, c.hover),
                    (c.accent, c.key_bg),
                ] {
                    assert!(contrast(fg, bg) >= 4.5, "{}: {fg:x} on {bg:x}", p.name);
                }
            }
        }
    }

    #[test]
    fn presets_keep_text_readable_on_cards_and_selection() {
        for style in Interface::ALL {
            if style == Interface::Classic {
                continue;
            } // User's Windows system color.
            for p in PALETTES {
                for dark in [false, true] {
                    let c = p.colors(dark, style);
                    for paper in [c.background, c.surface, mix(c.surface, c.accent, 2)] {
                        assert!(
                            contrast(c.text, paper) >= 4.5,
                            "{style:?} {} dark={dark}",
                            p.name
                        );
                    }
                    let menu = menu_preset(&p, dark, style);
                    let inks = menu_inks(menu.background, menu.text, menu.accent, None);
                    for paper in [inks.bg, inks.hover] {
                        assert!(
                            contrast(inks.fg, paper) >= 4.5 && contrast(inks.muted, paper) >= 4.5,
                            "{style:?} {} dark={dark}",
                            p.name
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn presets_keep_labels_and_selected_paths_readable() {
        for p in &PALETTES[1..] {
            for (c, on_accent) in [(p.light, 0xffffff), (p.dark, 0x141414)] {
                for (ink, paper) in [
                    (c.text, c.background),
                    (c.text, c.surface),
                    (on_accent, c.accent),
                    (c.accent, mix(c.surface, c.accent, 3)),
                ] {
                    let (a, b) = (luminance(ink), luminance(paper));
                    assert!(
                        (a.max(b) + 0.05) / (a.min(b) + 0.05) >= 4.5,
                        "{}: {ink:x} on {paper:x}",
                        p.name
                    );
                }
            }
        }
    }
}
