//! Panel, toolbar and popup use the same state colors and control geometry.
use super::*;

impl Canvas {
    fn outlined(&self, r: Area, edge: u32, fill: u32, radius: i32, width: i32) {
        self.fill(r, edge, radius);
        self.fill(r.inset(width, width), fill, (radius - width).max(0));
    }

    pub(super) fn frame(&self, s: &Style, l: &Layout, mode: Mode) {
        let px = |n| s.px(n);
        match s.interface {
            Interface::Classic | Interface::Modern | Interface::Fluent => {
                self.fill(l.screen, s.border, s.radius());
                self.fill(l.screen.inset(1, 1), s.bg, s.radius());
                if s.fluent() && mode == Mode::Panel {
                    self.fluent_header(s, l);
                }
            }
            Interface::Metro => {
                self.outlined(l.screen, s.accent, s.bg, 0, px(1));
                self.fill(
                    Area {
                        h: l.header.h.max(px(3)),
                        ..l.screen
                    },
                    s.accent,
                    0,
                );
            }
            _ => {
                // The window region clips the outer fill. RoundRect with NULL_PEN
                // omits the final pixel, so extend the inner fill on both axes.
                let width = px(1);
                let radius = s.frame_diameter() / 2;
                let inner = l.screen.inset(width, width);
                self.fill(l.screen, s.border, 0);
                self.fill(
                    Area {
                        w: inner.w + 1,
                        h: inner.h + 1,
                        ..inner
                    },
                    s.bg,
                    radius - width,
                );
                if s.interface == Interface::Developers {
                    let line = Area::new(
                        px(10),
                        l.header.h.max(px(5)) - px(2),
                        l.screen.w - px(20),
                        px(2),
                    );
                    self.fill(line, s.accent, 0);
                } else if s.interface == Interface::Rubyer && l.header.h > 0 {
                    let badge = Area::new(px(7), (l.header.h - px(30)) / 2, px(30), px(30));
                    self.fill(badge, mix(s.bg, s.accent, 3), px(15));
                }
            }
        }
    }

    pub(super) fn search(&self, s: &Style, r: Area, focus: bool, hot: bool) {
        let px = |n| s.px(n);
        let edge = if focus { s.accent } else { s.border };
        match s.interface {
            Interface::Classic | Interface::Modern => {
                self.fill(r, edge, s.radius());
                self.fill(r.inset(1, 1), s.surface, s.radius());
            }
            Interface::Fluent | Interface::WinUI => self.fluent_search(s, r, focus),
            Interface::Metro | Interface::Developers | Interface::Rubyer => {
                let edge = if hot || focus { s.accent } else { edge };
                let radius = if s.interface == Interface::Rubyer {
                    (r.h / 2).min(px(20))
                } else {
                    s.radius()
                };
                let width = if focus || s.interface == Interface::Metro {
                    px(2)
                } else {
                    px(1)
                };
                self.outlined(r, edge, s.surface, radius, width);
                if s.search_icon() {
                    self.magnifier(s, r, if focus || hot { s.accent } else { s.subtle });
                }
            }
        }
    }

    fn rail(&self, s: &Style, r: Area) {
        let marker = r.centered(s.px(16).min(r.h - s.px(6)));
        self.fill(
            Area {
                w: s.px(3) + 1,
                ..marker
            },
            s.accent,
            s.px(2),
        );
    }

    pub(super) fn button(
        &self,
        s: &Style,
        r: Area,
        hit: Hit,
        active: bool,
        hot: bool,
        disabled: bool,
    ) -> (u32, u32) {
        let px = |n| s.px(n);
        let path = hit == Hit::ActivePath;
        let bg = if hot { s.hover } else { s.surface };
        let ink = if disabled { s.subtle } else { s.fg };
        match s.interface {
            Interface::Classic | Interface::Modern => {
                let bg = if active { s.accent } else { bg };
                let accent_path = path && !disabled && s.modern_layout();
                if accent_path {
                    self.fill(r, s.accent, s.radius());
                } else if !s.modern_layout() {
                    self.fill(r, s.border, 0);
                }
                self.fill(r.inset(1, 1), bg, s.radius());
                let ink = if active {
                    s.on_accent
                } else if accent_path {
                    s.accent
                } else {
                    ink
                };
                (bg, ink)
            }
            Interface::Fluent => (self.fluent_button(s, r, active, hot, path), ink),
            Interface::WinUI => {
                if path {
                    self.outlined(r, s.border, bg, s.radius(), 1);
                    (bg, ink)
                } else if active || hot {
                    let tile = r.inset(px(1), px(1));
                    let bg = if active { s.selection } else { bg };
                    self.fill(tile, bg, s.radius());
                    if active {
                        self.rail(s, tile);
                    }
                    (bg, ink)
                } else {
                    (s.bg, s.on_bg)
                }
            }
            Interface::Metro | Interface::Rubyer => {
                let radius = if s.interface == Interface::Metro {
                    0
                } else {
                    r.h / 2
                };
                if active {
                    self.fill(r, s.accent, radius);
                    (s.accent, s.on_accent)
                } else {
                    if path && !disabled {
                        self.outlined(r, s.accent, bg, radius, px(1));
                    } else {
                        self.fill(r, bg, radius);
                    }
                    (bg, ink)
                }
            }
            Interface::Developers => {
                let bg = if active { s.selection } else { bg };
                let edge = if active || hot { s.accent } else { s.border };
                self.outlined(r, edge, bg, s.radius(), px(1));
                (bg, ink)
            }
        }
    }

    pub(super) fn path_row(&self, s: &Style, r: Area, bg: u32, selected: bool, hot: bool) {
        if s.fluent() {
            self.fluent_card(s, r, bg, selected, hot);
            return;
        }
        if !selected && !hot {
            return;
        }
        let px = |n| s.px(n);
        match s.interface {
            Interface::WinUI => {
                let tile = r.inset(px(3), px(2));
                self.fill(tile, bg, s.radius());
                if selected {
                    self.rail(s, tile);
                }
            }
            Interface::Developers => {
                let tile = r.inset(px(1), px(1));
                if selected {
                    self.outlined(tile, s.accent, bg, s.radius(), px(1));
                } else {
                    self.fill(tile, bg, s.radius());
                }
            }
            Interface::Rubyer => {
                let tile = r.inset(px(3), px(2));
                self.fill(tile, bg, (tile.h / 2).min(px(20)));
                if selected {
                    let dot = Area {
                        x: tile.x + px(7),
                        w: px(7),
                        ..tile.centered(px(7))
                    };
                    self.fill(dot, s.accent, px(4));
                }
            }
            _ => self.fill(r, bg, s.radius()),
        }
    }
}
