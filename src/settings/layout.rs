use super::*;
use std::cell::{Cell, RefCell};
use windows_sys::Win32::Foundation::RECT;

const PROP: *const u16 = w!("XYJump.Settings.Layout");

#[derive(Default)]
pub(super) struct Layout {
    page: Cell<Option<Page>>,
    slots: RefCell<Vec<Slot>>,
}

#[derive(Clone, Copy)]
struct Slot {
    hwnd: HWND,
    id: i32,
    rect: [i32; 4],
}

impl Layout {
    // Form keeps this Rc allocation alive and calls detach before dropping it.
    pub(super) unsafe fn attach(&self, hwnd: HWND) {
        SetPropW(hwnd, PROP, std::ptr::from_ref(self).cast_mut().cast());
    }

    pub(super) unsafe fn page(&self, page: Page, permanent: usize) {
        self.slots.borrow_mut().truncate(permanent);
        self.page.set(Some(page));
    }

    pub(super) unsafe fn add(&self, hwnd: HWND, id: i32, mut rect: [i32; 4]) {
        let mut slots = self.slots.borrow_mut();
        if id == widgets::SPIN {
            // UDM_SETBUDDY shrinks the preceding edit. Split its original logical
            // bounds once, never subtract from the already resized native window.
            let buddy = &mut slots.last_mut().unwrap().rect;
            buddy[2] -= rect[2];
            rect = [buddy[0] + buddy[2], buddy[1], rect[2], buddy[3]];
        }
        slots.push(Slot { hwnd, id, rect });
    }
}

pub(super) unsafe fn detach(hwnd: HWND) {
    RemovePropW(hwnd, PROP);
}

struct Space {
    dpi: i32,
    extra_w: i32,
    extra_h: i32,
    inset: i32,
    page: Page,
}

// Each cut absorbs an equal share of the extra space. Edges on the same
// side move together, keeping captions and buttons at their native size.
fn stretch(start: &mut i32, size: &mut i32, pos: i32, len: i32, extra: i32, cuts: &[i32]) {
    let offset = |edge| extra * cuts.partition_point(|&p| p <= edge) as i32 / cuts.len() as i32;
    let shift = offset(pos);
    *start += shift;
    *size += offset(pos + len) - shift;
}

impl Space {
    fn px(&self, n: i32) -> i32 {
        (n * self.dpi + 48) / 96
    }

