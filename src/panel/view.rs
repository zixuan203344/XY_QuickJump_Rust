mod callout;
mod controls;
mod fluent;
mod ink;
mod marquee;

use super::*;
use crate::palette::{self, mix, Interface};
use std::{borrow::Cow, collections::HashMap};

fn color(text: &str, fallback: u32) -> u32 {
    palette::colorref(text).unwrap_or(fallback)
}

#[derive(PartialEq, Eq)]
pub(super) struct Style {
    interface: Interface,
    pub marquee: bool,
    marquee_speed: i32,
    marquee_width: i32,
    pub caption: bool,
    pub dark: bool,
    pub alpha: u8,
    pub fg: u32,
    pub surface: u32,
    pub dpi: u32,
    bg: u32,
    on_bg: u32,
    hint: u32,
    accent: u32,
    on_accent: u32,
    subtle: u32,
    border: u32,
    hover: u32,
    selection: u32,
    face: String,
    points: i32,
    line: i32,
    icons: bool,
    only: bool,
    names: bool,
    max_name: i32,
    preferred: (i32, i32),
}

impl Style {
    pub fn read(cfg: &Config, dpi: u32) -> Self {
        let dark = palette::dark(cfg.get("深浅主题切换", "跟随系统"));
        let interface = Interface::from_name(cfg.get("界面风格", "现代"));
        let classic = interface == Interface::Classic;
        let scheme = palette::selected(cfg);
        let tones = scheme.colors(dark, interface);
        let bg = color(cfg.get("窗口背景颜色", ""), tones.background);
        let fg = color(cfg.get("窗口字体颜色", ""), tones.text);
        let accent = color(cfg.get("现代UI强调色", ""), tones.accent);
        let surface = color(
            cfg.get("窗口列表底色", ""),
            if classic { bg } else { tones.surface },
        );
        let (key, default, min) = interface.opacity();
        let alpha = cfg.num(key, default);
        let alpha = if alpha < min && min > 0 {
            default
        } else {
            alpha.clamp(min, 255)
        } as u8;
        // A custom title background can have the opposite tone from the list.
        // Resolve ink here rather than for each label during mouse moves.
        let legacy = matches!(
            interface,
            Interface::Classic | Interface::Modern | Interface::Fluent
        );
        let on_bg = if legacy { fg } else { readable(bg, fg) };
        let fg = if legacy { fg } else { readable(surface, fg) };
        let tint = |color, parts| {
            let fill = mix(surface, color, parts);
            if legacy || palette::contrast(fill, fg) >= 4.5 {
                fill
            } else {
                // A mid-tone custom surface may be barely readable to begin with.
                let away = if palette::contrast(fg, 0) > palette::contrast(surface, 0) {
                    0
                } else {
                    0xffffff
                };
                mix(surface, away, parts)
            }
        };
        let (hover, selection) = match interface {
            Interface::Classic => (tint(accent, 2), accent),
            Interface::Modern => (tint(accent, 2), tint(accent, 3)),
            Interface::Fluent | Interface::Developers => (tint(accent, 1), tint(accent, 2)),
            Interface::WinUI => (tint(fg, 1), tint(fg, 2)),
            Interface::Metro => (tint(accent, 3), accent),
            Interface::Rubyer => (tint(accent, 1), tint(accent, 3)),
        };
        let subtle = if legacy {
            mix(
                surface,
                fg,
                if interface == Interface::Fluent {
                    12
                } else {
                    10
                },
            )
        } else {
            let text = muted(surface, fg);
            if palette::contrast(hover, text) >= 4.5
                && (interface == Interface::Metro || palette::contrast(selection, text) >= 4.5)
            {
                text
            } else {
                fg
            }
        };
        let only = cfg.on("只显示文件夹名", false);
        Self {
            interface,
            marquee: cfg.on("彩虹外框", false),
            marquee_speed: cfg.num("彩虹外框速度", 5).clamp(1, 20),
            marquee_width: cfg.num("彩虹外框粗细", 2).clamp(1, 5),
            dark,
            alpha,
            fg,
            bg,
            on_bg,
            hint: if legacy { subtle } else { muted(bg, on_bg) },
            accent,
            on_accent: if legacy {
                contrast(accent)
            } else {
                readable(accent, 0xffffff)
            },
            surface,
            dpi,
            caption: !cfg.on("隐藏标题栏", false),
            subtle,
            border: mix(
                surface,
                fg,
                match interface {
                    Interface::Fluent | Interface::WinUI | Interface::Rubyer => 2,
                    Interface::Developers => 4,
                    _ => 3,
                },
            ),
            hover,
            selection,
            face: cfg.get("窗口字体名称", scheme.font).to_owned(),
            points: cfg.num("窗口字体大小", scheme.points).clamp(6, 36),
            line: cfg.num("窗口文本行距", 20).clamp(1, 200),
            icons: cfg.on("是否加载图标", true),
            only,
            names: !only && cfg.on("文件夹名显示在前", false),
            max_name: cfg.num("名称列最大宽度", 200).clamp(1, 4096),
            preferred: position::preferred_size(cfg),
        }
    }

    // The folder starts at the ordinary text inset. With no icon, its entire
    // column (including the gap before the label) disappears.
    fn icon_space(&self) -> i32 {
        if self.icons {
            self.px(match self.interface {
                Interface::Classic => 20,
                Interface::Modern | Interface::Developers => 23,
                Interface::Fluent => 26,
                Interface::WinUI | Interface::Rubyer => 24,
                Interface::Metro => 22,
            })
        } else {
            0
        }
    }

    // Metro uses stacked paths and a custom caption but square window corners.
    fn modern_layout(&self) -> bool {
        self.interface != Interface::Classic
    }

    pub fn frame_diameter(&self) -> i32 {
        self.px(match self.interface {
            Interface::Classic | Interface::Metro => 0,
            Interface::Modern | Interface::Fluent => 15,
            Interface::WinUI => 16,
            Interface::Developers => 6,
            Interface::Rubyer => 26,
        })
    }

