use super::*;
use std::sync::LazyLock;

// One phase for all surfaces, including a list opened partway through a cycle.
static START: LazyLock<Instant> = LazyLock::new(Instant::now);
// Five speed units retain the original eight-second cycle.
const UNIT_PERIOD_MS: u128 = 40_000;
const LIGHT: [u32; 8] = [
    0xe73361, 0xe66417, 0xc39700, 0x12a35c, 0x009cb7, 0x2863ec, 0x8040e1, 0xd62fb8,
];
const DARK: [u32; 8] = [
    0xff6085, 0xffab56, 0xffec72, 0x4aef99, 0x42eaff, 0x689fff, 0xb18aff, 0xff76da,
];

pub(super) struct Marquee {
    ring: HRGN,
    colors: [u32; 8],
    band: i32,
    period_ms: u128,
}

impl Drop for Marquee {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.ring);
        }
    }
}

impl Marquee {
    pub(super) fn new(
        s: &Style,
        w: i32,
        h: i32,
        callout: Option<&callout::Callout>,
    ) -> Option<Self> {
        let width = s.px(s.marquee_width).max(1);
        if w <= 2 * width || h <= 2 * width {
            return None;
        }
        let frame = s.frame_diameter();
        let region = |inset: i32| unsafe {
            let diameter = frame - 2 * inset;
            if let Some(c) = callout {
                c.region(inset)
            } else if diameter > 0 {
                CreateRoundRectRgn(
                    inset,
                    inset,
                    w + 1 - inset,
                    h + 1 - inset,
                    diameter,
                    diameter,
                )
            } else {
                CreateRectRgn(inset, inset, w - inset, h - inset)
            }
        };
        let ring = region(0);
        if ring.is_null() {
            return None;
        }
        let inner = region(width);
        unsafe {
            let ok = !inner.is_null() && CombineRgn(ring, ring, inner, RGN_DIFF) != 0;
            if !inner.is_null() {
                DeleteObject(inner);
            }
            if !ok {
                DeleteObject(ring);
                return None;
            }
        }
        // Respect a custom background even if it differs from the system mode.
        let bg = if callout.is_some() { s.surface } else { s.bg };
        let ramp = if contrast(bg) == 0xffffff {
            DARK
        } else {
            LIGHT
        };
        let colors = ramp.map(|rgb| mix(rgb.swap_bytes() >> 8, s.accent, 2));
        let band = if callout.is_some() {
            s.px(18)
        } else {
            ((frame + 1) / 2).max(width)
        };
        Some(Self {
            ring,
            colors,
            band: band.min(w / 2).min(h / 2),
            period_ms: UNIT_PERIOD_MS / s.marquee_speed as u128,
        })
    }

    pub(super) fn paint(&self, dc: HDC, screen: Area) {
        let (w, h, b) = (screen.w, screen.h, self.band);
        let side = h - 2 * b;
        let length = 2 * (w + side);
        let offset =
            (START.elapsed().as_millis() % self.period_ms * length as u128 / self.period_ms) as i32;
        // Split only at palette stops and corners; no per-pixel GDI calls and
        // no repaint of text, controls, or path rows on an animation tick.
        unsafe {
            let saved = SaveDC(dc);
            if saved == 0 {
                return;
            }
            if ExtSelectClipRgn(dc, self.ring, RGN_AND) > 1 {
                let mut at = length - offset;
                for (x, y, span, vertical, reverse) in [
                    (0, 0, w, false, false),
                    (w - b, b, side, true, false),
                    (0, h - b, w, false, true),
                    (0, b, side, true, true),
                ] {
                    let mut pos = 0;
                    while pos < span {
                        let stop = (at * 8 / length + 1) * length;
                        let n = ((stop + 7) / 8 - at).min(span - pos);
                        let (start, from, to) = if reverse {
                            (span - pos - n, at + n, at)
                        } else {
                            (pos, at, at + n)
                        };
                        let (x, y, dx, dy, mode) = if vertical {
                            (x, y + start, b, n, GRADIENT_FILL_RECT_V)
                        } else {
                            (x + start, y, n, b, GRADIENT_FILL_RECT_H)
                        };
                        let vertices = [
                            self.vertex(x, y, from, length),
                            self.vertex(x + dx, y + dy, to, length),
                        ];
                        let mesh = GRADIENT_RECT {
                            UpperLeft: 0,
                            LowerRight: 1,
                        };
                        GdiGradientFill(
                            dc,
                            vertices.as_ptr(),
                            2,
                            std::ptr::from_ref(&mesh).cast(),
                            1,
                            mode,
                        );
                        pos += n;
                        at += n;
                    }
                }
            }
            RestoreDC(dc, saved);
        }
    }

    fn vertex(&self, x: i32, y: i32, at: i32, length: i32) -> TRIVERTEX {
        let scaled = at * 8;
        let index = (scaled / length) as usize % 8;
        let a = self.colors[index];
        let b = self.colors[(index + 1) % 8];
        let t = (scaled % length) as f32 / length as f32;
        let channel = |shift: u32| {
            let a = ((a >> shift) & 255) as f32;
            let b = ((b >> shift) & 255) as f32;
            ((a + (b - a) * t) * 256.0) as u16
        };
        TRIVERTEX {
            x,
            y,
            Red: channel(0),
            Green: channel(8),
            Blue: channel(16),
            Alpha: 0,
        }
    }
}