    fn bounds(
        &self,
        Slot {
            id,
            rect: [x, y, w, h],
            ..
        }: Slot,
    ) -> [i32; 4] {
        let (dx, dy) = (self.extra_w - self.inset, self.extra_h);
        let (mut left, mut top) = (self.px(x), self.px(y));
        let mut width = self.px(x + w) - left;
        let mut height = self.px(y + h) - top;

        if id == SEARCH {
            top += dy;
            width += self.extra_w.min(self.px(160));
        } else if matches!(id, RESET | RESET_ALL | APPLY | UNDO | IDOK | IDCANCEL) {
            left += self.extra_w;
            top += dy;
        } else if LOOKS.contains(&id) {
            let i = id - LOOK;
            left += dx * i / 3;
            width += dx * (i + 1) / 3 - dx * i / 3;
        } else if SWATCHES.contains(&id) {
            let i = id - SWATCH;
            let count = PALETTES.len() as i32 - 1;
            let available = dx - dx / 2;
            left += dx / 2 + i * available / count;
            width += (i + 1) * available / count - i * available / count;
            top += (y - 16) * dy.min(self.px(120)) / 370;
        } else if matches!(id, RESULTS | jump::LIST) {
            width += dx;
            height += dy;
        } else if (jump::ADD..=jump::PICK).contains(&id) {
            let i = id - jump::ADD;
            let count = jump::PICK - jump::ADD + 1;
            left += dx * i / count;
            width += dx * (i + 1) / count - dx * i / count;
            top += dy;
        } else if (GROUP..GROUP + 6).contains(&id) {
            let i = id - GROUP;
            left += dx * i / 6;
            width += dx * (i + 1) / 6 - dx * i / 6;
        } else if x >= 176 {
            // Cuts run through the input areas in pages.rs, not their labels.
            let columns: &[i32] = match (self.page, y) {
                (Page::Favorites | Page::Rules, _) => &[520],
                (Page::About, 120..=166) => &[550],
                (Page::About, 248 | 254) => &[370],
                (Page::Search, 108..=112) => &[500],
                (Page::General, 41 | 74 | 78) => &[287, 435, 600],
                (Page::Jump, 42..=46) => &[320, 520, 680],
                (Page::Appearance, 307 | 311) => &[312, 500, 688],
                (Page::Quick, 12..=16) => &[435],
                (Page::Quick, 317) => &[207, 276, 345, 414, 499, 600, 690],
                (Page::Quick, _) => &[350],
                _ => &[370, 615],
            };
            stretch(&mut left, &mut width, x, w, dx, columns);

            // Split extra height between multiline editors. Notes below an
            // editor follow its lower edge; regular forms get bounded spacing.
            let editors: &[i32] = match self.page {
                Page::Rules => &[100, 250],
                Page::Quick => &[270],
                Page::Favorites | Page::Advanced => &[210],
                Page::Search => &[270],
                _ => &[],
            };
            if self.page == Page::Jump {
                if y > jump::LIST_TOP {
                    top += dy;
                }
            } else if !editors.is_empty() {
                stretch(&mut top, &mut height, y, h, dy, editors);
            } else {
                // Caption controls start four units below the input on their row.
                let row = if h == 22 { y - 4 } else { y };
                top += (row - 16).max(0) * dy.min(self.px(120)) / 370;
            }
        }
        [left, top, width, height]
    }
}

pub(super) unsafe fn resize(hwnd: HWND) {
    let Some(layout) = GetPropW(hwnd, PROP).cast::<Layout>().as_ref() else {
        return;
    };
    let Some(page) = layout.page.get() else {
        return;
    };
    let mut client = RECT::default();
    if GetClientRect(hwnd, &mut client) == 0 || client.right == 0 || client.bottom == 0 {
        return;
    }
    let mut space = Space {
        dpi: GetWindowLongPtrW(hwnd, GWLP_USERDATA) as i32,
        extra_w: 0,
        extra_h: 0,
        inset: super::preview_inset(hwnd),
        page,
    };
    space.extra_w = (client.right - space.px(WIDTH)).max(0);
    space.extra_h = (client.bottom - space.px(HEIGHT)).max(0);

    // Commit the whole page together. Don't keep a RefCell guard across
    // window-position notifications, which can reenter the dialog procedure.
    let count = layout.slots.borrow().len();
    let mut batch = BeginDeferWindowPos(count as i32);
    let left = Preview::left_inset(hwnd);
    for i in 0..count {
        if batch.is_null() {
            return;
        }
        let slot = layout.slots.borrow()[i];
        let [mut x, y, w, h] = space.bounds(slot);
        if !matches!(
            slot.id,
            SEARCH | RESET | RESET_ALL | APPLY | UNDO | IDOK | IDCANCEL
        ) {
            x += left;
        }
        batch = DeferWindowPos(
            batch,
            slot.hwnd,
            null_mut(),
            x,
            y,
            w,
            h,
            SWP_NOACTIVATE | SWP_NOZORDER,
        );
    }
    if !batch.is_null() {
        EndDeferWindowPos(batch);
        if page == Page::Quick && !GetDlgItem(hwnd, quick::LIST).is_null() {
            quick::resize(hwnd, space.dpi);
        }
        if page == Page::Jump {
            let list = GetDlgItem(hwnd, jump::LIST);
            if !list.is_null() {
                jump::resize_columns(list, space.dpi);
            }
        }
        InvalidateRect(hwnd, null(), 1);
    }
}
