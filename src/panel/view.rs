mod ink;

use super::*;
use crate::palette::{self, mix};
use model::title;

fn color(text: &str, fallback: u32) -> u32 {
    palette::colorref(text).unwrap_or(fallback)
}

#[derive(PartialEq, Eq)]
pub(super) struct Style {
    pub modern: bool,
    pub caption: bool,
    pub dark: bool,
    pub alpha: u8,
    pub fg: u32,
    pub surface: u32,
    pub dpi: u32,
    bg: u32,
    accent: u32,
    subtle: u32,
    border: u32,
    hover: u32,
    selection: u32,
    face: String,
    points: i32,
    line: i32,
    names: bool,
    max_name: i32,
}

impl Style {
    pub fn read(cfg: &Config, dpi: u32) -> Self {
        let dark = palette::dark(cfg.get("深浅主题切换", "跟随系统"));
        let modern = cfg.get("界面风格", "现代") != "经典";
        let scheme = palette::selected(cfg);
        let tones = scheme.colors(dark, modern);
        let bg = color(cfg.get("窗口背景颜色", ""), tones.background);
        let fg = color(cfg.get("窗口字体颜色", ""), tones.text);
        let accent = if modern {
            color(cfg.get("现代UI强调色", ""), tones.accent)
        } else if scheme.name == palette::DEFAULT {
            unsafe { GetSysColor(COLOR_HIGHLIGHT) }
        } else {
            tones.accent
        };
        let surface = if modern { tones.surface } else { bg };
        let alpha = if modern {
            match cfg.num("现代UI透明度", 255) {
                a @ 200..=254 => a as u8,
                _ => 255,
            }
        } else {
            cfg.num("窗口透明度", 245).clamp(0, 255) as u8
        };
        Self {
            modern,
            dark,
            alpha,
            fg,
            bg,
            accent,
            surface,
            dpi,
            caption: !cfg.on("隐藏标题栏", false),
            subtle: mix(surface, fg, 10),
            border: mix(surface, fg, 3),
            hover: mix(surface, accent, 2),
            selection: if modern {
                mix(surface, accent, 3)
            } else {
                accent
            },
            face: cfg.get("窗口字体名称", scheme.font).to_owned(),
            points: cfg.num("窗口字体大小", scheme.points).clamp(6, 36),
            line: cfg.num("窗口文本行距", 20).clamp(1, 200),
            names: cfg.on("文件夹名显示在前", false),
            max_name: cfg.num("名称列最大宽度", 200).clamp(1, 4096),
        }
    }

    pub fn px(&self, n: i32) -> i32 {
        (n * self.dpi as i32 + 48) / 96
    }

    pub fn flags(&self) -> u32 {
        let frame = if self.modern {
            0
        } else if self.caption {
            WS_THICKFRAME | WS_CAPTION | WS_SYSMENU
        } else {
            WS_THICKFRAME
        };
        WS_POPUP | WS_CLIPCHILDREN | frame
    }
}

#[derive(Default, Clone, Copy)]
pub(super) struct Area {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Area {
    fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    fn rect(self) -> RECT {
        RECT {
            left: self.x,
            top: self.y,
            right: self.x + self.w,
            bottom: self.y + self.h,
        }
    }
    fn contains(self, p: POINT) -> bool {
        p.x >= self.x && p.x < self.x + self.w && p.y >= self.y && p.y < self.y + self.h
    }
    fn inset(self, x: i32, y: i32) -> Self {
        Self::new(self.x + x, self.y + y, self.w - x * 2, self.h - y * 2)
    }
    fn centered(self, height: i32) -> Self {
        Self {
            y: self.y + (self.h - height) / 2,
            h: height,
            ..self
        }
    }

    fn stacked(self, title: i32, line: i32, gap: i32) -> (Self, Self) {
        let block = self.centered(title + gap + line);
        (
            Self { h: title, ..block },
            Self {
                y: block.y + title + gap,
                h: line,
                ..block
            },
        )
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Hit {
    #[default]
    Empty,
    Header,
    Close,
    More,
    Clear,
    Edit,
    Button(usize),
    Arrow(i32),
    Row(usize),
    Scroll(bool),
}

struct Font(HFONT);
impl Font {
    fn new(style: &Style, weight: u32) -> Self {
        unsafe {
            Self(CreateFontW(
                -((style.points * style.dpi as i32 + 36) / 72),
                0,
                0,
                0,
                weight as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                OUT_DEFAULT_PRECIS as u32,
                CLIP_DEFAULT_PRECIS as u32,
                CLEARTYPE_QUALITY as u32,
                DEFAULT_PITCH as u32,
                wide(&style.face).as_ptr(),
            ))
        }
    }
}
impl Drop for Font {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.0);
        }
    }
}

