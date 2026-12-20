use super::*;

// DrawText centers the font's advance box. The visible pixels can sit
// off-center, particularly for CJK fallback fonts and lower-case Latin text.
#[derive(Clone, Copy, Default)]
pub(super) struct Insets {
    pub top: i32,
    pub bottom: i32,
    left: i32,
    right: i32,
}

impl Insets {
    pub fn center(self, mut r: Area, horizontal: bool) -> Area {
        r.y += (self.bottom - self.top) / 2;
        if horizontal {
            r.x += (self.right - self.left) / 2;
        }
        r
    }
}

// A single top-down DIB is shared by all measurements. Cache only the
// current layout, not a growing map of paths from previous searches.
pub(super) struct Probe {
    canvas: Canvas,
    pixels: *mut u32,
    cache: Vec<Option<Insets>>,
}

impl Probe {
    pub fn new() -> Self {
        Self {
            canvas: Canvas::new(),
            pixels: null_mut(),
            cache: Vec::new(),
        }
    }

    pub fn invalidate(&mut self, keep: usize) {
        self.cache.truncate(keep);
    }

    pub fn measure(&mut self, slot: usize, r: Area, font: HFONT, text: &str, flags: u32) -> Insets {
        if let Some(Some(insets)) = self.cache.get(slot) {
            return *insets;
        }
        if r.w <= 0 || r.h <= 0 || text.is_empty() {
            return Insets::default();
        }
        let c = &mut self.canvas;
        if r.w > c.size.0 || r.h > c.size.1 {
            let (w, h) = (c.size.0.max(r.w), c.size.1.max(r.h));
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut pixels = null_mut();
            let bitmap = unsafe {
                CreateDIBSection(c.dc, &info, DIB_RGB_COLORS, &mut pixels, null_mut(), 0)
            };
            if bitmap.is_null() {
                return Insets::default();
            }
            c.select_bitmap(bitmap, w, h);
            self.pixels = pixels.cast();
        }
        let region = Area::new(0, 0, r.w, r.h);
        c.fill(region, 0, 0);
        unsafe {
            SelectObject(c.dc, font);
        }
        c.label(region, text, 0xffffff, flags);
        // GDI batches writes to a DIB; complete them before reading the bits.
        let stride = c.size.0 as usize;
        let pixels = unsafe {
            GdiFlush();
            std::slice::from_raw_parts(self.pixels, stride * r.h as usize)
        };
        let mut ink = Insets {
            top: r.h,
            bottom: r.h,
            left: r.w,
            right: r.w,
        };
        for (y, row) in pixels.chunks_exact(stride).enumerate() {
            let row = &row[..r.w as usize];
            // Ignore very faint ClearType fringes (all RGB channels < 32).
            let visible = |p: &u32| p & 0xe0e0e0 != 0;
            if let Some(first) = row.iter().position(visible) {
                ink.top = ink.top.min(y as i32);
                ink.bottom = r.h - y as i32 - 1;
                if flags & DT_CENTER != 0 {
                    ink.left = ink.left.min(first as i32);
                    ink.right = ink
                        .right
                        .min(row.iter().rev().position(visible).unwrap() as i32);
                }
            }
        }
        if ink.top == r.h {
            ink = Insets::default();
        }
        if self.cache.len() <= slot {
            self.cache.resize(slot + 1, None);
        }
        self.cache[slot] = Some(ink);
        ink
    }
}
