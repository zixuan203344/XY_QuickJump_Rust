use super::*;

// Coordinates are local to the final, work-area-clamped popup, not the
// ideal position centered on the button. Cache the inset region for painting.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Shape {
    width: i32,
    height: i32,
    tip: i32,
    depth: i32,
    radius: i32,
    above: bool,
}

impl Shape {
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

    fn body(self) -> Area {
        Area::new(
            0,
            if self.above { 0 } else { self.depth },
            self.width,
            self.height - self.depth,
        )
    }

    fn region(self, inset: i32) -> HRGN {
        let body = self.body().inset(inset, inset).rect();
        let diameter = 2 * (self.radius - inset).max(0);
        unsafe {
            // GDI excludes the last row and column of a rounded rectangle.
            let outline = if diameter == 0 {
                CreateRectRgn(body.left, body.top, body.right, body.bottom)
            } else {
                CreateRoundRectRgn(
                    body.left,
                    body.top,
                    body.right + 1,
                    body.bottom + 1,
                    diameter,
                    diameter,
                )
            };
            if outline.is_null() || self.depth <= 2 * inset {
                return outline;
            }
            // Overlap the body by a pixel: there must be no line at the base
            // of the pointer. The inset also narrows both diagonal edges.
            let y = |offset| {
                if self.above {
                    self.height - 1 - offset
                } else {
                    offset
                }
            };
            let apex = y(2 * inset);
            let base = y(self.depth + inset + 1);
            let span = self.depth - inset + 1;
            let points = [
                POINT {
                    x: self.tip - span,
                    y: base,
                },
                POINT {
                    x: self.tip,
                    y: apex,
                },
                POINT {
                    x: self.tip + 1,
                    y: apex,
                },
                POINT {
                    x: self.tip + span + 1,
                    y: base,
                },
            ];
            let arrow = CreatePolygonRgn(points.as_ptr(), points.len() as i32, WINDING);
            if !arrow.is_null() {
                CombineRgn(outline, outline, arrow, RGN_OR);
                DeleteObject(arrow);
            }
            outline
        }
    }
}

pub(super) fn arrow_height(style: &Style) -> i32 {
    style.px(8)
}

pub(super) struct Callout {
    shape: Shape,
    inner: HRGN,
}

impl Drop for Callout {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.inner);
        }
    }
}

impl Callout {
    pub(super) fn region(&self, inset: i32) -> HRGN {
        self.shape.region(inset)
    }

    pub(super) fn body(&self) -> Area {
        self.shape.body()
    }

    pub(super) fn paint(&self, canvas: &Canvas, style: &Style) {
        let s = self.shape;
        // The window region clips the outer color. A single continuous inner
        // fill keeps the arrow and list surface identical, including at the seam.
        canvas.fill(
            Area::new(0, 0, s.width, s.height),
            match style.interface {
                Interface::WinUI => style.border,
                Interface::Metro | Interface::Developers => style.accent,
                Interface::Rubyer => mix(style.surface, style.accent, 7),
                _ => mix(style.surface, style.accent, 13),
            },
            0,
        );
        unsafe {
            SetDCBrushColor(canvas.dc, style.surface);
            FillRgn(canvas.dc, self.inner, GetStockObject(DC_BRUSH));
        }
    }
}

impl View {
    // Return the outer region to the caller: SetWindowRgn can synchronously
    // dispatch window messages and must run outside the RefCell borrow.
    pub(in crate::panel) fn callout_region(
        &mut self,
        rect: RECT,
        anchor: i32,
        above: bool,
    ) -> Option<HRGN> {
        let shape = Shape::new(
            &self.style,
            rect.right - rect.left,
            rect.bottom - rect.top,
            anchor - rect.left,
            above,
        );
        if self.callout.as_ref().is_some_and(|c| c.shape == shape) {
            return None;
        }
        let outer = shape.region(0);
        if outer.is_null() {
            return None;
        }
        let inner = shape.region(self.style.px(1).max(1));
        if inner.is_null() {
            unsafe {
                DeleteObject(outer);
            }
            return None;
        }
        self.callout = Some(Callout { shape, inner });
        // A direction change can move the pointer without changing the size.
        self.marquee = None;
        self.resize(shape.width, shape.height);
        Some(outer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            let region = view.callout_region(rect, -50, false).unwrap();
            let tip = view.callout.as_ref().unwrap().shape.tip;
            let y = view.layout.list.y;
            unsafe {
                assert_ne!(PtInRegion(region, tip, 2), 0);
                assert_eq!(
                    PtInRegion(region, 0, size.cy - 1) != 0,
                    name == "MahApps.Metro"
                );
                DeleteObject(region);
            }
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
            let outer = view.callout_region(rect, rect.left + x, above).unwrap();
            let y = if above { size.cy - 3 } else { 2 };
            unsafe {
                assert_ne!(PtInRegion(outer, x, y), 0);
                assert_eq!(PtInRegion(outer, size.cx / 2, y), 0);
                assert_eq!(PtInRegion(outer, 0, size.cy - 1 - y), 0);
                DeleteObject(outer);
            }
            assert!(view.hit(POINT { x, y }) == Hit::Empty);
            assert!(view.hit(POINT { x, y: size.cy / 2 }) == Hit::Row(0));
        }
    }
}