// The memory DC retains the bitmap between frames. Select the original bitmap back
// before deleting it, and keep only one temporary UTF-16 buffer for all visible text.
struct Canvas {
    dc: HDC,
    original: HGDIOBJ,
    size: (i32, i32),
    text: Vec<u16>,
}

impl Canvas {
    fn new() -> Self {
        let dc = unsafe { CreateCompatibleDC(null_mut()) };
        unsafe {
            SetBkMode(dc, TRANSPARENT as i32);
            SelectObject(dc, GetStockObject(DC_BRUSH));
            SelectObject(dc, GetStockObject(NULL_PEN));
        }
        Self {
            dc,
            original: null_mut(),
            size: (0, 0),
            text: Vec::new(),
        }
    }

    fn prepare(&mut self, dest: HDC, w: i32, h: i32) -> bool {
        if w <= 0 || h <= 0 {
            return false;
        }
        if self.size != (w, h) {
            unsafe {
                let bitmap = CreateCompatibleBitmap(dest, w, h);
                if bitmap.is_null() {
                    return false;
                }
                self.select_bitmap(bitmap, w, h);
            }
        }
        true
    }

    fn select_bitmap(&mut self, bitmap: HBITMAP, w: i32, h: i32) {
        unsafe {
            let old = SelectObject(self.dc, bitmap);
            if self.original.is_null() {
                self.original = old;
            } else {
                DeleteObject(old);
            }
        }
        self.size = (w, h);
    }

    fn width(&mut self, text: &str) -> i32 {
        self.text.clear();
        self.text.extend(text.encode_utf16());
        let mut sz = SIZE::default();
        unsafe {
            GetTextExtentPoint32W(self.dc, self.text.as_ptr(), self.text.len() as i32, &mut sz);
        }
        sz.cx
    }

    fn label(&mut self, rect: Area, text: &str, color: u32, flags: u32) {
        if rect.w <= 0 || rect.h <= 0 || text.is_empty() {
            return;
        }
        self.text.clear();
        self.text.extend(text.encode_utf16());
        unsafe {
            SetTextColor(self.dc, color);
            DrawTextW(
                self.dc,
                self.text.as_ptr(),
                self.text.len() as i32,
                &mut rect.rect(),
                DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | flags,
            );
        }
    }

    fn fill(&self, rect: Area, color: u32, radius: i32) {
        if rect.w <= 0 || rect.h <= 0 {
            return;
        }
        unsafe {
            SetDCBrushColor(self.dc, color);
            if radius == 0 {
                FillRect(self.dc, &rect.rect(), GetStockObject(DC_BRUSH));
            } else {
                RoundRect(
                    self.dc,
                    rect.x,
                    rect.y,
                    rect.x + rect.w,
                    rect.y + rect.h,
                    radius * 2,
                    radius * 2,
                );
            }
        }
    }

    fn clip(&self, r: Area) {
        unsafe {
            SaveDC(self.dc);
            IntersectClipRect(self.dc, r.x, r.y, r.x + r.w, r.y + r.h);
        }
    }
    fn restore(&self) {
        unsafe {
            RestoreDC(self.dc, -1);
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            if !self.original.is_null() {
                DeleteObject(SelectObject(self.dc, self.original));
            }
            DeleteDC(self.dc);
        }
    }
}

#[derive(Clone, Copy)]
struct Bar {
    track: Area,
    thumb: Area,
    travel: i32,
    range: i32,
}