    fn radius(&self) -> i32 {
        self.px(match self.interface {
            Interface::Classic | Interface::Metro => 0,
            Interface::Modern | Interface::Fluent => 6,
            Interface::WinUI => 4,
            Interface::Developers => 2,
            Interface::Rubyer => 12,
        })
    }

    fn button_padding(&self) -> i32 {
        match self.interface {
            Interface::WinUI | Interface::Rubyer => 8,
            Interface::Developers | Interface::Metro => 5,
            _ => 3,
        }
    }

    fn fluent(&self) -> bool {
        self.interface == Interface::Fluent
    }

    fn search_icon(&self) -> bool {
        matches!(
            self.interface,
            Interface::Fluent | Interface::WinUI | Interface::Developers | Interface::Rubyer
        )
    }

    pub fn cue_color(&self) -> Option<u32> {
        (!matches!(self.interface, Interface::Classic | Interface::Modern)).then_some(self.subtle)
    }

    pub fn px(&self, n: i32) -> i32 {
        (n * self.dpi as i32 + 48) / 96
    }

    // DWM owns a native caption. Draw the caption ourselves while animating
    // so the border also runs above it, without a second overlay window.
    pub fn custom_frame(&self) -> bool {
        self.modern_layout() || self.marquee
    }

    pub fn flags(&self) -> u32 {
        let frame = if self.custom_frame() {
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
    ActivePath,
    Overflow,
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
    pixels: *mut u32,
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
            pixels: null_mut(),
            size: (0, 0),
            text: Vec::new(),
        }
    }

