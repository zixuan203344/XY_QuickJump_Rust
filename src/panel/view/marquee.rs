use super::*;
use crate::rounded::coverage;
use std::{ops::Range, sync::LazyLock};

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
const CYCLE: usize = LIGHT.len() * 256;

// The two weights sum to the outer coverage. Only the fringe needs the
// original GDI color; the interior of the band is overwritten on every tick.
struct Fringe {
    index: usize,
    phase: usize,
    surface: u32,
    stroke: u32,
    base: u32,
}

pub(super) struct Marquee {
    clear: Vec<Range<usize>>,
    band: Vec<(usize, usize)>,
    fringe: Vec<Fringe>,
    colors: [u32; 8],
    period_ms: u128,
}

impl Marquee {
    pub(super) fn new(
        s: &Style,
        w: i32,
        h: i32,
        callout: Option<&callout::Callout>,
    ) -> Option<Self> {
        if !s.marquee && callout.is_none() && s.frame_diameter() == 0 {
            return None;
        }
        let body = callout.map_or(Area::new(0, 0, w, h), |c| c.body());
        let radius = callout
            .map_or(s.frame_diameter() as f32 * 0.5, |c| c.radius())
            .min(w.min(body.h) as f32 * 0.5);
        let (width, colors, period_ms) = if s.marquee {
            // Respect a custom background even if it differs from the system mode.
            let bg = if callout.is_some() { s.surface } else { s.bg };
            let ramp = if contrast(bg) == 0xffffff {
                DARK
            } else {
                LIGHT
            };
            let colors = ramp.map(|rgb| argb(mix(rgb.swap_bytes() >> 8, s.accent, 2)));
            (
                s.px(s.marquee_width).max(1),
                colors,
                UNIT_PERIOD_MS / s.marquee_speed as u128,
            )
        } else if let Some(c) = callout {
            (s.px(1).max(1), [argb(c.border(s)); 8], 0)
        } else {
            // The main panel already painted its static inset border.
            (0, [0; 8], 0)
        };
        let mut mask = Self {
            clear: Vec::new(),
            band: Vec::new(),
            fringe: Vec::new(),
            colors,
            period_ms,
        };
        // Visit only the strips containing the stroke, corners or arrow, not
        // the list interior. All distances are measured at pixel centers.
        let corner = radius.ceil() as i32;
        for row in 0..h {
            let end = (row - body.y).min(body.y + body.h - 1 - row);
            let span = if end < width {
                w
            } else if end < corner {
                corner
            } else {
                width
            }
            .min(w);
            let y = row as f32 + 0.5;
            for col in (0..span).chain(span.max(w - span)..w) {
                let x = col as f32 + 0.5;
                let dx = x.min(w as f32 - x);
                let dy = callout.map_or(end as f32 + 0.5, |c| c.vertical_distance(x, y));
                let distance = if dx < radius && dy < radius {
                    let a = radius - dx;
                    let b = radius - dy;
                    radius - (a * a + b * b).sqrt()
                } else {
                    dx.min(dy)
                };
                let index = row as usize * w as usize + col as usize;
                let outer = coverage(distance);
                if outer == 0 {
                    // In particular, the transparent rows beside the arrow
                    // cost two runs per row rather than a sample per pixel.
                    if let Some(last) = mask.clear.last_mut().filter(|r| r.end == index) {
                        last.end += 1;
                    } else {
                        mask.clear.push(index..index + 1);
                    }
                    continue;
                }
                let surface = if width == 0 {
                    outer
                } else {
                    coverage(distance - width as f32)
                };
                if surface == 256 {
                    continue;
                }
                let phase = if s.marquee { phase(body, x, y) } else { 0 };
                let stroke = outer - surface;
                if stroke == 256 {
                    mask.band.push((index, phase));
                } else {
                    mask.fringe.push(Fringe {
                        index,
                        phase,
                        surface,
                        stroke,
                        base: 0,
                    });
                }
            }
        }
        Some(mask)
    }

    pub(super) fn compose(&mut self, pixels: &mut [u32], fresh: bool) {
        let offset = if self.period_ms == 0 {
            0
        } else {
            (START.elapsed().as_millis() % self.period_ms * CYCLE as u128 / self.period_ms) as usize
        };
        self.compose_at(pixels, fresh, offset);
    }