impl Bar {
    fn new(track: Area, horizontal: bool, page: i32, range: i32, offset: i32, min: i32) -> Self {
        let length = if horizontal { track.w } else { track.h };
        let size = ((length as i64 * page as i64 / (page + range) as i64) as i32)
            .max(min)
            .min(length);
        let travel = length - size;
        let start = (travel as i64 * offset as i64 / range as i64) as i32;
        let thumb = if horizontal {
            Area {
                x: track.x + start,
                w: size,
                ..track
            }
        } else {
            Area {
                y: track.y + start,
                h: size,
                ..track
            }
        };
        Self {
            track,
            thumb,
            travel,
            range,
        }
    }
}

#[derive(Default)]
struct Layout {
    screen: Area,
    header: Area,
    more: Area,
    close: Area,
    tabs: Area,
    tab_range: i32,
    arrows: [Area; 2],
    search: Area,
    clear: Area,
    edit: Area,
    list: Area,
    foot: Area,
    row: i32,
    page: i32,
    bars: [Option<Bar>; 2],
}

impl Layout {
    // Button rectangles stay relative to the strip, so painting and hit testing
    // use exactly the same coordinates after wrapping or scrolling.
    fn arrange_tabs(&mut self, buttons: &mut [Area], gap: i32, arrow: i32, wrap: bool) {
        let mut x = 0;
        let mut y = 0;
        let mut end = 0;
        for button in buttons {
            if wrap && x > 0 && x + button.w > self.tabs.w {
                x = 0;
                y += button.h + gap;
            }
            button.x = x;
            button.y = y;
            end = x + button.w;
            x = end + gap;
            self.tabs.h = y + button.h;
        }
        if !wrap && end > self.tabs.w {
            self.arrows = [
                Area {
                    w: arrow,
                    ..self.tabs
                },
                Area {
                    x: self.tabs.x + self.tabs.w - arrow,
                    w: arrow,
                    ..self.tabs
                },
            ];
            self.tabs = self.tabs.inset(arrow, 0);
            self.tab_range = end - self.tabs.w;
        }
    }

    fn button(&self, item: Area, offset: i32) -> Area {
        Area {
            x: self.tabs.x + item.x - offset,
            y: self.tabs.y + item.y,
            ..item
        }
    }
}

pub(super) struct View {
    pub style: Style,
    canvas: Canvas,
    ink: ink::Probe,
    mark: crate::icon::Icon,
    body: Font,
    bold: Font,
    line: i32,
    bold_line: i32,
    layout: Layout,
    tabs: Vec<Area>,
    wrap_tabs: bool,
    tab_offset: i32,
    column: i32,
    extent: i32,
    count: i32,
    top: i32,
    left: i32,
    pub hover: Hit,
    pub drag: Option<(bool, i32)>,
    pub wheel: i32,
}

impl View {
    pub fn new(style: Style) -> Self {
        let canvas = Canvas::new();
        let body = Font::new(&style, FW_NORMAL);
        let bold = Font::new(&style, FW_BOLD);
        let mut metrics = TEXTMETRICW::default();
        let bold_line;
        unsafe {
            SelectObject(canvas.dc, bold.0);
            GetTextMetricsW(canvas.dc, &mut metrics);
            bold_line = metrics.tmHeight.max(1);
            SelectObject(canvas.dc, body.0);
            GetTextMetricsW(canvas.dc, &mut metrics);
        }
        Self {
            mark: crate::icon::Icon::load(style.px(24)),
            style,
            canvas,
            ink: ink::Probe::new(),
            body,
            bold,
            line: metrics.tmHeight.max(1),
            bold_line,
            layout: Layout::default(),
            tabs: Vec::new(),
            wrap_tabs: false,
            tab_offset: 0,
            column: 0,
            extent: 0,
            count: 0,
            top: 0,
            left: 0,
            hover: Hit::Empty,
            drag: None,
            wheel: 0,
        }
    }

    pub fn font(&self) -> HFONT {
        self.body.0
    }
    pub fn page(&self) -> i32 {
        self.layout.page.max(1)
    }
    pub fn edit(&self) -> Area {
        self.layout.edit
    }
    pub fn minimum(&self) -> (i32, i32) {
        let s = &self.style;
        let lines = if s.modern {
            4 + s.caption as i32 + s.names as i32
        } else {
            3
        };
        let height = (self.line * lines + s.px(92)).max(s.px(160));
        (s.px(220), height.max(self.wrapped_minimum()))
    }

