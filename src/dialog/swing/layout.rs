//! Swing paints lightweight components into a single HWND. Sample only the
//! toolbar and lower control strip, never save or include pixels in a report.
use super::*;
use std::ptr::null_mut;
use windows_sys::Win32::Graphics::Gdi::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Edge {
    x: usize,
    end: usize,
    y: usize,
}

impl Edge {
    fn aligned(self, other: Self) -> bool {
        self.x.abs_diff(other.x) <= 5 && self.end.abs_diff(other.end) <= 5
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Field {
    top: Edge,
    bottom: usize,
}

impl Field {
    fn height(self) -> usize {
        self.bottom - self.top.y
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Layout {
    filename: Field,
    filter: Field,
}

fn fields(edges: &[Edge], w: usize) -> Option<Layout> {
    let right = w - 28;
    let input = |e: Edge| e.x >= 28 && e.x < w / 2 && e.end >= right;
    let field = |top: Edge| {
        edges
            .iter()
            .find(|e| top.aligned(**e) && (14..=55).contains(&e.y.saturating_sub(top.y)))
            .map(|e| Field { top, bottom: e.y })
    };
    for &top in edges.iter().filter(|e| input(**e)) {
        // The enclosing file view is wider than either labelled field.
        if !edges
            .iter()
            .any(|e| e.x <= 28 && e.end >= right && (4..=32).contains(&top.y.saturating_sub(e.y)))
        {
            continue;
        }
        let Some(filename) = field(top) else { continue };
        let Some(filter) = edges
            .iter()
            .copied()
            .find(|e| {
                input(*e)
                    && top.aligned(*e)
                    && (3..=18).contains(&e.y.saturating_sub(filename.bottom))
            })
            .and_then(field)
        else {
            continue;
        };
        // Require the Open/Cancel button pair below the filter as well. We
        // never click these buttons or depend on their localized captions.
        if edges.windows(2).any(|pair| {
            let (a, b) = (pair[0], pair[1]);
            a.y == b.y
                && a.y > filter.bottom + 4
                && b.end >= right
                && a.x > w / 3
                && (2..=32).contains(&b.x.saturating_sub(a.end))
                && (a.end - a.x).abs_diff(b.end - b.x) <= 8
        }) {
            return Some(Layout { filename, filter });
        }
    }
    None
}

// Keep only an opaque signature and extents of the glyphs. A blinking
// insertion caret must not look like an edit, or like a nonempty filename.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Ink {
    signature: u64,
    tail: [u64; 3],
    span: usize,
    pub(super) caret: bool,
}
impl Ink {
    pub(super) fn blank(self) -> bool {
        self.span == 0
    }
    pub(super) fn marker(self) -> bool {
        (2..=24).contains(&self.span)
    }
    pub(super) fn same(self, other: Self) -> bool {
        self.signature == other.signature && self.span == other.span
    }
    pub(super) fn ends_in(self, marker: Self) -> bool {
        self.span > marker.span + 6 && self.tail == marker.tail && marker.tail[0] != 0
    }
}

pub(super) struct View {
    dc: HDC,
    bitmap: HBITMAP,
    pixels: *mut u32,
    width: usize,
    height: usize,
    top: usize,
    bottom: usize,
}
impl Drop for View {
    fn drop(&mut self) {
        unsafe {
            DeleteDC(self.dc);
            DeleteObject(self.bitmap);
        }
    }
}

fn size(hwnd: HWND) -> Option<(usize, usize)> {
    let mut rect = RECT::default();
    if unsafe { GetClientRect(hwnd, &mut rect) } == 0
        || !(310..=16384).contains(&rect.right)
        || rect.bottom < 180
    {
        return None;
    }
    Some((rect.right as usize, rect.bottom as usize))
}

impl View {
    pub(super) fn new(target: Target) -> Option<Self> {
        let (width, height) = size(target.hwnd)?;
        let top = 80.min(height / 3);
        let bottom = 200.min(height - top);
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return None;
            }
            let mut info = BITMAPINFO::default();
            info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = width as i32;
            info.bmiHeader.biHeight = -((top + bottom) as i32);
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            let mut view = Self {
                dc,
                bitmap,
                pixels: bits.cast(),
                width,
                height,
                top,
                bottom,
            };
            if bitmap.is_null() || bits.is_null() || SelectObject(dc, bitmap).is_null() {
                return None;
            }
            view.capture(target, true).then_some(view)
        }
    }

    pub(super) fn capture(&mut self, target: Target, toolbar: bool) -> bool {
        let hwnd = target.hwnd;
        if !target.owns(hwnd) || size(hwnd) != Some((self.width, self.height)) {
            return false;
        }
        unsafe {
            let source = GetDC(hwnd);
            if source.is_null() {
                return false;
            }
            let ok = (!toolbar
                || BitBlt(
                    self.dc,
                    0,
                    0,
                    self.width as i32,
                    self.top as i32,
                    source,
                    0,
                    0,
                    SRCCOPY,
                ) != 0)
                && BitBlt(
                    self.dc,
                    0,
                    self.top as i32,
                    self.width as i32,
                    self.bottom as i32,
                    source,
                    0,
                    (self.height - self.bottom) as i32,
                    SRCCOPY,
                ) != 0;
            ReleaseDC(hwnd, source);
            GdiFlush();
            ok
        }
    }

    fn row(&self, y: usize) -> &[u32] {
        // All coordinates originate in the two strips of this top-down DIB.
        unsafe { std::slice::from_raw_parts(self.pixels.add(y * self.width), self.width) }
    }

    fn edges(&self, rows: std::ops::Range<usize>) -> Vec<Edge> {
        let mut edges = Vec::new();
        for y in rows {
            let row = self.row(y);
            let mut x = 0;
            while x < row.len() {
                let color = row[x];
                let mut end = x + 1;
                while end < row.len() && row[end] == color {
                    end += 1;
                }
                if end - x >= 22 && end < self.width && x > 0 && line_color(color) {
                    edges.push(Edge { x, end, y });
                }
                x = end;
            }
        }
        edges
    }

    pub(super) fn layout(&self) -> Option<Layout> {
        let edges = self.edges(0..self.top);
        let w = self.width;
        let location = edges.iter().any(|e| {
            e.x >= 12
                && e.x < w / 2
                && e.end > e.x + 55
                && e.end + 90 < w
                && edges
                    .iter()
                    .any(|b| e.aligned(*b) && (15..=55).contains(&b.y.saturating_sub(e.y)))
        });
        let views = edges.iter().any(|e| {
            e.end >= w - 28
                && (34..=120).contains(&(e.end - e.x))
                && edges
                    .iter()
                    .any(|b| e.aligned(*b) && (15..=55).contains(&b.y.saturating_sub(e.y)))
        });
        if !location || !views {
            return None;
        }
        fields(&self.edges(self.top..self.top + self.bottom), w)
    }

    fn ink(&self, field: Field, combo: bool) -> Ink {
        let top = field.top;
        let edge = self.row(top.y)[top.x];
        let middle = self.row(top.y + field.height() / 2);
        let left = (top.x - 6..=top.x + 3)
            .find(|&x| middle[x] == edge)
            .unwrap_or(top.x)
            + 1;
        // Long paths scroll the last glyph and caret right up against the
        // vertical border. Rounded themes end the top edge a few pixels early.
        let right = if combo {
            top.end.saturating_sub(field.height() + 6)
        } else {
            (top.end.saturating_sub(3)..(top.end + 7).min(middle.len()))
                .rev()
                .find(|&x| middle[x] == edge)
                .unwrap_or(top.end)
        };
        let rows = top.y + 2..field.bottom - 1;
        let mut ink = Ink::default();
        let mut columns = 0;
        for x in (left..right).rev() {
            let mut mask = 0u64;
            for y in rows.clone() {
                if line_color(self.row(y)[x]) {
                    mask |= 1 << (y - rows.start);
                }
            }
            if mask == 0 {
                continue;
            }
            if !combo
                && columns == 0
                && !ink.caret
                && mask.count_ones() as usize * 5 >= rows.len() * 4
            {
                ink.caret = true;
                continue;
            }
            if columns < ink.tail.len() {
                ink.tail[columns] = mask;
            }
            columns += 1;
            ink.span = ink.span.max(x - left + 1);
            ink.signature = ink.signature.rotate_left(7) ^ (mask << 9) ^ (x - left) as u64;
        }
        ink
    }

    pub(super) fn read(&self, layout: Layout) -> (Ink, Ink) {
        (
            self.ink(layout.filename, false),
            self.ink(layout.filter, true),
        )
    }
}

fn line_color(pixel: u32) -> bool {
    let [b, g, r, _] = pixel.to_le_bytes();
    // Include the blue focus outline used by custom Metal themes.
    r.min(g).min(b) < 204
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swing_open_requires_both_input_rows_a_file_view_and_paired_buttons() {
        // Client-coordinate edges measured on a customized 500x326 JRE 7
        // chooser. A generic dialog with two text inputs is insufficient.
        let rows = [
            (14, 488, 218),
            (79, 487, 231),
            (79, 487, 250),
            (79, 487, 256),
            (79, 487, 277),
            (368, 420, 295),
            (433, 485, 295),
        ]
        .map(|(x, end, y)| Edge { x, end, y });
        let matched = fields(&rows, 500).unwrap();
        assert_eq!(matched.filename.height(), 19);
        assert_eq!(matched.filter.height(), 21);
        assert!(fields(&rows[1..], 500).is_none());
        assert!(fields(&rows[..6], 500).is_none());
        let mut unrelated = rows;
        unrelated[3].x = 150;
        assert!(fields(&unrelated, 500).is_none());
    }
}
