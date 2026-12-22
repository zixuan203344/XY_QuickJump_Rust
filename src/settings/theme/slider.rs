use super::*;
use std::cell::RefCell;

// Reuse the same top-down DIB pixels for the three buttons on this UI thread.
thread_local! {
    static PIXELS: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
}

fn blend(a: u32, b: u32, weight: u32) -> u32 {
    let channel = |mask: u32| (((a & mask) * (256 - weight) + (b & mask) * weight) >> 8) & mask;
    channel(0x00ff00ff) | channel(0x0000ff00)
}

// Signed distance to the edge in physical pixels, sampled at pixel centers.
fn coverage(distance: f32) -> u32 {
    ((distance + 0.5).clamp(0.0, 1.0) * 256.0).round() as u32
}

fn frame(pixels: &mut [u32], w: usize, radius: usize, bg: u32, edge: u32) {
    let h = pixels.len() / w;
    let radius = radius.min(w / 2).min(h / 2);
    for (y, row) in pixels.chunks_exact_mut(w).enumerate() {
        let inset = y.min(h - 1 - y);
        row.fill(if inset == 0 { edge } else { bg });
        row[0] = edge;
        row[w - 1] = edge;
        if inset < radius {
            let dy = (radius - inset) as f32 - 0.5;
            for x in 0..radius {
                let dx = (radius - x) as f32 - 0.5;
                let d = radius as f32 - (dx * dx + dy * dy).sqrt();
                let color = blend(blend(WHITE, edge, coverage(d)), bg, coverage(d - 1.0));
                row[x] = color;
                row[w - 1 - x] = color;
            }
        }
    }
}

fn track(
    rows: &mut [u32],
    stride: usize,
    rect: RECT,
    thumb_radius: f32,
    position: u32,
    color: u32,
) {
    let radius = (rect.bottom - rect.top) as f32 * 0.5;
    let travel = (rect.right - rect.left) as f32 - 2.0 * radius;
    let center = travel * (position as f32 / 256.0);
    for y in rect.top..rect.bottom {
        let dy = (y - rect.top) as f32 + 0.5 - radius;
        let start = y as usize * stride + rect.left as usize;
        for (i, pixel) in rows[start..start + (rect.right - rect.left) as usize]
            .iter_mut()
            .enumerate()
        {
            let x = i as f32 + 0.5 - radius;
            let dx = x - x.clamp(0.0, travel);
            let edge = radius - (dx * dx + dy * dy).sqrt();
            let dx = x - center;
            let thumb = thumb_radius - (dx * dx + dy * dy).sqrt();
            *pixel = blend(blend(*pixel, color, coverage(edge)), WHITE, coverage(thumb));
        }
    }
}

pub(super) unsafe fn draw(hwnd: HWND, draw: &NMCUSTOMDRAW, accent: u32) -> isize {
    let child = draw.hdr.hwndFrom;
    let dc = draw.hdc;
    let state = draw.uItemState;
    let pos = GetWindowLongPtrW(child, GWLP_USERDATA).clamp(0, 256) as u32;
    let disabled = state & CDIS_DISABLED != 0;
    let pressed = state & CDIS_SELECTED != 0;
    let hot = state & CDIS_HOT != 0;
    let focused = state & CDIS_FOCUS != 0
        && SendMessageW(child, WM_QUERYUISTATE, 0, 0) & UISF_HIDEFOCUS as isize == 0;
    let px = |n| px(hwnd, n);
    let (w, h) = (draw.rc.right - draw.rc.left, draw.rc.bottom - draw.rc.top);
    let (tw, th, gap) = (px(36), px(20), px(8));
    if w < tw + gap || h < th || th < 2 {
        return 0;
    }
    let bg = if disabled {
        WHITE
    } else {
        blend(
            WHITE,
            accent,
            if pressed {
                48
            } else if hot {
                16 + pos / 12
            } else {
                pos / 9
            },
        )
    };
    let border = if focused {
        accent
    } else if hot || pressed {
        palette::mix(WHITE, accent, 6)
    } else {
        blend(LINE, accent, pos / 5)
    };
    let ink = if disabled {
        MUTED
    } else {
        blend(TEXT, accent, pos)
    };
    let mut rail = blend(rgb(0x94a3b8), accent, pos);
    if disabled {
        rail = palette::mix(rail, WHITE, 8);
    } else if hot || pressed {
        rail = palette::mix(rail, 0, if pressed { 3 } else { 1 });
    }

    let saved = SaveDC(dc);
    let mut label = [0u16; 32];
    let len = GetWindowTextW(child, label.as_mut_ptr(), label.len() as i32);
    SelectObject(dc, SendMessageW(child, WM_GETFONT, 0, 0) as _);
    let mut size = SIZE::default();
    GetTextExtentPoint32W(dc, label.as_ptr(), len, &mut size);
    let x = ((w - tw - gap - size.cx) / 2).max(0);
    let y = (h - th) / 2;
    let rect = RECT {
        left: x,
        top: y,
        right: x + tw,
        bottom: y + th,
    };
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
    PIXELS.with_borrow_mut(|pixels| {
        pixels.resize(w as usize * h as usize, 0);
        // COLORREF and 32-bit BI_RGB use opposite channel order.
        frame(pixels, w as usize, px(7) as usize, rgb(bg), rgb(border));
        let radius = th as f32 * if pressed { 0.385 } else { 0.35 };
        track(pixels, w as usize, rect, radius, pos, rgb(rail));
        SetDIBitsToDevice(
            dc,
            draw.rc.left,
            draw.rc.top,
            w as u32,
            h as u32,
            0,
            0,
            0,
            h as u32,
            pixels.as_ptr().cast(),
            &info,
            DIB_RGB_COLORS,
        );
    });
    let mut caption = RECT {
        left: draw.rc.left + x + tw + gap,
        ..draw.rc
    };
    SetTextColor(dc, ink);
    SetBkMode(dc, TRANSPARENT as i32);
    DrawTextW(
        dc,
        label.as_ptr(),
        len,
        &mut caption,
        DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
    );
    RestoreDC(dc, saved);
    SetWindowLongPtrW(hwnd, 0, CDRF_SKIPDEFAULT as isize);
    1
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn thumb_is_round_with_soft_edges_and_mirrored_endpoints_at_fractional_scales() {
        for (w, h) in [(36, 20), (45, 25), (54, 30), (63, 35), (72, 40)] {
            let rect = RECT {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            };
            let render = |pos| {
                let mut pixels = vec![WHITE; (w * h) as usize];
                track(&mut pixels, w as usize, rect, h as f32 * 0.35, pos, 0);
                pixels
            };
            let a = render(0);
            let b = render(256);
            let at = |x: i32, y: i32| a[(y * w + x) as usize];
            for y in 0..h {
                for x in 0..w {
                    assert_eq!(at(x, y), b[(y * w + w - 1 - x) as usize]);
                }
                // Compare the thumb, not the capsule that extends to the right.
                for x in 0..h {
                    if (2 * x + 1 - h).pow(2) + (2 * y + 1 - h).pow(2) <= (h - 2).pow(2) {
                        assert_eq!(at(x, y), at(y, x));
                    }
                }
            }
            assert_eq!(at(h / 2, h / 2), WHITE);
            assert_eq!(at(w - h / 2, h / 2), 0);
            assert!((0..h / 2).any(|x| matches!(at(x, h / 2), 1..=0xfffffe)));
            assert!(a.iter().any(|&c| c != 0 && c != WHITE));
        }
    }
}
