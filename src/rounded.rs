//! Rounded fills on an existing GDI surface, including clipped owner-draw DCs.
use std::{cell::RefCell, mem::size_of, ptr::null_mut};
use windows_sys::Win32::{Foundation::RECT, Graphics::Gdi::*};

/// Coverage in 256ths from the pixel center's signed distance, positive inside.
#[inline]
pub fn coverage(distance: f32) -> u32 {
    ((distance + 0.5).clamp(0.0, 1.0) * 256.0).round() as u32
}

// Cache a single circle, not a bitmap the size of each panel or menu row.
thread_local! {
    static CIRCLE: RefCell<Option<Circle>> = const { RefCell::new(None) };
}

struct Circle {
    dc: HDC,
    bitmap: HBITMAP,
    bits: *mut u32,
    stride: usize,
    key: Option<(i32, u32)>,
}

impl Drop for Circle {
    fn drop(&mut self) {
        unsafe {
            DeleteDC(self.dc);
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
        }
    }
}

impl Circle {
    unsafe fn new(side: i32) -> Option<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: side,
                biHeight: -side,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: (side as u32).checked_mul(side as u32)?.checked_mul(4)?,
                ..Default::default()
            },
            ..Default::default()
        };
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return None;
        }
        let mut bits = null_mut();
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        let circle = Self {
            dc,
            bitmap,
            bits: bits.cast(),
            stride: side as usize,
            key: None,
        };
        if bitmap.is_null() || SelectObject(dc, bitmap).is_null() {
            return None;
        }
        Some(circle)
    }

    unsafe fn pixels(&mut self) -> &mut [u32] {
        // Finish any batched reads of the previous circle before reusing it.
        GdiFlush();
        std::slice::from_raw_parts_mut(self.bits, self.stride * self.stride)
    }

    unsafe fn prepare(&mut self, diameter: i32, color: u32) {
        if self.key == Some((diameter, color)) {
            return;
        }
        let stride = self.stride;
        let pixels = self.pixels();
        let n = diameter as usize;
        let radius = diameter as f32 * 0.5;
        for y in 0..n.div_ceil(2) {
            let dy = radius - y as f32 - 0.5;
            for x in 0..n.div_ceil(2) {
                let dx = radius - x as f32 - 0.5;
                let weight = coverage(radius - (dx * dx + dy * dy).sqrt());
                // AlphaBlend takes premultiplied BGRA bytes, not COLORREF.
                let alpha = (weight * 255 + 128) >> 8;
                let channel = |shift: u32| (((color >> shift) & 255) * alpha + 127) / 255;
                let pixel = (alpha << 24) | (channel(0) << 16) | (channel(8) << 8) | channel(16);
                let right = n - 1 - x;
                let bottom = n - 1 - y;
                pixels[y * stride + x] = pixel;
                pixels[y * stride + right] = pixel;
                pixels[bottom * stride + x] = pixel;
                pixels[bottom * stride + right] = pixel;
            }
        }
        self.key = Some((diameter, color));
    }
}

