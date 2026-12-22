//! Fluent details share the panel's back buffer, hit rectangles and DPI scale.
use super::*;

impl Canvas {
    pub(super) fn fluent_header(&self, s: &Style, l: &Layout) {
        let bottom = l.search.y.min(l.screen.h - s.px(8));
        let top = s.px(8);
        if bottom <= top {
            return;
        }
        let tint = mix(s.bg, s.accent, if s.dark { 2 } else { 1 });
        let vertex = |x, y, color: u32| TRIVERTEX {
            x,
            y,
            Red: (color << 8) as u16,
            Green: (color & 0xff00) as u16,
            Blue: ((color >> 8) & 0xff00) as u16,
            Alpha: 0,
        };
        let vertices = [
            vertex(s.px(1), top, tint),
            vertex(l.screen.w - s.px(1), bottom, s.bg),
        ];
        let mesh = GRADIENT_RECT {
            UpperLeft: 0,
            LowerRight: 1,
        };
        let inset = s.px(1).max(1);
        let header = Area::new(inset, inset, l.screen.w - 2 * inset, top * 2);
        unsafe {
            crate::rounded::fill(self.dc, header.rect(), tint, s.frame_diameter() - 2 * inset);
        }
        unsafe {
            GdiGradientFill(
                self.dc,
                vertices.as_ptr(),
                2,
                (&mesh as *const GRADIENT_RECT).cast(),
                1,
                GRADIENT_FILL_RECT_V,
            );
        }
    }

    pub(super) fn fluent_search(&self, s: &Style, r: Area, focus: bool) {
        let px = |n| s.px(n);
        self.fill(r, s.border, px(5));
        self.fill(r.inset(1, 1), s.surface, px(4));
        let h = if focus { px(2) } else { 1 };
        self.fill(
            Area::new(r.x + px(4), r.y + r.h - h - 1, r.w - px(8), h),
            if focus {
                s.accent
            } else {
                mix(s.surface, s.fg, 7)
            },
            0,
        );

        self.magnifier(s, r, if focus { s.accent } else { s.subtle });
    }

    // Vector magnifier: no dependency on a particular symbol font.
    pub(super) fn magnifier(&self, s: &Style, r: Area, ink: u32) {
        let px = |n| s.px(n);
        let x = r.x + px(9);
        let y = r.centered(px(14)).y;
        let ring = Area::new(x, y, px(11), px(11));
        self.fill(ring, ink, px(6));
        self.fill(ring.inset(px(1), px(1)), s.surface, px(5));
        self.stroke(
            s,
            ink,
            &[
                POINT {
                    x: x + px(9),
                    y: y + px(9),
                },
                POINT {
                    x: x + px(14),
                    y: y + px(14),
                },
            ],
        );
    }

    pub(super) fn fluent_button(
        &self,
        s: &Style,
        r: Area,
        active: bool,
        hot: bool,
        path: bool,
    ) -> u32 {
        let bg = if hot { s.hover } else { s.surface };
        if path {
            self.fill(r, s.border, s.px(5));
            self.fill(r.inset(1, 1), bg, s.px(4));
        } else if active || hot {
            self.fill(r, bg, s.px(5));
        }
        if active {
            let w = s.px(18).min(r.w);
            self.fill(
                Area::new(r.x + (r.w - w) / 2, r.y + r.h - s.px(3), w, s.px(3)),
                s.accent,
                s.px(2),
            );
        }
        bg
    }

    pub(super) fn fluent_card(&self, s: &Style, row: Area, bg: u32, selected: bool, hot: bool) {
        let px = |n| s.px(n);
        let card = row.inset(0, px(2));
        let edge = if selected || hot {
            mix(s.border, s.accent, 4)
        } else {
            s.border
        };
        self.fill(card, edge, px(6));
        self.fill(card.inset(1, 1), bg, px(5));
        if selected {
            let marker = row.centered(px(17).min(card.h - px(4)));
            self.fill(
                Area {
                    w: px(3) + 1,
                    ..marker
                },
                s.accent,
                px(2),
            );
        }
        if s.icons {
            let tint = mix(bg, s.accent, if selected { 5 } else { 2 });
            self.folder(s, row.x + px(13), row, s.accent, tint);
        }
        let x = row.x + row.w - px(16);
        let y = row.y + row.h / 2;
        self.stroke(
            s,
            if hot || selected { s.accent } else { s.subtle },
            &[
                POINT { x, y: y - px(4) },
                POINT { x: x + px(4), y },
                POINT { x, y: y + px(4) },
            ],
        );
    }

    // The magnifier handle and chevron consist only of 45-degree strokes.
    // Blend the few pixels next to each centerline, respecting the row clip.
    fn stroke(&self, s: &Style, ink: u32, points: &[POINT]) {
        let mut clip = RECT::default();
        unsafe {
            if GetClipBox(self.dc, &mut clip) <= 1 {
                return;
            }
            GdiFlush();
        }
        let (w, h) = self.size;
        let ink = ink.swap_bytes() >> 8;
        let radius = s.dpi as f32 / 192.0;
        let bleed = (radius * std::f32::consts::SQRT_2 + 0.5).ceil() as i32;
        for (i, segment) in points.windows(2).enumerate() {
            let (a, b) = (segment[0], segment[1]);
            let step = (b.x - a.x).signum();
            for y in (a.y + i as i32).max(clip.top).max(0)..=(b.y).min(clip.bottom - 1).min(h - 1) {
                let center = a.x + (y - a.y) * step;
                for x in (center - bleed).max(clip.left).max(0)
                    ..=(center + bleed).min(clip.right - 1).min(w - 1)
                {
                    let d = (x - center).abs() as f32 * std::f32::consts::FRAC_1_SQRT_2;
                    let a = crate::rounded::coverage(radius - d);
                    if a == 0 {
                        continue;
                    }
                    unsafe {
                        let p = self.pixels.add(y as usize * w as usize + x as usize);
                        let channel =
                            |mask| (((*p & mask) * (256 - a) + (ink & mask) * a) >> 8) & mask;
                        *p = channel(0xff00ff) | channel(0xff00);
                    }
                }
            }
        }
    }
}