    fn compose_at(&mut self, pixels: &mut [u32], fresh: bool, offset: usize) {
        let color = |phase: usize| {
            if self.period_ms == 0 {
                return self.colors[0];
            }
            let pos = phase + CYCLE - offset;
            let i = (pos >> 8) % self.colors.len();
            let t = (pos & 255) as u32;
            let next = self.colors[(i + 1) % self.colors.len()];
            blend(self.colors[i], 256 - t, next, t)
        };
        for run in &self.clear {
            pixels[run.clone()].fill(0);
        }
        for &(index, phase) in &self.band {
            pixels[index] = color(phase);
        }
        for edge in &mut self.fringe {
            let pixel = &mut pixels[edge.index];
            if fresh && edge.surface != 0 {
                edge.base = *pixel;
            }
            *pixel = blend(edge.base, edge.surface, color(edge.phase), edge.stroke);
        }
    }
}

// Project each inset rectangle onto the same clockwise perimeter. Adjacent
// sides agree at their common corner, and the pointer follows its base edge.
fn phase(body: Area, x: f32, y: f32) -> usize {
    let (w, h) = (body.w as f32, body.h as f32);
    let y = (y - body.y as f32).clamp(0.0, h);
    let dx = x.min(w - x);
    let dy = y.min(h - y);
    let perimeter = 2.0 * (w + h);
    let at = if dy <= dx {
        let along = w * (x - dy) / (w - 2.0 * dy).max(1.0);
        if y < h * 0.5 {
            along
        } else {
            2.0 * w + h - along
        }
    } else {
        let along = h * (y - dx) / (h - 2.0 * dx).max(1.0);
        if x < w * 0.5 {
            perimeter - along
        } else {
            w + along
        }
    };
    (at * CYCLE as f32 / perimeter) as usize
}

fn argb(colorref: u32) -> u32 {
    0xff00_0000 | (colorref.swap_bytes() >> 8)
}

// Scale two byte lanes at once, including alpha. The weights sum to at most
// 256, so the result is premultiplied without overflowing into the next lane.
fn blend(a: u32, wa: u32, b: u32, wb: u32) -> u32 {
    const MASK: u32 = 0x00ff_00ff;
    let pair = |a: u32, b: u32| (((a & MASK) * wa + (b & MASK) * wb + 0x0080_0080) >> 8) & MASK;
    pair(a, b) | (pair(a >> 8, b >> 8) << 8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn odd_frame_diameter_keeps_half_pixel_radius_and_premultiplied_corners() {
        let cfg = Config::from_text("[基础配置]\n界面风格=现代");
        let s = Style::read(&cfg, 96);
        let mut mask = Marquee::new(&s, 48, 32, None).unwrap();
        let mut pixels = vec![0xffff_ffff; 48 * 32];
        mask.compose(&mut pixels, true);
        assert_eq!(pixels[0], 0);
        assert!((1..128).contains(&(pixels[4] >> 24)));
        assert_eq!(pixels[24], 0xffff_ffff);
        for i in 0..24 {
            let p = pixels[i];
            assert_eq!(p, (p >> 24) * 0x0101_0101);
            assert_eq!(p, pixels[47 - i]);
            assert_eq!(p, pixels[pixels.len() - 1 - i]);
        }
    }

    #[test]
    fn square_panels_keep_opaque_corners_and_scaled_stroke_width() {
        for name in ["经典", "MahApps.Metro"] {
            let cfg = Config::from_text(&format!("[基础配置]\n界面风格={name}\n彩虹外框粗细=2"));
            let mut s = Style::read(&cfg, 144);
            assert!(Marquee::new(&s, 40, 24, None).is_none());
            s.marquee = true;
            let mut mask = Marquee::new(&s, 40, 24, None).unwrap();
            let mut pixels = vec![0xff00_0000; 40 * 24];
            mask.compose(&mut pixels, true);
            assert!(pixels.iter().all(|p| p >> 24 == 255));
            assert_ne!(pixels[0], 0xff00_0000);
            assert_ne!(pixels[2 * 40 + 20], 0xff00_0000);
            assert_eq!(pixels[3 * 40 + 20], 0xff00_0000);
        }
    }

    #[test]
    fn timer_reuses_the_last_gdi_colors_not_the_previous_blend() {
        let cfg = Config::from_text("[基础配置]\n界面风格=Rubyer WPF\n彩虹外框=开启");
        let s = Style::read(&cfg, 144);
        let mut mask = Marquee::new(&s, 96, 64, None).unwrap();
        let [dark, light] = [0xff00_0000, 0xffff_ffff].map(|base| {
            let mut pixels = vec![base; 96 * 64];
            mask.compose_at(&mut pixels, true, 0);
            let first = pixels.clone();
            mask.compose_at(&mut pixels, false, CYCLE / 3);
            assert_ne!(pixels[48], first[48]);
            mask.compose_at(&mut pixels, false, 0);
            assert_eq!(pixels, first);
            // At this DPI the inner arc crosses this pixel near its center.
            pixels[15 * 96 + 3]
        });
        assert_eq!(dark >> 24, 255);
        assert!(light > dark);
    }
}