/// Fill a half-open rectangle with a COLORREF. `diameter` is in pixels, not a radius.
///
/// # Safety
/// `dc` must be a valid drawing DC for the calling thread.
pub unsafe fn fill(dc: HDC, rect: RECT, color: u32, diameter: i32) {
    if rect.right <= rect.left || rect.bottom <= rect.top {
        return;
    }
    let width = rect.right.saturating_sub(rect.left);
    let height = rect.bottom.saturating_sub(rect.top);
    let d = diameter.min(width).min(height);
    let brush = GetStockObject(DC_BRUSH);
    let old = SetDCBrushColor(dc, color);
    if d <= 1 {
        FillRect(dc, &rect, brush);
    } else {
        // One blit for a circle, two for a pill, four otherwise. An odd
        // diameter's center line is opaque and belongs to the solid strips.
        let cols = if width == d { 1 } else { 2 };
        let rows = if height == d { 1 } else { 2 };
        let (w, h) = (d / cols, d / rows);
        let blended = CIRCLE.with_borrow_mut(|cache| {
            if cache.as_ref().is_none_or(|c| c.stride < d as usize) {
                *cache = Circle::new(d.max(16));
            }
            let Some(circle) = cache else { return false };
            circle.prepare(d, color);
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            for y in 0..rows {
                for x in 0..cols {
                    if AlphaBlend(
                        dc,
                        rect.left + x * (width - w),
                        rect.top + y * (height - h),
                        w,
                        h,
                        circle.dc,
                        x * (d - w),
                        y * (d - h),
                        w,
                        h,
                        blend,
                    ) == 0
                    {
                        return false;
                    }
                }
            }
            true
        });
        if !blended {
            // Some printer drivers cannot blend per-pixel alpha. Keep the
            // silhouette without attempting to read back the print surface.
            let region = CreateRoundRectRgn(
                rect.left,
                rect.top,
                rect.right.saturating_add(1),
                rect.bottom.saturating_add(1),
                d,
                d,
            );
            if !region.is_null() {
                FillRgn(dc, region, brush);
                DeleteObject(region);
            }
        } else {
            if rows == 2 {
                let middle = RECT {
                    top: rect.top + h,
                    bottom: rect.bottom - h,
                    ..rect
                };
                FillRect(dc, &middle, brush);
            }
            if cols == 2 {
                for y in 0..rows {
                    let top = rect.top + y * (height - h);
                    let strip = RECT {
                        left: rect.left + w,
                        right: rect.right - w,
                        top,
                        bottom: top + h,
                    };
                    FillRect(dc, &strip, brush);
                }
            }
        }
    }
    SetDCBrushColor(dc, old);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blends_into_existing_pixels_and_respects_the_dc_clip() {
        unsafe {
            let mut target = Circle::new(10).unwrap();
            target.pixels().fill(0x0000ff);
            IntersectClipRect(target.dc, 0, 0, 7, 10);
            let rect = RECT {
                left: 1,
                top: 1,
                right: 9,
                bottom: 9,
            };
            fill(target.dc, rect, 0x0000ff, 8); // COLORREF red on a blue DIB
            let pixels = target.pixels();
            let at = |x: usize, y: usize| pixels[y * 10 + x] & 0xffffff;
            assert_eq!(at(1, 1), 0x0000ff);
            assert_eq!(at(4, 4), 0xff0000);
            assert_eq!(at(7, 4), 0x0000ff);
            // Pixel center (2.5, 0.5) is about 0.192 px inside the curve.
            let edge = at(3, 1);
            assert!((edge >> 16).abs_diff(176) <= 1);
            assert_eq!(edge & 0xff00, 0);
            assert!((edge & 255).abs_diff(79) <= 1);
        }
    }

    #[test]
    fn tiny_rails_pills_and_scaled_cards_have_no_seams_or_overdraw() {
        unsafe {
            let mut target = Circle::new(32).unwrap();
            for (w, h, diameter) in [
                (0, 5, 4),
                (1, 7, 6),
                (2, 2, 9),
                (3, 9, 3),
                (9, 5, 9),
                (9, 9, 9),
                (14, 12, 10),
                (19, 15, 13),
                (24, 18, 15),
                (8, 6, -1),
            ] {
                target.pixels().fill(0);
                let rect = RECT {
                    left: 2,
                    top: 1,
                    right: 2 + w,
                    bottom: 1 + h,
                };
                fill(target.dc, rect, 0xffffff, diameter);
                let pixels = target.pixels();
                let r = diameter.min(w).min(h) as f32 * 0.5;
                for y in -1..=h {
                    for x in -1..=w {
                        let expected = if !(0..w).contains(&x) || !(0..h).contains(&y) {
                            0
                        } else if r <= 0.5 {
                            255
                        } else {
                            let dx = (r - x.min(w - 1 - x) as f32 - 0.5).max(0.0);
                            let dy = (r - y.min(h - 1 - y) as f32 - 0.5).max(0.0);
                            ((r + 0.5 - dx.hypot(dy)).clamp(0.0, 1.0) * 255.0).round() as u32
                        };
                        let actual = pixels[((y + 1) * 32 + x + 2) as usize] & 255;
                        assert!(
                            actual.abs_diff(expected) <= 1,
                            "{w}x{h} d={diameter} at {x},{y}: {actual} vs {expected}"
                        );
                    }
                }
            }
        }
    }
}
