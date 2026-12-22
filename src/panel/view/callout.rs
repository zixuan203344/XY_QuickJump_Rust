use super::*;

// Coordinates are local to the final, work-area-clamped popup, not the
// ideal position centered on the button.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Callout {
    width: i32,
    height: i32,
    tip: i32,
    depth: i32,
    radius: i32,
    above: bool,
}

pub(super) fn arrow_height(style: &Style) -> i32 {
    style.px(8)
}

impl Callout {
    fn new(style: &Style, width: i32, height: i32, anchor: i32, above: bool) -> Self {
        let depth = arrow_height(style).min(width / 4).min(height / 3);
        let radius = match style.interface {
            Interface::Classic | Interface::Modern | Interface::Fluent => style.px(9),
            _ => style.frame_diameter() / 2,
        }
        .min(width / 4)
        .min((height - depth) / 2);
        let margin = (radius + depth + style.px(2)).min(width / 2);
        Self {
            width,
            height,
            tip: anchor.clamp(margin, width - margin),
            depth,
            radius,
            above,
        }
    }

    pub(super) fn body(&self) -> Area {
        Area::new(
            0,
            if self.above { 0 } else { self.depth },
            self.width,
            self.height - self.depth,
        )
    }

    pub(super) fn radius(&self) -> f32 {
        self.radius as f32
    }

    // Signed distance to the nearer horizontal edge, including the 45° pointer.
    // Work in coordinates facing into the list from the tip, in either direction.
    pub(super) fn vertical_distance(&self, x: f32, y: f32) -> f32 {
        let height = self.height as f32;
        let from_tip = if self.above { height - y } else { y };
        let dy = from_tip - self.depth as f32;
        let dx = self.depth as f32 - (x - self.tip as f32).abs();
        let diagonal = (dy + dx) * std::f32::consts::FRAC_1_SQRT_2;
        let near = if dx <= 0.0 {
            dy.max(diagonal)
        } else if dy <= dx {
            diagonal
        } else {
            // Inside the base the closest point is the end of the diagonal.
            // Insetting the union this way leaves no stroke across the opening.
            (dx * dx + dy * dy).sqrt()
        };
        near.min(height - from_tip)
    }

    pub(super) fn border(&self, style: &Style) -> u32 {
        match style.interface {
            Interface::WinUI => style.border,
            Interface::Metro | Interface::Developers => style.accent,
            Interface::Rubyer => mix(style.surface, style.accent, 7),
            _ => mix(style.surface, style.accent, 13),
        }
    }

    pub(super) fn paint(&self, canvas: &Canvas, style: &Style) {
        // Give the pointer the same backing as the list. The DIB compositor
        // applies either border color to both in one continuous stroke.
        canvas.fill(Area::new(0, 0, self.width, self.height), style.surface, 0);
    }
}

impl View {
    pub(in crate::panel) fn set_callout(&mut self, rect: RECT, anchor: i32, above: bool) -> bool {
        let shape = Callout::new(
            &self.style,
            rect.right - rect.left,
            rect.bottom - rect.top,
            anchor - rect.left,
            above,
        );
        if self.callout == Some(shape) {
            return false;
        }
        self.callout = Some(shape);
        // A direction change can move the pointer without changing the size.
        self.marquee = None;
        self.resize(shape.width, shape.height);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(view: &mut View, size: SIZE) -> Vec<u32> {
        let mut pixels = vec![0xffff_ffff; (size.cx * size.cy) as usize];
        view.marquee.as_mut().unwrap().compose(&mut pixels, true);
        pixels
    }

    #[test]
    fn square_and_rounded_popups_keep_edge_anchors_outside_the_first_row() {
        let mut cfg =
            Config::from_text("[基础配置]\n文件夹名显示在前=开启\n彩虹外框=开启\n彩虹外框粗细=5");
        for name in ["WinUI 3", "MahApps.Metro", "WPFDevelopers", "Rubyer WPF"] {
            cfg.set("界面风格", name);
            let mut view = View::dropdown(Style::read(&cfg, 144));
            let data = Model::new(
                &cfg,
                vec![("常用".into(), vec![Entry::plain(r"D:\project".into())])],
            );
            view.measure(&data, true);
            let size = view.dropdown_size();
            let rect = Area::new(0, 0, size.cx, size.cy).rect();
            assert!(view.set_callout(rect, -50, false));
            let tip = view.callout.unwrap().tip;
            let y = view.layout.list.y;
            let pixels = render(&mut view, size);
            assert_eq!(pixels[(2 * size.cx + tip) as usize] >> 24, 255);
            assert_eq!(pixels[0], 0);
            assert_eq!(pixels[pixels.len() - 1] != 0, name == "MahApps.Metro");
            assert!(view.hit(POINT { x: tip, y: 2 }) == Hit::Empty);
            assert!(view.hit(POINT { x: size.cx / 2, y }) == Hit::Row(0));
            assert!(
                view.hit(POINT {
                    x: size.cx / 2,
                    y: y + view.layout.row
                }) == Hit::Empty
            );
        }
    }

    #[test]
    fn same_size_flip_moves_the_tip_but_never_the_row_hit_into_the_arrow() {
        let cfg = Config::from_text("[基础配置]");
        let mut view = View::dropdown(Style::read(&cfg, 96));
        view.measure(
            &Model::new(
                &cfg,
                vec![("常用".into(), vec![Entry::plain(r"D:\work".into())])],
            ),
            true,
        );
        let size = view.dropdown_size();
        let rect = RECT {
            left: -480,
            top: 0,
            right: -480 + size.cx,
            bottom: size.cy,
        };
        for (above, x) in [(false, 42), (true, 42), (true, size.cx - 30)] {
            assert!(view.set_callout(rect, rect.left + x, above));
            assert!(!view.set_callout(rect, rect.left + x, above));
            let y = if above { size.cy - 3 } else { 2 };
            let pixels = render(&mut view, size);
            assert_eq!(pixels[(y * size.cx + x) as usize] >> 24, 255);
            assert_eq!(pixels[(y * size.cx + size.cx / 2) as usize], 0);
            assert_eq!(pixels[((size.cy - 1 - y) * size.cx) as usize], 0);
            assert!(view.hit(POINT { x, y }) == Hit::Empty);
            assert!(view.hit(POINT { x, y: size.cy / 2 }) == Hit::Row(0));
        }
    }

    #[test]
    fn arrow_has_a_premultiplied_outline_and_no_line_across_its_base() {
        let cfg = Config::from_text("[基础配置]\n界面风格=MahApps.Metro\n现代UI强调色=#0000ff");
        let style = Style::read(&cfg, 96);
        for above in [false, true] {
            let shape = Callout::new(&style, 64, 40, 32, above);
            let mut mask = marquee::Marquee::new(&style, 64, 40, Some(&shape)).unwrap();
            let mut pixels = vec![0xffff_0000; 64 * 40];
            mask.compose(&mut pixels, true);
            let at = |x: usize, y: usize| pixels[(if above { 39 - y } else { y }) * 64 + x];
            for y in 0..8 {
                let edge = at(32 + y, y);
                assert_eq!(at(31 - y, y), edge);
                assert!((1..255).contains(&(edge >> 24)));
                assert_eq!(edge & 0xff_ffff, edge >> 24);
            }
            let inner = at(32, 1);
            assert_eq!(inner >> 24, 255);
            assert!((1..255).contains(&(inner & 255)));
            assert_eq!(at(32, 8), 0xffff_0000);
            assert_eq!(at(16, 8), 0xff00_00ff);
        }
    }
}