    fn wrapped_minimum(&self) -> i32 {
        let l = &self.layout;
        if l.tabs.h <= self.line + self.style.px(9) {
            return 0;
        }
        // Keep at least one selectable path below the search box.
        let bar = if self.style.modern {
            0
        } else {
            self.style.px(13)
        };
        l.list.y + l.row + l.foot.h + bar
    }

    pub fn measure(&mut self, data: &Model, reset: bool) {
        if reset {
            self.top = 0;
            self.left = 0;
        }
        self.count = data.len() as i32;
        self.hover = Hit::Empty;
        let s = &self.style;
        self.tabs.clear();
        self.wrap_tabs = data.cfg.get("分组按钮布局", "单行模式") == "多行模式";
        for b in &data.buttons {
            let w = (self.canvas.width(&b.text) + s.px(14)).clamp(s.px(32), s.px(144));
            self.tabs.push(Area::new(0, 0, w, self.line + s.px(9)));
        }
        self.column = 0;
        self.extent = 0;
        if !s.modern {
            for i in 0..data.len() {
                if let Some(entry) = data.get(i) {
                    if s.names {
                        self.column = self.column.max(self.canvas.width(title(entry)) + s.px(12));
                    }
                    self.extent = self.extent.max(self.canvas.width(&entry.path) + s.px(12));
                }
            }
            self.column = self.column.min(s.px(s.max_name));
            self.extent += self.column;
        }
        self.resize(self.layout.screen.w, self.layout.screen.h);
        if reset {
            if let Some(tab) = data
                .buttons
                .iter()
                .position(|b| b.command == Command::Group(data.active))
            {
                self.reveal_tab(tab);
            }
        }
    }

    pub fn resize(&mut self, w: i32, h: i32) {
        self.ink.invalidate(0);
        let s = &self.style;
        let px = |n| s.px(n);
        let pad = px(if s.modern { 10 } else { 3 });
        let head = if s.modern && s.caption {
            self.line + px(20)
        } else {
            0
        };
        let top = if head == 0 { pad } else { head };
        let mut l = Layout {
            screen: Area::new(0, 0, w, h),
            header: Area::new(0, 0, w, head),
            ..Default::default()
        };
        if head > 0 {
            l.close = Area::new(w - pad - px(26), (head - px(26)) / 2, px(26), px(26));
            l.more = Area {
                x: l.close.x - px(30),
                ..l.close
            };
        }
        l.tabs = Area::new(pad, top, (w - 2 * pad).max(1), 0);
        l.arrange_tabs(
            &mut self.tabs,
            px(if s.modern { 3 } else { 1 }),
            px(21),
            self.wrap_tabs,
        );
        self.tab_offset = self.tab_offset.clamp(0, l.tab_range);
        let gap = if l.tabs.h == 0 {
            0
        } else {
            px(if s.modern { 7 } else { 3 })
        };
        l.search = Area::new(
            pad,
            top + l.tabs.h + gap,
            w - 2 * pad,
            self.line + px(if s.modern { 14 } else { 8 }),
        );
        l.clear = Area::new(w - pad - px(26), l.search.y, px(26), l.search.h);
        l.edit = Area::new(
            pad + px(7),
            l.search.y + (l.search.h - self.line) / 2 - 1,
            (l.search.w - px(34)).max(1),
            self.line + 2,
        );
        let y = l.search.y + l.search.h + px(if s.modern { 7 } else { 3 });
        let foot = self.line + px(9);
        l.foot = Area::new(0, h - foot, w, foot);
        l.list = Area::new(pad, y, (w - pad * 2).max(1), (h - foot - y).max(1));
        l.row = if s.modern {
            let content = if s.names {
                self.line + self.bold_line + px(1)
            } else {
                self.line
            };
            content.max(px(12)) + px((6 + (s.line - 20) / 2).clamp(3, 16))
        } else {
            px(s.line).max(self.line + 2)
        };
        let bar = px(if s.modern { 9 } else { 13 });
        let overflow = self.count > l.list.h / l.row;
        if self.extent > l.list.w - if overflow { bar } else { 0 } {
            l.list.h = (l.list.h - bar).max(1);
        }
        l.page = (l.list.h / l.row).max(1);
        if self.count > l.page {
            l.list.w = (l.list.w - bar).max(1);
        }
        self.layout = l;
        self.scroll(0, 0);
    }