    fn prepare(&mut self, w: i32, h: i32) -> bool {
        if w <= 0 || h <= 0 {
            return false;
        }
        if self.size == (w, h) {
            return true;
        }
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
        unsafe {
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(self.dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bitmap.is_null() {
                return false;
            }
            let old = SelectObject(self.dc, bitmap);
            if old.is_null() {
                DeleteObject(bitmap);
                return false;
            }
            if self.original.is_null() {
                self.original = old;
            } else {
                DeleteObject(old);
            }
            self.pixels = bits.cast();
        }
        self.size = (w, h);
        true
    }

    // Flush queued GDI commands before either inspecting or changing a DIB.
    fn bits(&mut self) -> &mut [u32] {
        let (w, h) = self.size;
        unsafe {
            GdiFlush();
            std::slice::from_raw_parts_mut(self.pixels, w as usize * h as usize)
        }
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
        unsafe {
            crate::rounded::fill(self.dc, rect.rect(), color, radius * 2);
        }
    }

    fn folder(&self, s: &Style, x: i32, row: Area, ink: u32, bg: u32) {
        let px = |n| s.px(n);
        let y = row.centered(px(12)).y;
        self.fill(Area::new(x, y, px(7), px(4)), ink, px(1));
        self.fill(Area::new(x, y + px(2), px(15), px(12) - px(2)), ink, px(2));
        self.fill(Area::new(x + px(2), y + px(4), px(11), px(6)), bg, px(1));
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
    visible: usize,
    active_path: Area,
    overflow: Area,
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
        self.visible = buttons.len();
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

    fn arrange_toolbar(&mut self, buttons: &mut [Area], s: &Style) {
        let pad = s.px(8);
        let inner = (self.screen.w - 2 * pad).max(0);
        let gap = s.px(4).min(inner / 4);
        let field_min = s.px(88);
        let more = s.px(32).min(inner - 2 * gap);
        let budget = inner - 2 * field_min - gap;
        let h = (self.screen.h - 2 * pad).max(0);
        let mut used = 0;
        let count = buttons.len();
        for (i, item) in buttons.iter_mut().enumerate() {
            // Each button includes its leading gap. More is no wider than
            // the smallest button and needs no reservation after the last.
            let next = used + gap + item.w;
            let reserve = if i + 1 < count { gap + more } else { 0 };
            if next + reserve > budget {
                break;
            }
            item.x = used;
            item.h = h;
            used = next;
            self.visible += 1;
        }
        let hidden = self.visible < count;
        let fields = inner - gap - used - if hidden { gap + more } else { 0 };
        let search = if fields < 2 * field_min {
            fields / 2
        } else {
            (field_min + (fields - 2 * field_min) * 2 / 5).min(s.px(220))
        };
        self.search = Area::new(pad, pad, search, h);
        self.active_path = Area::new(pad + search + gap, pad, fields - search, h);
        let start = self.active_path.x + self.active_path.w + gap;
        self.tabs = Area::new(start, pad, (used - gap).max(0), h);
        if hidden {
            self.overflow = Area::new(start + used, pad, more, h);
        }
    }

    fn arrange_search(&mut self, s: &Style, line: i32) {
        let r = self.search;
        let clear = s.px(26).min(r.w);
        self.clear = Area::new(r.x + r.w - clear, r.y, clear, r.h);
        let leading = if s.search_icon() { 29 } else { 7 };
        self.edit = Area::new(
            r.x + s.px(leading),
            r.y + (r.h - line) / 2 - 1,
            (r.w - s.px(leading + 27)).max(0),
            line + 2,
        );
    }

    fn button(&self, item: Area, offset: i32) -> Area {
        Area {
            x: self.tabs.x + item.x - offset,
            y: self.tabs.y + item.y,
            ..item
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Panel,
    Toolbar,
    Dropdown,
}

// Cache only labels that cannot borrow their text from the model. The toolbar
// has one independent row (the manager's active entry), not the selected row.
#[derive(Default)]
struct Labels {
    inline: HashMap<usize, String>,
}

impl Labels {
    fn remember(&mut self, row: usize, text: Cow<'_, str>) {
        if let Cow::Owned(label) = text {
            self.inline.insert(row, label);
        }
    }

    // Path ellipsis preserves the last component, but can hide a leading alias.
    fn get<'a>(&'a self, row: usize, entry: &'a Entry, s: &Style) -> (&'a str, u32) {
        if let Some(label) = self.inline.get(&row) {
            (label, DT_END_ELLIPSIS)
        } else if s.only {
            (entry.title(), DT_END_ELLIPSIS)
        } else {
            (&entry.path, DT_END_ELLIPSIS | DT_PATH_ELLIPSIS)
        }
    }
}

pub(super) struct View {
    pub style: Style,
    mode: Mode,
    callout: Option<callout::Callout>,
    marquee: Option<marquee::Marquee>,
    pub expanded: bool,
    has_active_path: bool,
    labels: Labels,
    search_status: bool,
    canvas: Canvas,
    ink: ink::Probe,
    mark: Option<crate::icon::Icon>,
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
        Self::with_mode(style, Mode::Panel)
    }

    pub fn toolbar(style: Style) -> Self {
        Self::with_mode(style, Mode::Toolbar)
    }

    pub fn dropdown(style: Style) -> Self {
        Self::with_mode(style, Mode::Dropdown)
    }

    fn with_mode(style: Style, mode: Mode) -> Self {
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
            mode,
            callout: None,
            marquee: None,
            expanded: false,
            has_active_path: false,
            labels: Labels::default(),
            search_status: false,
            mark: (mode == Mode::Panel && style.custom_frame() && style.caption)
                .then(|| crate::icon::Icon::load(style.px(24))),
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
    pub fn is_toolbar(&self) -> bool {
        self.mode == Mode::Toolbar
    }

    pub fn overflow_start(&self) -> usize {
        self.layout.visible
    }

    pub(super) fn menu_button(&self, hit: Hit) -> Option<RECT> {
        let l = &self.layout;
        let r = match hit {
            Hit::More => l.more,
            Hit::Overflow => l.overflow,
            Hit::Button(i) if i < l.visible => {
                let mut rect = l.button(*self.tabs.get(i)?, self.tab_offset).rect();
                rect.left = rect.left.max(l.tabs.x);
                rect.right = rect.right.min(l.tabs.x + l.tabs.w);
                return (rect.right > rect.left).then_some(rect);
            }
            _ => return None,
        };
        (r.w > 0 && r.h > 0).then(|| r.rect())
    }

    pub fn anchor_x(&self, button: Option<usize>) -> i32 {
        let l = &self.layout;
        let Some(index) = button else {
            return l.search.x + l.search.w / 2;
        };
        let r = if index < l.visible {
            l.button(self.tabs[index], self.tab_offset)
        } else {
            l.overflow
        };
        r.x + r.w / 2
    }

    pub fn minimum(&self) -> (i32, i32) {
        let s = &self.style;
        if self.is_toolbar() {
            return (s.px(232), s.px(48).max(self.line + s.px(28)));
        }
        if self.mode == Mode::Dropdown {
            return (
                s.px(220),
                self.row_height() + self.footer_height() + 2 * s.px(5) + callout::arrow_height(s),
            );
        }
        let lines = if s.custom_frame() {
            4 + s.caption as i32 + (s.modern_layout() && s.names) as i32
        } else {
            3
        };
        let height = (self.line * lines + s.px(92)).max(s.px(160));
        // Large line spacing and wrapped buttons both need room for a full row.
        let l = &self.layout;
        let bar = if s.modern_layout() {
            0
        } else {
            self.bar_width()
        };
        (s.px(220), height.max(l.list.y + l.row + l.foot.h + bar))
    }

    fn row_height(&self) -> i32 {
        let s = &self.style;
        if s.modern_layout() {
            let content = if s.names {
                self.line + self.bold_line + s.px(1)
            } else {
                self.line
            };
            let spacing = (6 + s.line - 20).max(3);
            let extra = match s.interface {
                Interface::Fluent => 11,
                Interface::WinUI => 7,
                Interface::Metro => 3,
                Interface::Developers => 4,
                Interface::Rubyer => 9,
                _ => 0,
            };
            content.max(if s.icons { s.px(12) } else { 0 }) + s.px(spacing + extra)
        } else {
            s.px(s.line)
                .max(self.line + 2)
                .max(if s.icons { s.px(14) } else { 0 })
        }
    }

    fn footer_height(&self) -> i32 {
        if self.mode == Mode::Panel || self.search_status {
            self.line + self.style.px(9)
        } else {
            0
        }
    }

    fn bar_width(&self) -> i32 {
        self.style
            .px(if self.style.modern_layout() { 9 } else { 13 })
    }

    pub fn dropdown_size(&self) -> SIZE {
        let s = &self.style;
        let row = self.row_height();
        let inset = 2 * s.px(5);
        let cx = s.px(s.preferred.0);
        let max = s.px(s.preferred.1);
        let mut fixed = inset + self.footer_height() + callout::arrow_height(s);
        let vertical = self.count > ((max - fixed) / row).max(1);
        let available = cx - inset - if vertical { self.bar_width() } else { 0 };
        if self.extent > available {
            fixed += self.bar_width();
        }
        let rows = self.count.min((max - fixed) / row).max(1);
        SIZE {
            cx,
            cy: fixed + rows * row,
        }
    }

    pub fn measure(&mut self, data: &Model, reset: bool) {
        if reset {
            self.top = 0;
            self.left = 0;
        }
        self.hover = Hit::Empty;
        let s = &self.style;
        let toolbar = self.is_toolbar();
        self.count = if toolbar { 0 } else { data.len() as i32 };
        self.has_active_path = toolbar && data.active_path().is_some();
        self.search_status = self.mode == Mode::Dropdown && !data.query.is_empty();
        if self.mode != Mode::Dropdown {
            self.tabs.clear();
            self.wrap_tabs = !toolbar && data.cfg.get("分组按钮布局", "单行模式") == "多行模式";
            let padding = s.px(2 * s.button_padding() + if toolbar { 6 } else { 8 });
            let max = s.px(if toolbar { 112 } else { 144 });
            for b in &data.buttons {
                let w = (self.canvas.width(&b.text) + padding).clamp(s.px(32), max);
                self.tabs.push(Area::new(0, 0, w, self.line + s.px(9)));
            }
        }
        self.column = 0;
        self.extent = 0;
        self.labels.inline.clear();
        let mut names = HashMap::new();
        if toolbar {
            if let Some(entry) = data.active_entry().filter(|_| !s.only) {
                self.labels
                    .remember(0, entry.label(false, s.names, &mut names));
            }
        } else if !s.modern_layout() || !s.names {
            let max = s.px(s.max_name);
            for i in 0..data.len() {
                let Some(entry) = data.get(i) else { continue };
                let text = if s.names {
                    if self.column < max {
                        if let Some(name) = entry.heading() {
                            self.column =
                                self.column.max(self.canvas.width(name) + s.px(12)).min(max);
                        }
                    }
                    Cow::Borrowed(entry.path.as_str())
                } else {
                    entry.label(s.only, false, &mut names)
                };
                if !s.modern_layout() {
                    self.extent = self.extent.max(self.canvas.width(&text) + s.px(12));
                }
                self.labels.remember(i, text);
            }
            if self.extent > 0 {
                self.extent += self.column + s.icon_space();
            }
        }
        self.resize(self.layout.screen.w, self.layout.screen.h);
        if reset && self.mode == Mode::Panel {
            if let Some(tab) = data
                .buttons
                .iter()
                .position(|b| b.command == Command::Group(data.active))
            {
                self.reveal_tab(tab);
            }
        }
    }

    fn arrange_panel(&mut self, l: &mut Layout) {
        let s = &self.style;
        let px = |n| s.px(n);
        let w = l.screen.w;
        let pad = px(if s.modern_layout() {
            10
        } else if s.marquee {
            6
        } else {
            3
        });
        let head = if s.custom_frame() && s.caption {
            let height = self.line + px(20);
            match s.interface {
                Interface::Classic | Interface::Modern | Interface::Fluent => height,
                _ => height.max(px(36)),
            }
        } else {
            0
        };
        let top = if head == 0 {
            pad
        } else if matches!(s.interface, Interface::Metro | Interface::Developers) {
            head + px(7)
        } else {
            head
        };
        l.header = Area::new(0, 0, w, head);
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
            px(if s.modern_layout() { 3 } else { 1 }),
            px(21),
            self.wrap_tabs,
        );
        self.tab_offset = self.tab_offset.clamp(0, l.tab_range);
        let gap = if l.tabs.h == 0 {
            0
        } else {
            px(if s.modern_layout() { 7 } else { 3 })
        };
        l.search = Area::new(
            pad,
            top + l.tabs.h + gap,
            w - 2 * pad,
            self.line + px(if s.modern_layout() { 14 } else { 8 }),
        );
        l.arrange_search(s, self.line);
        let y = l.search.y + l.search.h + px(if s.modern_layout() { 7 } else { 3 });
        l.list = Area::new(pad, y, (w - pad * 2).max(1), (l.foot.y - y).max(1));
    }

    pub fn resize(&mut self, w: i32, h: i32) {
        let old = self.layout.screen;
        if old.w != w
            || old.h != h
            || self.marquee.is_none() && (self.style.marquee || self.per_pixel())
        {
            self.marquee = marquee::Marquee::new(&self.style, w, h, self.callout.as_ref());
        }
        self.ink.invalidate(0);
        let mut l = Layout {
            screen: Area::new(0, 0, w, h),
            ..Default::default()
        };
        if self.is_toolbar() {
            l.arrange_toolbar(&mut self.tabs, &self.style);
            l.arrange_search(&self.style, self.line);
            self.layout = l;
            return;
        }
        let foot = self.footer_height();
        if self.mode == Mode::Dropdown {
            let pad = self.style.px(5);
            let body = self.callout.as_ref().map_or(l.screen, |c| c.body());
            l.foot = Area::new(pad, body.y + body.h - foot, (w - 2 * pad).max(1), foot);
            l.list = Area::new(
                pad,
                body.y + pad,
                l.foot.w,
                (body.h - foot - 2 * pad).max(1),
            );
        } else {
            l.foot = Area::new(0, h - foot, w, foot);
            self.arrange_panel(&mut l);
        }
        l.row = self.row_height();
        let bar = self.bar_width();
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
        let t = self.bar_width();
        let l = &mut self.layout;
        let x_max = (self.extent - l.list.w).max(0);
        let y_max = (self.count - l.page).max(0);
        self.left = (self.left + dx).clamp(0, x_max);
        let top = (self.top + dy).clamp(0, y_max);
        if top != self.top {
            self.ink.invalidate(4 + self.tabs.len());
            self.top = top;
        }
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
        if self.has_active_path && l.active_path.contains(p) {
            return Hit::ActivePath;
        }
        if l.overflow.contains(p) {
            return Hit::Overflow;
        }
        for (i, a) in l.arrows.iter().enumerate() {
            if a.contains(p) {
                return Hit::Arrow(if i == 0 { -1 } else { 1 });
            }
        }
        if l.tabs.contains(p) {
            for (i, &item) in self.tabs[..l.visible].iter().enumerate() {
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
        if self.mode != Mode::Panel {
            return None;
        }
        let l = &self.layout;
        if self.style.custom_frame() {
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

    pub(super) fn per_pixel(&self) -> bool {
        self.mode == Mode::Dropdown || self.style.frame_diameter() > 0
    }

    pub(super) fn render(
        &mut self,
        data: &Model,
        edit_focus: bool,
        global: bool,
        preview: bool,
    ) -> bool {
        let s = &self.style;
        let l = &self.layout;
        let radius = s.radius();
        let (w, h) = (l.screen.w, l.screen.h);
        let c = &mut self.canvas;
        if !c.prepare(w, h) {
            return false;
        }
        if let Some(callout) = &self.callout {
            callout.paint(c, s);
        } else {
            c.frame(s, l, self.mode);
        }
        if self.mode != Mode::Dropdown {
            self.paint_controls(data, edit_focus, global, preview);
        }
        if !self.is_toolbar() {
            self.paint_list(data, global, preview, radius);
        }
        true
    }

    // WM_PRINTCLIENT on the child asks the parent for its colors. Hold only
    // a shared view borrow across this synchronous round-trip.
    pub(super) unsafe fn print_edit(&self, edit: HWND, caret: bool) {
        let r = self.edit();
        let dc = self.canvas.dc;
        let saved = SaveDC(dc);
        if saved == 0 {
            return;
        }
        SetViewportOrgEx(dc, r.x, r.y, null_mut());
        IntersectClipRect(dc, 0, 0, r.w, r.h);
        SendMessageW(
            edit,
            WM_PRINTCLIENT,
            dc as usize,
            (PRF_CLIENT | PRF_ERASEBKGND) as isize,
        );
        if caret {
            let mut pos = POINT::default();
            if GetCaretPos(&mut pos) != 0 {
                let mut width = 1u32;
                SystemParametersInfoW(
                    SPI_GETCARETWIDTH,
                    0,
                    std::ptr::from_mut(&mut width).cast(),
                    0,
                );
                let x = pos.x.min(r.w - 1);
                self.canvas.fill(
                    Area::new(x, pos.y, width as i32, self.line),
                    self.style.fg,
                    0,
                );
            }
        }
        RestoreDC(dc, saved);
    }

    pub(super) fn compose(&mut self, fresh: bool) -> Option<(HDC, SIZE, Option<u8>)> {
        let (w, h) = self.canvas.size;
        if w == 0 || h == 0 || w != self.layout.screen.w || h != self.layout.screen.h {
            return None;
        }
        let alpha = self.per_pixel().then_some(self.style.alpha);
        if let Some(border) = &mut self.marquee {
            let pixels = self.canvas.bits();
            if fresh && alpha.is_some() {
                for pixel in pixels.iter_mut() {
                    *pixel |= 0xff000000;
                }
            }
            border.compose(pixels, fresh);
        } else if alpha.is_some() {
            // A transient surface can be smaller than its border during resize.
            for pixel in self.canvas.bits() {
                *pixel |= 0xff000000;
            }
        }
        Some((self.canvas.dc, SIZE { cx: w, cy: h }, alpha))
    }

    pub(super) unsafe fn print(&self, dc: HDC) {
        let (w, h) = self.canvas.size;
        if w > 0 && h > 0 {
            BitBlt(dc, 0, 0, w, h, self.canvas.dc, 0, 0, SRCCOPY);
        }
    }

    fn paint_controls(&mut self, data: &Model, edit_focus: bool, global: bool, preview: bool) {
        let s = &self.style;
        let l = &self.layout;
        let px = |n| s.px(n);
        let c = &mut self.canvas;
        let title = if s.interface == Interface::Metro {
            s.on_accent
        } else {
            s.on_bg
        };
        if let Some(mark) = &self.mark {
            let size = px(24);
            unsafe {
                DrawIconEx(
                    c.dc,
                    px(10),
                    (l.header.h - size) / 2,
                    mark.0,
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
                title,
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
            if rect.w == 0 {
                continue;
            }
            let color = if hit == self.hover {
                c.fill(rect, s.hover, s.radius());
                s.fg
            } else if matches!(hit, Hit::Close | Hit::More) {
                title
            } else {
                s.on_bg
            };
            let ink = self.ink.measure(slot, rect, self.body.0, text, DT_CENTER);
            c.label(ink.center(rect, true), text, color, DT_CENTER);
        }
        c.search(
            s,
            l.search,
            edit_focus,
            matches!(self.hover, Hit::Edit | Hit::Clear),
        );
        if !data.query.is_empty() {
            let ink = if self.hover != Hit::Clear {
                s.subtle
            } else if matches!(
                s.interface,
                Interface::Classic | Interface::Modern | Interface::Fluent
            ) {
                s.accent
            } else {
                let side = px(20).min(l.clear.w).min(l.clear.h);
                let button = Area {
                    x: l.clear.x + (l.clear.w - side) / 2,
                    w: side,
                    ..l.clear.centered(side)
                };
                c.fill(button, s.hover, s.radius());
                s.fg
            };
            c.label(l.clear, "×", ink, DT_CENTER);
        }
        let highlight = self.mode == Mode::Panel || (self.expanded && data.query.is_empty());
        if self.mode == Mode::Toolbar {
            self.paint_button(0, l.active_path, Hit::ActivePath, data, false);
            if self.layout.overflow.w > 0 {
                let active = highlight
                    && data.buttons[self.layout.visible..]
                        .iter()
                        .any(|b| b.command == Command::Group(data.active));
                self.paint_button(1, self.layout.overflow, Hit::Overflow, data, active);
            }
        }
        self.canvas.clip(self.layout.tabs);
        for (i, button) in data.buttons.iter().take(self.layout.visible).enumerate() {
            let l = &self.layout;
            let r = l.button(self.tabs[i], self.tab_offset);
            if r.x >= l.tabs.x + l.tabs.w || r.x + r.w <= l.tabs.x {
                continue;
            }
            let active = highlight && button.command == Command::Group(data.active);
            self.paint_button(4 + i, r, Hit::Button(i), data, active);
        }
        self.canvas.restore();
    }

    fn paint_button(&mut self, slot: usize, r: Area, hit: Hit, data: &Model, active: bool) {
        let s = &self.style;
        let c = &mut self.canvas;
        let (text, flags) = match hit {
            Hit::ActivePath => data
                .active_entry()
                .map_or(("无激活目录", DT_END_ELLIPSIS), |e| {
                    self.labels.get(0, e, s)
                }),
            Hit::Button(i) => (data.buttons[i].text.as_str(), DT_END_ELLIPSIS),
            Hit::Overflow => ("⋯", DT_END_ELLIPSIS),
            _ => unreachable!(),
        };
        let disabled = hit == Hit::ActivePath && !self.has_active_path;
        let path = hit == Hit::ActivePath && !disabled;
        let hot = self.hover == hit && !disabled;
        let (bg, ink) = c.button(s, r, hit, active, hot, disabled);
        let inset = if hit == Hit::Overflow {
            3
        } else {
            s.button_padding()
        };
        let mut area = r.inset(s.px(inset), 1);
        let flags = DT_CENTER | flags;
        if path && s.icons && area.w >= s.px(64) {
            c.folder(
                s,
                area.x + s.px(6),
                area,
                if s.fluent() { s.accent } else { ink },
                bg,
            );
            area.x += s.px(25);
            area.w -= s.px(25);
        }
        let glyphs = self.ink.measure(slot, area, self.body.0, text, flags);
        c.label(glyphs.center(area, true), text, ink, flags);
    }

    fn paint_list(&mut self, data: &Model, global: bool, preview: bool, radius: i32) {
        let s = &self.style;
        let l = &self.layout;
        let px = |n| s.px(n);
        let c = &mut self.canvas;
        if !s.fluent() {
            c.fill(l.list, s.surface, radius);
        }
        c.clip(l.list);
        if self.count == 0 {
            let text = if data.awaiting || data.deadline.is_some() {
                "搜索中…"
            } else if data.loading_current && data.active == 0 {
                "正在读取打开的目录…"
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
            let hot = self.hover == Hit::Row(i as usize);
            let bg = if selected {
                s.selection
            } else if hot {
                s.hover
            } else {
                s.surface
            };
            c.path_row(s, r, bg, selected, hot);
            let ink = match s.interface {
                Interface::Classic | Interface::Metro if selected => s.on_accent,
                Interface::Modern if selected => s.accent,
                _ => s.fg,
            };
            let (text, flags) = self.labels.get(i as usize, entry, s);
            let heading = if s.names { entry.heading() } else { None };
            if s.modern_layout() {
                let start = px(match s.interface {
                    Interface::Fluent | Interface::WinUI => 13,
                    Interface::Rubyer => 22,
                    _ => 10,
                });
                if s.icons && !s.fluent() {
                    c.folder(s, r.x + start, r, ink, bg);
                }
                let left = start + s.icon_space();
                let a = Area {
                    x: r.x + left,
                    w: r.w
                        - left
                        - px(match s.interface {
                            Interface::Fluent => 25,
                            Interface::Rubyer => 15,
                            _ => 7,
                        }),
                    ..r
                };
                if let Some(name) = heading {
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
                    let path_ink = if selected && s.interface == Interface::Metro {
                        ink
                    } else {
                        s.subtle
                    };
                    c.label(path, &entry.path, path_ink, flags);
                } else {
                    let glyphs = self.ink.measure(slot, a, self.body.0, text, flags);
                    c.label(glyphs.center(a, false), text, ink, flags);
                }
            } else {
                let start = r.x - self.left + px(5);
                if s.icons {
                    c.folder(s, start, r, ink, bg);
                }
                let mut inset = s.icon_space();
                if let Some(text) = heading {
                    let name = Area {
                        x: start + inset,
                        w: self.column - px(6),
                        ..r
                    };
                    let glyphs = self
                        .ink
                        .measure(slot, name, self.body.0, text, DT_END_ELLIPSIS);
                    c.label(glyphs.center(name, false), text, ink, DT_END_ELLIPSIS);
                    inset += self.column;
                }
                let path = Area {
                    x: start + inset,
                    w: self.extent - inset,
                    ..r
                };
                let glyphs = self.ink.measure(slot + 1, r, self.body.0, text, 0);
                c.label(glyphs.center(path, false), text, ink, 0);
            }
        }
        c.restore();
        for (i, bar) in l.bars.iter().enumerate() {
            let Some(bar) = bar else { continue };
            let active = self.drag.is_some_and(|(axis, _)| axis == (i == 1))
                || self.hover == Hit::Scroll(i == 1);
            if !s.modern_layout() {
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
        if l.foot.h > 0 {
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
            let color = if self.mode == Mode::Dropdown {
                s.subtle
            } else {
                s.hint
            };
            c.label(l.foot.inset(px(10), 0), hint, color, DT_END_ELLIPSIS);
        }
    }
}

fn readable(bg: u32, preferred: u32) -> u32 {
    if palette::contrast(bg, preferred) >= 4.5 {
        preferred
    } else if palette::contrast(bg, 0) >= 4.5 {
        0
    } else {
        0xffffff
    }
}

fn muted(bg: u32, fg: u32) -> u32 {
    let color = mix(bg, fg, 12);
    if palette::contrast(bg, color) >= 4.5 {
        color
    } else {
        fg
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
    fn switching_style_preserves_independent_opacity_and_fluent_overrides() {
        let mut cfg = Config::from_text("[基础配置]\n现代UI透明度=231\n窗口透明度=177\nWPF UI透明度=212\n现代UI强调色=896CFE\n窗口字体名称=Segoe UI");
        for (name, alpha) in [("现代", 231), ("经典", 177), ("WPF UI", 212), ("未知", 231)] {
            cfg.set("界面风格", name);
            let style = Style::read(&cfg, 96);
            assert_eq!(style.alpha, alpha);
            if name == "WPF UI" {
                assert_eq!(style.accent, 0xfe6c89);
                assert_eq!(style.face, "Segoe UI");
                assert!(style.custom_frame());
            }
        }
        // Set every key before switching: accidentally sharing one opacity
        // between two styles must be observable when we return to the first.
        for (i, interface) in Interface::ALL.into_iter().enumerate() {
            cfg.set(interface.opacity().0, &(201 + i).to_string());
        }
        for (i, name) in palette::STYLES.into_iter().enumerate() {
            cfg.set("界面风格", name);
            assert_eq!(Style::read(&cfg, 96).alpha, (201 + i) as u8, "{name}");
        }
    }

    #[test]
    fn toolbar_search_keeps_icon_edit_clear_and_overflow_targets_separate() {
        let mut cfg = Config::from_text("[基础配置]");
        for name in palette::STYLES {
            cfg.set("界面风格", name);
            for dpi in [96, 120, 144, 192] {
                let mut v = View::toolbar(Style::read(&cfg, dpi));
                let (w, h) = v.minimum();
                v.tabs.push(Area::new(0, 0, v.style.px(64), 0));
                v.resize(w, h);
                let edit = v.edit();
                let l = &v.layout;
                let at = |x| v.hit(POINT { x, y: h / 2 });
                assert!(edit.w > 0 && edit.x + edit.w <= l.clear.x);
                let inset = if v.style.search_icon() { 12 } else { 4 };
                assert!(at(edit.x - v.style.px(inset)) == Hit::Edit);
                assert!(at(l.clear.x) == Hit::Clear);
                assert!(at(v.anchor_x(Some(0))) == Hit::Overflow);
                assert!(l.active_path.x + l.active_path.w <= l.overflow.x);
            }
        }
    }

    #[test]
    fn custom_surface_caption_and_solid_selection_do_not_share_unreadable_ink() {
        let mut cfg = Config::from_text(
            "[基础配置]\n窗口背景颜色=151515\n窗口列表底色=FFFFFF\n窗口字体颜色=FFFFFF\n现代UI强调色=FFEEAA",
        );
        for name in ["WinUI 3", "MahApps.Metro", "WPFDevelopers", "Rubyer WPF"] {
            cfg.set("界面风格", name);
            let s = Style::read(&cfg, 144);
            for (bg, ink) in [
                (s.bg, s.on_bg),
                (s.bg, s.hint),
                (s.surface, s.fg),
                (s.surface, s.subtle),
                (s.hover, s.subtle),
                (s.accent, s.on_accent),
            ] {
                assert!(palette::contrast(bg, ink) >= 4.5, "{name}");
            }
        }
    }

    #[test]
    fn toolbar_shrinks_both_fields_before_overflow_and_restores_hidden_buttons() {
        let cfg = Config::from_text("[基础配置]\n分组按钮布局=多行模式");
        let data = Model::new(&cfg, vec![]);
        let mut v = View::toolbar(Style::read(&cfg, 96));
        v.measure(&data, true);
        v.tabs = vec![Area::new(0, 0, 40, 0); 3];
        let h = v.minimum().1;
        let y = h / 2;
        let exact = 2 * 8 + 2 * 88 + 4 + 3 * (4 + 40);
        v.resize(exact + 100, h);
        let wide = (v.layout.search.w, v.layout.active_path.w);
        v.resize(exact, h);
        assert!(v.layout.search.w < wide.0 && v.layout.active_path.w < wide.1);
        assert_eq!(v.overflow_start(), 3);
        assert!(
            v.hit(POINT {
                x: v.anchor_x(Some(2)),
                y
            }) == Hit::Button(2)
        );
        assert!(
            v.hit(POINT {
                x: v.anchor_x(None),
                y
            }) == Hit::Edit
        );
        assert!(
            v.hit(POINT {
                x: v.layout.active_path.x,
                y
            }) == Hit::Empty
        );
        assert!(v.frame_hit(POINT { x: 0, y }).is_none());
        v.resize(exact - 1, h);
        assert_eq!(v.overflow_start(), 2);
        assert!(
            v.hit(POINT {
                x: v.anchor_x(Some(1)),
                y
            }) == Hit::Button(1)
        );
        assert!(
            v.hit(POINT {
                x: v.anchor_x(Some(2)),
                y
            }) == Hit::Overflow
        );
        v.resize(v.minimum().0, h);
        assert_eq!(v.overflow_start(), 0);
        assert_eq!(v.anchor_x(Some(0)), v.anchor_x(Some(2)));
        assert!(
            v.hit(POINT {
                x: v.anchor_x(Some(0)),
                y
            }) == Hit::Overflow
        );
        v.resize(exact, h);
        assert!(
            v.hit(POINT {
                x: v.anchor_x(Some(2)),
                y
            }) == Hit::Button(2)
        );
    }

    #[test]
    fn short_labels_disambiguate_aliases_without_changing_navigation_or_search() {
        let mut cfg = Config::from_text(
            "[基础配置]\n只显示文件夹名=开启\n文件夹名显示在前=开启\n启用ev进行搜索=关闭",
        );
        let rows = vec![
            Entry {
                path: r"C:\work\one".into(),
                alias: "项目".into(),
            },
            Entry::plain("D:/team/项目/".into()),
            Entry::plain(r"E:\".into()),
        ];
        let mut data = Model::new(&cfg, vec![("当前打开".into(), rows)]);
        for mode in palette::STYLES {
            cfg.set("界面风格", mode);
            for mut v in [
                View::new(Style::read(&cfg, 96)),
                View::dropdown(Style::read(&cfg, 96)),
            ] {
                v.measure(&data, true);
                assert_eq!(v.column, 0);
                assert!(!v.style.names);
                for (i, expected) in ["项目", "项目 (2)", r"E:\"].into_iter().enumerate() {
                    assert_eq!(v.labels.get(i, data.get(i).unwrap(), &v.style).0, expected);
                }
            }
        }
        data.selected = Some(1);
        assert_eq!(data.path(), Some("D:/team/项目/"));
        data.changed("work".into());
        data.search();
        assert_eq!(data.path(), Some(r"C:\work\one"));
        assert_eq!(data.active_path(), Some(r"C:\work\one"));
    }

    #[test]
    fn toolbar_preserves_the_active_alias_and_does_not_repeat_roots() {
        let mut cfg = Config::from_text("[基础配置]\n文件夹名显示在前=开启");
        let rows = vec![
            Entry {
                path: r"D:\one".into(),
                alias: "项目".into(),
            },
            Entry::plain(r"E:\".into()),
        ];
        let mut data = Model::new(&cfg, vec![("当前打开".into(), rows)]);
        data.selected = Some(1);
        for (only, expected) in [("关闭", r"项目  ·  D:\one"), ("开启", "项目")] {
            cfg.set("只显示文件夹名", only);
            let mut v = View::toolbar(Style::read(&cfg, 96));
            v.measure(&data, true);
            assert_eq!(
                v.labels.get(0, data.active_entry().unwrap(), &v.style).0,
                expected
            );
        }
        let root = data.get(1).unwrap();
        assert_eq!(root.label(false, true, &mut HashMap::new()), r"E:\");
    }

    #[test]
    fn classic_extent_tracks_icon_and_capped_heading_at_high_dpi() {
        let mut cfg = Config::from_text(
            "[基础配置]\n界面风格=经典\n文件夹名显示在前=开启\n名称列最大宽度=40",
        );
        let data = Model::new(
            &cfg,
            vec![(
                "当前打开".into(),
                vec![Entry::plain(r"D:\Long folder name".into())],
            )],
        );
        let mut with = View::dropdown(Style::read(&cfg, 144));
        with.measure(&data, true);
        cfg.set("是否加载图标", "关闭");
        let mut without = View::dropdown(Style::read(&cfg, 144));
        without.measure(&data, true);
        assert_eq!(with.column, 60);
        assert_eq!(with.column, without.column);
        assert!(with.extent > without.extent);
        assert_eq!(with.extent - without.extent, with.style.icon_space());
    }

    #[test]
    fn rounded_windows_blend_all_four_corners_at_fractional_scales() {
        for name in palette::STYLES {
            let cfg = Config::from_text(&format!(
                "[基础配置]\n界面风格={name}\n配色主题=晴海\n深浅主题切换=浅色"
            ));
            let data = Model::new(&cfg, vec![]);
            for dpi in [96, 120, 144, 168, 192] {
                let mut view = View::new(Style::read(&cfg, dpi));
                let (w, h) = (view.style.px(301), view.style.px(387));
                view.measure(&data, true);
                view.resize(w, h);
                assert!(view.render(&data, false, false, true));
                let (_, _, opacity) = view.compose(true).unwrap();
                if matches!(name, "经典" | "MahApps.Metro") {
                    assert!(opacity.is_none());
                    continue;
                }
                let pixels = view.canvas.bits();
                let alpha = |x: i32, y: i32| pixels[(x + y * w) as usize] >> 24;
                assert_eq!(alpha(0, 0), 0, "{name} {dpi}");
                assert_eq!(alpha(w / 2, h / 2), 255);
                let mut partial = false;
                for y in 0..dpi as i32 / 6 {
                    for x in 0..dpi as i32 / 6 {
                        let a = alpha(x, y);
                        assert_eq!(
                            [a; 3],
                            [
                                alpha(w - x - 1, y),
                                alpha(x, h - y - 1),
                                alpha(w - x - 1, h - y - 1)
                            ],
                            "{name} {dpi}"
                        );
                        if a > 0 && a < 255 {
                            partial = true;
                            let color = pixels[(x + y * w) as usize];
                            assert!(
                                [0, 8, 16].iter().all(|shift| ((color >> shift) & 255) <= a),
                                "{name} non-premultiplied fringe"
                            );
                        }
                    }
                }
                assert!(partial, "{name} {dpi}: binary window corner");
            }
        }
    }

    #[test]
    fn dropdown_uses_scaled_preferences_and_reserves_both_scrollbars_for_one_tall_row() {
        let mut cfg = Config::from_text("[基础配置]\n界面风格=经典\n窗口初始宽度=220\n窗口初始高度=160\n窗口文本行距=200\n启用ev进行搜索=关闭");
        let rows = (0..4)
            .map(|i| Entry::plain(format!(r"D:\{}\{i}", "project".repeat(12))))
            .collect();
        let mut data = Model::new(&cfg, vec![("当前打开".into(), rows)]);
        data.changed("project".into());
        data.search();
        let mut v = View::dropdown(Style::read(&cfg, 144));
        v.measure(&data, true);
        let size = v.dropdown_size();
        assert_eq!(size.cx, 330);
        let r = Area::new(0, 0, size.cx, size.cy);
        assert!(v.set_callout(r.rect(), 150, true));
        assert_eq!(v.page(), 1);
        assert_eq!(v.layout.list.h, 300);
        assert!(v.layout.bars.iter().all(Option::is_some));
        assert!(v.layout.foot.h > 0);

        cfg.set("窗口初始宽度", "900");
        cfg.set("窗口初始高度", "750");
        let mut wide = View::dropdown(Style::read(&cfg, 144));
        wide.measure(&data, true);
        let size = wide.dropdown_size();
        assert_eq!(size.cx, 1350);
        assert!(size.cy <= 1125 && size.cy > 900);
    }

    #[test]
    fn dropdown_fits_whole_rows_and_scrolls_without_toolbar_hits() {
        for mode in palette::STYLES {
            let cfg = Config::from_text(&format!("[基础配置]\n界面风格={mode}"));
            let mut v = View::dropdown(Style::read(&cfg, 96));
            let mut m = Model::new(&cfg, vec![]);
            v.measure(&m, true);
            let empty = v.dropdown_size();
            let rect = |sz: SIZE| Area::new(0, 0, sz.cx, sz.cy).rect();
            assert!(v.set_callout(rect(empty), 100, false));
            let p = POINT {
                x: empty.cx / 2,
                y: empty.cy / 2,
            };
            assert!(v.hit(p) == Hit::Empty);
            assert!(v.frame_hit(POINT { x: 0, y: 0 }).is_none());
            let entries = (0..100)
                .map(|i| Entry {
                    path: format!(r"C:\{i}"),
                    alias: String::new(),
                })
                .collect();
            m.update(&cfg, vec![("当前打开".into(), entries)]);
            v.measure(&m, true);
            let size = v.dropdown_size();
            assert!(size.cy > empty.cy && size.cy <= 360);
            assert!(v.set_callout(rect(size), 100, false));
            assert_eq!(v.layout.list.h, v.page() * v.layout.row);
            assert!(v.hit(p) == Hit::Row(0));
            v.reveal(99);
            assert!(
                v.hit(POINT {
                    x: p.x,
                    y: size.cy - 6
                }) == Hit::Row(99)
            );
        }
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
