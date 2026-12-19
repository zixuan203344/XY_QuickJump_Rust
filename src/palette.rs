//! Matching light and dark colors for the jump panel and the settings accents.

pub const KEY: &str = "配色主题";
pub const DEFAULT: &str = "默认";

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
    pub light: Colors,
    pub dark: Colors,
}

pub const PALETTES: [Palette; 7] = [
    Palette {
        name: DEFAULT,
        light: colors(0xf7f8fa, 0xffffff, 0x1f2329, 0x2864dc),
        dark: colors(0x1e2128, 0x262b34, 0xe7eaf0, 0x78acff),
    },
    Palette {
        name: "晴海",
        light: colors(0xddeffc, 0xf6fbff, 0x102e4d, 0x075799),
        dark: colors(0x0b1d33, 0x122e49, 0xe1f1ff, 0x73d5ff),
    },
    Palette {
        name: "松石",
        light: colors(0xd9f1ed, 0xf4fdfa, 0x153934, 0x006459),
        dark: colors(0x0d2626, 0x153633, 0xe2faf4, 0x62e4c7),
    },
    Palette {
        name: "紫藤",
        light: colors(0xebe5fa, 0xfcf9ff, 0x342846, 0x6633a5),
        dark: colors(0x201a32, 0x2f2647, 0xf1e9ff, 0xd2b5ff),
    },
    Palette {
        name: "琥珀",
        light: colors(0xfaebd2, 0xfffbf1, 0x462f1b, 0x934209),
        dark: colors(0x291f19, 0x392a1f, 0xffefd9, 0xffc36c),
    },
    Palette {
        name: "蔷薇",
        light: colors(0xfbe3eb, 0xfff8fa, 0x492532, 0xa32650),
        dark: colors(0x301c26, 0x422535, 0xffe9ef, 0xffabc4),
    },
    Palette {
        name: "青苔",
        light: colors(0xe8efd7, 0xfbfcf2, 0x29351b, 0x46621b),
        dark: colors(0x1b261a, 0x2a3623, 0xf0f7da, 0xb9e57d),
    },
];

pub fn index(name: &str) -> usize {
    PALETTES.iter().position(|p| p.name == name).unwrap_or(0)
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