    pub(super) fn reveal_tab(&mut self, tab: usize) {
        if self.layout.tab_range > 0 {
            let item = self.tabs[tab];
            self.tab_offset = self
                .tab_offset
                .max(item.x + item.w - self.layout.tabs.w)
                .min(item.x);
        }
    }

    pub fn shift_tabs(&mut self, by: i32) {
        self.tab_offset = (self.tab_offset + by).clamp(0, self.layout.tab_range);
    }

    pub fn scroll(&mut self, dx: i32, dy: i32) {
        let l = &mut self.layout;
        let x_max = (self.extent - l.list.w).max(0);
        let y_max = (self.count - l.page).max(0);
        self.left = (self.left + dx).clamp(0, x_max);
        let top = (self.top + dy).clamp(0, y_max);
        if top != self.top {
            self.ink.invalidate(4 + self.tabs.len());
            self.top = top;
        }
        let t = self.style.px(if self.style.modern { 9 } else { 13 });
        let min = self.style.px(18);
        l.bars[0] = (y_max > 0).then(|| {
            Bar::new(
                Area::new(l.list.x + l.list.w, l.list.y, t, l.list.h),
                false,
                l.page,
                y_max,
                self.top,
                min,
            )
        });
        l.bars[1] = (x_max > 0).then(|| {
            Bar::new(
                Area::new(l.list.x, l.list.y + l.list.h, l.list.w, t),
                true,
                l.list.w,
                x_max,
                self.left,
                min,
            )
        });
    }

    pub fn reveal(&mut self, row: usize) {
        let row = row as i32;
        self.scroll(0, row - row.clamp(self.top, self.top + self.page() - 1));
    }

    pub fn drag_bar(&mut self, horizontal: bool, p: POINT, start: bool) {
        let Some(bar) = self.layout.bars[horizontal as usize] else {
            return;
        };
        if bar.travel == 0 {
            return;
        }
        let (cursor, track, thumb, size) = if horizontal {
            (p.x, bar.track.x, bar.thumb.x, bar.thumb.w)
        } else {
            (p.y, bar.track.y, bar.thumb.y, bar.thumb.h)
        };
        if start {
            self.drag = Some((
                horizontal,
                if bar.thumb.contains(p) {
                    cursor - thumb
                } else {
                    size / 2
                },
            ));
        }
        if let Some((_, anchor)) = self.drag {
            let value = ((cursor - track - anchor).clamp(0, bar.travel) as i64 * bar.range as i64
                / bar.travel as i64) as i32;
            if horizontal {
                self.scroll(value - self.left, 0);
            } else {
                self.scroll(0, value - self.top);
            }
        }
    }

    pub fn hit(&self, p: POINT) -> Hit {
        let l = &self.layout;
        if l.close.contains(p) {
            return Hit::Close;
        }
        if l.more.contains(p) {
            return Hit::More;
        }
        if l.header.contains(p) {
            return Hit::Header;
        }
        if l.clear.contains(p) {
            return Hit::Clear;
        }
        if l.search.contains(p) {
            return Hit::Edit;
        }
        for (i, a) in l.arrows.iter().enumerate() {
            if a.contains(p) {
                return Hit::Arrow(if i == 0 { -1 } else { 1 });
            }
        }
        if l.tabs.contains(p) {
            for (i, &item) in self.tabs.iter().enumerate() {
                if l.button(item, self.tab_offset).contains(p) {
                    return Hit::Button(i);
                }
            }
        }
        for (i, bar) in l.bars.iter().enumerate() {
            if bar.is_some_and(|b| b.track.contains(p)) {
                return Hit::Scroll(i == 1);
            }
        }
        if l.list.contains(p) {
            let i = self.top + (p.y - l.list.y) / l.row;
            if i < self.count && i < self.top + l.page {
                return Hit::Row(i as usize);
            }
        }
        Hit::Empty
    }

