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
        Graphics::Gdi::{GetSysColor, COLOR_MENU, COLOR_MENUTEXT, COLOR_WINDOW},
        System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD},
    },
};

pub const KEY: &str = "配色主题";
pub const DEFAULT: &str = "默认";

pub const STYLES: [&str; 3] = ["现代", "经典", "WPF UI"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interface {
    Modern,
    Classic,
    Fluent,
}

impl Interface {
    pub fn from_name(name: &str) -> Self {
        match name {
            "经典" => Self::Classic,
            "WPF UI" => Self::Fluent,
            _ => Self::Modern,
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
        points: 10,
        light: colors(0xddeffc, 0xf6fbff, 0x102e4d, 0x075799),
        dark: colors(0x0b1d33, 0x122e49, 0xe1f1ff, 0x73d5ff),
    },
    Palette {
        name: "松石",
        font: "Microsoft YaHei UI",
        points: 10,
        light: colors(0xd9f1ed, 0xf4fdfa, 0x153934, 0x006459),
        dark: colors(0x0d2626, 0x153633, 0xe2faf4, 0x62e4c7),
    },
    Palette {
        name: "紫藤",
        font: "Microsoft JhengHei UI",
        points: 10,
        light: colors(0xebe5fa, 0xfcf9ff, 0x342846, 0x6633a5),
        dark: colors(0x201a32, 0x2f2647, 0xf1e9ff, 0xd2b5ff),
    },
    Palette {
        name: "琥珀",
        font: "微软雅黑",
        points: 10,
        light: colors(0xfaebd2, 0xfffbf1, 0x462f1b, 0x934209),
        dark: colors(0x291f19, 0x392a1f, 0xffefd9, 0xffc36c),
    },
    Palette {
        name: "蔷薇",
        font: "Microsoft YaHei UI",
        points: 11,
        light: colors(0xfbe3eb, 0xfff8fa, 0x492532, 0xa32650),
        dark: colors(0x301c26, 0x422535, 0xffe9ef, 0xffabc4),
    },
    Palette {
        name: "青苔",
        font: "等线",
        points: 11,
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
        let mut colors = if dark { self.dark } else { self.light };
        if style == Interface::Fluent {
            // Neutral shell, raised cards, and a Windows 11 accent. Named
            // palettes tint both layers without losing their distinct ink.
            let base = if dark {
                Colors {
                    background: 0x202020,
                    surface: 0x2c2c2c,
                    text: 0xffffff,
                    accent: bgr(0x60cdff),
                }
            } else {
                Colors {
                    background: 0xf3f3f3,
                    surface: 0xffffff,
                    text: 0x1a1a1a,
                    accent: bgr(0x0067c0),
                }
            };
            if self.name == DEFAULT {
                return base;
            }
            colors.background = mix(base.background, colors.background, 10);
            colors.surface = mix(base.surface, colors.surface, 7);
        } else if style == Interface::Classic && self.name == DEFAULT {
            colors.background = if dark {
                0x202020
            } else {
                unsafe { GetSysColor(COLOR_WINDOW) }
            };
        }
        colors
    }

    pub fn menu(&self) -> u32 {
        if self.name == DEFAULT {
            return unsafe { GetSysColor(COLOR_MENU) };
        }
        // Windows owns native menu text; use the matching surface for its ink.
        let ink = unsafe { GetSysColor(COLOR_MENUTEXT) };
        if (ink & 255) + ((ink >> 8) & 255) + ((ink >> 16) & 255) > 382 {
            self.dark.surface
        } else {
            self.light.surface
        }
    }
}

pub fn menu_color(cfg: &Config) -> Option<u32> {
    colorref(cfg.get("菜单背景颜色", "")).or_else(|| {
        let theme = selected(cfg);
        (theme.name != DEFAULT).then(|| theme.menu())
    })
}

pub fn mix(base: u32, tint: u32, parts: u32) -> u32 {
    let channel = |mask: u32| ((base & mask) * (16 - parts) + (tint & mask) * parts) / 16 & mask;
    channel(0xff) | channel(0xff00) | channel(0xff0000)
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn fluent_presets_keep_text_readable_on_cards_and_selection() {
        for p in PALETTES {
            for dark in [false, true] {
                let c = p.colors(dark, Interface::Fluent);
                for paper in [c.background, c.surface, mix(c.surface, c.accent, 2)] {
                    let (a, b) = (luminance(c.text), luminance(paper));
                    assert!((a.max(b) + 0.05) / (a.min(b) + 0.05) >= 4.5, "{}", p.name);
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