    pub fn frame_hit(&self, p: POINT) -> Option<u32> {
        let l = &self.layout;
        if self.style.modern {
            let edge = self.style.px(5);
            let left = p.x < edge;
            let top = p.y < edge;
            let right = p.x >= l.screen.w - edge;
            let bottom = p.y >= l.screen.h - edge;
            if left || top || right || bottom {
                return Some(match (left, right, top, bottom) {
                    (true, _, true, _) => HTTOPLEFT,
                    (true, _, _, true) => HTBOTTOMLEFT,
                    (_, true, true, _) => HTTOPRIGHT,
                    (_, true, _, true) => HTBOTTOMRIGHT,
                    (true, _, _, _) => HTLEFT,
                    (_, true, _, _) => HTRIGHT,
                    (_, _, true, _) => HTTOP,
                    _ => HTBOTTOM,
                });
            }
        }
        if self.hit(p) == Hit::Header
            || (!self.style.caption && self.hit(p) == Hit::Empty && !l.list.contains(p))
        {
            return Some(HTCAPTION);
        }
        None
    }

    pub fn paint(&mut self, dc: HDC, data: &Model, edit_focus: bool, global: bool, preview: bool) {
        let s = &self.style;
        let l = &self.layout;
        let px = |n| s.px(n);
        let radius = if s.modern { px(6) } else { 0 };
        let (w, h) = (l.screen.w, l.screen.h);
        let c = &mut self.canvas;
        if !c.prepare(dc, w, h) {
            return;
        }
        c.fill(l.screen, s.border, radius);
        c.fill(l.screen.inset(1, 1), s.bg, radius);
        if l.header.h > 0 {
            let size = px(24);
            unsafe {
                DrawIconEx(
                    c.dc,
                    px(10),
                    (l.header.h - size) / 2,
                    self.mark.0,
                    size,
                    size,
                    0,
                    null_mut(),
                    DI_NORMAL,
                );
                SelectObject(c.dc, self.bold.0);
            }
            let heading = if preview {
                "快速跳转 · 样式预览"
            } else if global {
                "快速跳转 · 全局"
            } else {
                "快速跳转"
            };
            c.label(
                Area::new(px(42), 0, l.more.x - px(44), l.header.h),
                heading,
                s.fg,
                DT_END_ELLIPSIS,
            );
            unsafe {
                SelectObject(c.dc, self.body.0);
            }
        }
        for (slot, (hit, rect, text)) in [
            (Hit::Close, l.close, "×"),
            (Hit::More, l.more, "⋯"),
            (Hit::Arrow(-1), l.arrows[0], "‹"),
            (Hit::Arrow(1), l.arrows[1], "›"),
        ]
        .into_iter()
        .enumerate()
        {
            if hit == self.hover {
                c.fill(rect, s.hover, radius);
            }
            let ink = self.ink.measure(slot, rect, self.body.0, text, DT_CENTER);
            c.label(ink.center(rect, true), text, s.fg, DT_CENTER);
        }
        c.clip(l.tabs);
        for (i, button) in data.buttons.iter().enumerate() {
            let r = l.button(self.tabs[i], self.tab_offset);
            if r.x >= l.tabs.x + l.tabs.w || r.x + r.w <= l.tabs.x {
                continue;
            }
            let active = button.command == Command::Group(data.active);
            let bg = if active {
                s.accent
            } else if self.hover == Hit::Button(i) {
                s.hover
            } else {
                s.surface
            };
            if !s.modern {
                c.fill(r, s.border, 0);
            }
            c.fill(r.inset(1, 1), bg, radius);
            let ink = if active { contrast(s.accent) } else { s.fg };
            // With a null pen GDI's RoundRect leaves its final column and
            // row untouched. Center on the painted button, not the hit box.
            let mut area = r.inset(px(3), 1);
            if s.modern {
                area.w -= 1;
                area.h -= 1;
            }
            let flags = DT_CENTER | DT_END_ELLIPSIS;
            let glyphs = self
                .ink
                .measure(4 + i, area, self.body.0, &button.text, flags);
            c.label(glyphs.center(area, true), &button.text, ink, flags);
        }
        c.restore();
        c.fill(
            l.search,
            if edit_focus { s.accent } else { s.border },
            radius,
        );
        c.fill(l.search.inset(1, 1), s.surface, radius);
        if !data.query.is_empty() {
            c.label(
                l.clear,
                "×",
                if self.hover == Hit::Clear {
                    s.accent
                } else {
                    s.subtle
                },
                DT_CENTER,
            );
        }
        c.fill(l.list, s.surface, radius);
        c.clip(l.list);
        if self.count == 0 {
            let text = if data.awaiting || data.deadline.is_some() {
                "搜索中…"
            } else if data.query.is_empty() {
                "没有可显示的路径"
            } else {
                "没有匹配的路径"
            };
            c.label(l.list, text, s.subtle, DT_CENTER);
        }
        for i in self.top..self.count.min(self.top + l.page) {
            let Some(entry) = data.get(i as usize) else {
                continue;
            };
            let r = Area {
                y: l.list.y + (i - self.top) * l.row,
                h: l.row,
                ..l.list
            };
            // One slot per line/column, including the optional folder name.
            let slot = 4 + self.tabs.len() + 2 * (i - self.top) as usize;
            let selected = data.selected == Some(i as usize);
            if selected || self.hover == Hit::Row(i as usize) {
                c.fill(r, if selected { s.selection } else { s.hover }, radius);
            }
            let ink = if !selected {
                s.fg
            } else if s.modern {
                s.accent
            } else {
                contrast(s.accent)
            };
            if s.modern {
                let x = r.x + px(10);
                let y = r.centered(px(12)).y;
                c.fill(Area::new(x, y, px(7), px(4)), ink, px(1));
                c.fill(Area::new(x, y + px(2), px(15), px(12) - px(2)), ink, px(2));
                c.fill(
                    Area::new(x + px(2), y + px(4), px(11), px(6)),
                    if selected { s.selection } else { s.surface },
                    px(1),
                );
                let a = Area {
                    x: r.x + px(33),
                    w: r.w - px(40),
                    ..r
                };
                let name = title(entry);
                let flags = DT_PATH_ELLIPSIS | DT_END_ELLIPSIS;
                if s.names && name != entry.path {
                    let (mut heading, mut path) = a.stacked(self.bold_line, self.line, px(1));
                    let first = self
                        .ink
                        .measure(slot, heading, self.bold.0, name, DT_END_ELLIPSIS);
                    let last = self
                        .ink
                        .measure(slot + 1, path, self.body.0, &entry.path, flags);
                    let above = heading.y - a.y + first.top;
                    let below = a.y + a.h - path.y - path.h + last.bottom;
                    let shift = (below - above) / 2;
                    heading.y += shift;
                    path.y += shift;
                    unsafe {
                        SelectObject(c.dc, self.bold.0);
                    }
                    c.label(heading, name, ink, DT_END_ELLIPSIS);
                    unsafe {
                        SelectObject(c.dc, self.body.0);
                    }
                    c.label(path, &entry.path, s.subtle, flags);
                } else {
                    let glyphs = self.ink.measure(slot, a, self.body.0, &entry.path, flags);
                    c.label(glyphs.center(a, false), &entry.path, ink, flags);
                }
            } else {
                let x = r.x - self.left + px(5);
                if s.names {
                    let name = Area {
                        x,
                        w: self.column - px(6),
                        ..r
                    };
                    let glyphs =
                        self.ink
                            .measure(slot, name, self.body.0, title(entry), DT_END_ELLIPSIS);
                    c.label(
                        glyphs.center(name, false),
                        title(entry),
                        ink,
                        DT_END_ELLIPSIS,
                    );
                }
                let path = Area {
                    x: x + self.column,
                    w: self.extent - self.column,
                    ..r
                };
                let glyphs = self.ink.measure(slot + 1, r, self.body.0, &entry.path, 0);
                c.label(glyphs.center(path, false), &entry.path, ink, 0);
            }
        }
        c.restore();
        for (i, bar) in l.bars.iter().enumerate() {
            let Some(bar) = bar else { continue };
            let active = self.drag.is_some_and(|(axis, _)| axis == (i == 1))
                || self.hover == Hit::Scroll(i == 1);
            if !s.modern {
                c.fill(bar.track, s.hover, 0);
            }
            let thumb = if i == 1 {
                bar.thumb.inset(0, px(2))
            } else {
                bar.thumb.inset(px(2), 0)
            };
            c.fill(
                thumb,
                if active {
                    s.accent
                } else {
                    mix(s.surface, s.fg, 6)
                },
                radius,
            );
        }
        if preview {
            if let Some(bg) = palette::menu_color(&data.cfg) {
                let row = Area::new(
                    l.list.x,
                    l.list.y + l.list.h - self.line - px(10),
                    l.list.w,
                    self.line + px(10),
                );
                if row.y >= l.list.y {
                    c.fill(row, bg, radius);
                    c.label(
                        row.inset(px(8), 0),
                        "路径菜单预览",
                        contrast(bg),
                        DT_END_ELLIPSIS,
                    );
                }
            }
        }
        {
            c.fill(Area { h: 1, ..l.foot }, s.border, 0);
            let hint = if preview {
                "仅供预览，保存后生效"
            } else if data.awaiting {
                "Everything · 正在查询…"
            } else if data.deadline.is_some() && !data.query.is_empty() {
                "正在筛选路径…"
            } else if let Some(status) = data.status.as_deref() {
                status
            } else if global && data.cfg.get("全局性菜单项功能", "复制到剪切板") == "直接打开"
            {
                "回车 / 中键打开   Esc 关闭"
            } else if global {
                "回车 / 中键复制   Esc 关闭"
            } else {
                "回车 / 中键跳转   右键更多   Esc 关闭"
            };
            c.label(l.foot.inset(px(10), 0), hint, s.subtle, DT_END_ELLIPSIS);
        }
        unsafe {
            BitBlt(dc, 0, 0, w, h, c.dc, 0, 0, SRCCOPY);
        }
    }
}

fn contrast(c: u32) -> u32 {
    if (c & 255) * 299 + ((c >> 8) & 255) * 587 + (c >> 16) * 114 > 150000 {
        0x141414
    } else {
        0xffffff
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip(width: i32, wrap: bool, buttons: &mut [Area]) -> Layout {
        let mut layout = Layout {
            tabs: Area::new(10, 38, width, 0),
            ..Default::default()
        };
        layout.arrange_tabs(buttons, 3, 21, wrap);
        layout
    }

    #[test]
    fn two_line_items_center_the_whole_block_with_different_font_heights() {
        for height in [43, 44, 60] {
            let row = Area::new(5, 110, 260, height);
            let (name, path) = row.stacked(21, 18, 1);
            let above = name.y - row.y;
            let below = row.y + row.h - path.y - path.h;
            assert!((above - below).abs() <= 1);
            assert_eq!(path.y - name.y - name.h, 1);
            let icon = row.centered(12);
            assert!((icon.y * 2 + icon.h - (name.y + path.y + path.h)).abs() <= 1);
        }
    }

    #[test]
    fn exact_fit_then_wrap_and_widen() {
        let mut buttons = [Area::new(0, 0, 40, 26); 3];
        let exact = strip(126, true, &mut buttons);
        assert_eq!(exact.tabs.h, 26);
        let narrow = strip(125, true, &mut buttons);
        assert_eq!(narrow.tabs.h, 55);
        assert_eq!(narrow.tab_range, 0);
        assert!(narrow.arrows.iter().all(|a| a.w == 0));
        let last = narrow.button(buttons[2], 0);
        assert!(last.contains(POINT { x: 11, y: 68 }));
        assert!(!last.contains(POINT { x: 97, y: 39 }));
        let wide = strip(200, true, &mut buttons);
        assert_eq!(wide.tabs.h, 26);
        assert!(wide.button(buttons[2], 0).contains(POINT { x: 97, y: 39 }));
        assert_eq!(strip(200, true, &mut []).tabs.h, 0);
    }

    #[test]
    fn single_line_arrows_reach_last_button_without_trailing_gap() {
        let mut buttons = [Area::new(0, 0, 40, 26); 3];
        let narrow = strip(100, false, &mut buttons);
        assert_eq!(narrow.tabs.h, 26);
        assert!(narrow.arrows[0].contains(POINT { x: 11, y: 39 }));
        assert!(narrow.arrows[1].contains(POINT { x: 109, y: 39 }));
        let last = narrow.button(buttons[2], narrow.tab_range);
        assert_eq!(last.x + last.w, narrow.arrows[1].x);
        let exact = strip(126, false, &mut buttons);
        assert_eq!(exact.tab_range, 0);
        assert!(exact.arrows.iter().all(|a| a.w == 0));
    }
}
