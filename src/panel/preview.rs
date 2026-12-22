use super::*;
use position::{fit, outer_size, scale};

pub(crate) const PROPERTY: *const u16 = w!("XYJump.AppearancePreview");
pub(crate) const MENU: *const u16 = w!("XYJump.MenuPreview");
pub(crate) const INSET: *const u16 = w!("XYJump.PreviewInset");
pub(crate) const LEFT_INSET: *const u16 = w!("XYJump.PreviewLeftInset");
pub(crate) const DOCK: u32 = WM_APP + 50;

pub(super) struct Dock {
    pub owner: HWND,
    pub size: Cell<SIZE>,
}

// All coordinates are in the work area of the monitor containing the largest
// part of the settings window. Adjacent monitors must not affect side selection.
fn placement(work: RECT, owner: RECT, width: i32, height: i32, gap: i32) -> Option<RECT> {
    let mut side = work;
    let left = owner.left - work.left;
    let right = work.right - owner.right;
    let x = if right >= left || right >= width + gap {
        side.left = (owner.right + gap).max(work.left);
        side.left
    } else {
        side.right = (owner.left - gap).min(work.right);
        side.right - width
    };
    fit(
        side,
        POINT { x, y: owner.top },
        SIZE {
            cx: width,
            cy: height,
        },
    )
}

// The settings layout can use a smaller scale than the monitor on narrow screens.
// Only the settings' surplus client width belongs to an inset preview.
pub(crate) fn layout(
    work: RECT,
    owner: RECT,
    client: RECT,
    size: SIZE,
    dpi: u32,
    settings_scale: u32,
    maximized: bool,
) -> Option<(RECT, i32)> {
    let px = |n| scale(n, 96, dpi);
    let outside = placement(work, owner, size.cx, size.cy, px(4));
    let available = outside.map_or(0, |r| r.right - r.left);
    if !maximized && available >= px(220).min(size.cx) {
        return outside.map(|r| (r, 0));
    }

    let form_px = |n| scale(n, 96, settings_scale);
    let right = work.right.min(client.right);
    let column = RECT {
        left: (right - size.cx - px(16))
            .max(client.left + form_px(crate::popup::SETTINGS_WIDTH))
            .max(work.left),
        top: (client.top + form_px(12)).max(work.top),
        right: right - px(8),
        bottom: (client.bottom - form_px(68)).min(work.bottom),
    };
    let start = POINT {
        x: column.left,
        y: column.top,
    };
    if let Some(r) = fit(column, start, size) {
        if maximized || r.right - r.left > available {
            return Some((r, client.right - r.left));
        }
    }
    outside.map(|r| (r, 0))
}

// The standalone menu uses the panel layout reflected about the vertical axis,
// including its reserved column when the settings window is maximized.
pub(crate) fn menu_layout(
    work: RECT,
    owner: RECT,
    client: RECT,
    size: SIZE,
    dpi: u32,
    settings_scale: u32,
    maximized: bool,
) -> Option<(RECT, i32)> {
    let mirror = |r: RECT| RECT {
        left: -r.right,
        right: -r.left,
        ..r
    };
    layout(
        mirror(work),
        mirror(owner),
        mirror(client),
        size,
        dpi,
        settings_scale,
        maximized,
    )
    .map(|(r, inset)| (mirror(r), inset))
}

#[derive(Clone, Copy)]
pub(crate) enum Surface {
    Menu,
    Panel,
}
// Both preview hosts use the same decision about which sides have room.
// When maximized, split only the surplus width, never the form's minimum.
pub(crate) fn split_layout(
    work: RECT,
    owner: RECT,
    client: RECT,
    size: SIZE,
    dpi: u32,
    scale_form: u32,
    surface: Surface,
) -> Option<(RECT, i32)> {
    let left = matches!(surface, Surface::Menu);
    let px = |n| scale(n, 96, dpi);
    let gap = px(6);
    let outside = [owner.left - work.left - gap, work.right - owner.right - gap];
    let min = px(176);
    let needed = outside.iter().filter(|&&w| w < min).count() as i32;
    let free =
        (client.right - client.left - scale(crate::popup::SETTINGS_WIDTH, 96, scale_form)).max(0);
    if needed > 0 && free < needed * (min + 2 * gap) {
        return None;
    }
    let available = outside[usize::from(!left)];
    let inside = available < min;
    let width = size.cx.min(if inside {
        free / needed - 2 * gap
    } else {
        available
    });
    let (x, y, limit) = if inside {
        let x = if left {
            client.left + gap
        } else {
            client.right - gap - width
        };
        (
            x,
            client.top + gap,
            RECT {
                top: client.top + gap,
                bottom: client.bottom - px(65),
                ..work
            },
        )
    } else {
        (
            if left {
                owner.left - gap - width
            } else {
                owner.right + gap
            },
            owner.top,
            work,
        )
    };
    let r = fit(
        limit,
        POINT { x, y },
        SIZE {
            cx: width,
            cy: size.cy,
        },
    )?;
    Some((r, if inside { width + 2 * gap } else { 0 }))
}

// Only overlap settings when the user explicitly requests a negative gap.
fn toolbar_layout(work: RECT, owner: RECT, height: i32, dpi: u32, offset: POINT) -> Option<RECT> {
    let r = position::toolbar_rect(work, owner, height, dpi, offset)?;
    (offset.y < 0 || r.bottom <= owner.top || r.top >= owner.bottom).then_some(r)
}

impl Dock {
    unsafe fn side_layout(
        &self,
        ui: &Ui,
        work: RECT,
        owner: RECT,
        dpi: u32,
    ) -> Option<(RECT, i32)> {
        let mut client = RECT::default();
        let mut p = POINT::default();
        if GetClientRect(self.owner, &mut client) == 0 || ClientToScreen(self.owner, &mut p) == 0 {
            return None;
        }
        OffsetRect(&mut client, p.x, p.y);
        let settings_scale = GetWindowLongPtrW(self.owner, GWLP_USERDATA) as u32;
        let requested = self.size.get();
        let size = outer_size(
            SIZE {
                cx: scale(requested.cx, 96, dpi),
                cy: scale(requested.cy, 96, dpi),
            },
            ui.view.borrow().style.flags(),
            dpi,
        );
        if !GetPropW(self.owner, MENU).is_null() {
            if let Some(pair) = split_layout(
                work,
                owner,
                client,
                size,
                dpi,
                settings_scale,
                Surface::Panel,
            ) {
                return Some(pair);
            }
        }
        layout(
            work,
            owner,
            client,
            size,
            dpi,
            settings_scale,
            IsZoomed(self.owner) != 0,
        )
    }

    pub(super) unsafe fn place(&self, ui: &Ui) {
        if IsIconic(self.owner) != 0 {
            return;
        }
        let work = position::work_area(MonitorFromWindow(self.owner, MONITOR_DEFAULTTONEAREST));
        let dpi = GetDpiForWindow(self.owner);
        if ui.view.borrow().style.dpi != dpi {
            ui.restyle(dpi);
        }
        let placement = if ui.view.borrow().is_toolbar() {
            let owner = position::bounds(self.owner);
            let height = ui.view.borrow().minimum().1;
            let offset = position::toolbar_offset(&ui.data.borrow().cfg);
            toolbar_layout(work, owner, height, dpi, offset).map(|r| (r, 0))
        } else {
            let mut owner = RECT::default();
            if GetWindowRect(self.owner, &mut owner) == 0 {
                return;
            }
            self.side_layout(ui, work, owner, dpi)
        };
        let Some((r, inset)) = placement else {
            RemovePropW(self.owner, INSET);
            ShowWindow(ui.hwnd, SW_HIDE);
            return;
        };
        if inset == 0 {
            RemovePropW(self.owner, INSET);
        } else if SetPropW(self.owner, INSET, inset as _) == 0 {
            ShowWindow(ui.hwnd, SW_HIDE);
            return;
        }
        SetWindowPos(
            ui.hwnd,
            null_mut(),
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_SHOWWINDOW | SWP_NOSENDCHANGING,
        );
    }
}

// This wrapper deliberately exposes no navigation, keyboard or search methods.
pub struct Preview {
    panel: Panel,
    owner: HWND,
}

impl Preview {
    pub fn new(owner: HWND, cfg: &Config) -> Result<Self> {
        let rows = [
            r"C:\Users\Public\Documents",
            r"D:\项目\快速跳转",
            r"D:\设计\图标素材",
            r"C:\Users\Public\Pictures",
            r"D:\工作\本月报表",
            r"E:\资料\参考文档",
            r"D:\归档\2026",
        ];
        let rows = rows.into_iter().map(|p| Entry::plain(p.into())).collect();
        let (groups, source) = sample_groups(cfg, rows);
        let panel = Panel::create(owner, false, cfg, groups, true)?;
        let mut data = panel.ui.data.borrow_mut();
        let switched = data.active != source;
        if switched {
            move_samples(&mut data, source);
            data.search();
        }
        data.selected = Some(1);
        drop(data);
        if switched {
            panel.ui.refresh(true);
        }
        unsafe {
            ensure!(
                SetPropW(owner, PROPERTY, panel.hwnd()) != 0,
                "无法关联外观预览"
            );
            Self::dock(owner);
        }
        Ok(Self { panel, owner })
    }

    pub unsafe fn attached(owner: HWND) -> bool {
        !GetPropW(owner, PROPERTY).is_null() || !GetPropW(owner, MENU).is_null()
    }
    pub unsafe fn left_inset(owner: HWND) -> i32 {
        GetPropW(owner, LEFT_INSET) as i32
    }
    pub unsafe fn inset(owner: HWND) -> i32 {
        Self::left_inset(owner) + GetPropW(owner, INSET) as i32
    }

    pub unsafe fn dock(owner: HWND) {
        // The menu uses the panel's final rectangle when both previews are open.
        for property in [PROPERTY, MENU] {
            let preview = GetPropW(owner, property);
            if !preview.is_null() {
                SendMessageW(preview, DOCK, 0, 0);
            }
        }
    }

    pub fn update(&self, key: &str, change: impl FnOnce(&mut Config)) {
        let ui = &self.panel.ui;
        let mut data = ui.data.borrow_mut();
        change(&mut data.cfg);
        let button = key
            .strip_prefix("自定义_")
            .map(|name| name.trim_end_matches("_文本"));
        let groups_changed = key == "初始文本框内容"
            || key.starts_with("常用路径名称")
            || key.starts_with("常用路径开关");
        let buttons_changed = button.is_some() || groups_changed || key == "DO的收藏夹";
        if buttons_changed {
            refresh_samples(&mut data, groups_changed);
        }
        if matches!(key, "窗口初始宽度" | "窗口初始高度") {
            let follow = Follow::new(self.owner, &data.cfg);
            if let Some(dock) = &ui.preview {
                dock.size.set(SIZE {
                    cx: follow.width,
                    cy: follow.height,
                });
            }
        }
        drop(data);
        if buttons_changed || key == "分组按钮布局" {
            ui.refresh(button.is_none());
            // The preview cannot be scrolled by hand. Reveal the button being edited.
            if let Some(name) = button {
                let data = ui.data.borrow();
                if let Some(i) = data.buttons.iter().position(|b| match b.command {
                    Command::Group(g) => data.groups[g].0 == name,
                    Command::Paste => name == "粘贴",
                    Command::More => name == "更多",
                }) {
                    ui.view.borrow_mut().reveal_tab(i);
                }
            }
        } else {
            ui.restyle(unsafe { GetDpiForWindow(self.owner) });
        }
        unsafe {
            Self::dock(self.owner);
        }
        ui.redraw();
    }
}

fn sample_groups(cfg: &Config, rows: Vec<Entry>) -> (Groups, usize) {
    let mut groups: Groups = ["当前打开", "常用路径", "历史打开", "全部路径", "do收藏夹"]
        .into_iter()
        .map(|name| (name.to_owned(), Vec::new()))
        .collect();
    for i in custom_slots(cfg) {
        let name = cfg
            .get(&format!("常用路径名称{i}"), &format!("常用{i}"))
            .to_owned();
        groups.push((name, Vec::new()));
    }
    let initial = cfg.get("初始文本框内容", "当前打开");
    let active = groups
        .iter()
        .position(|(name, _)| name.eq_ignore_ascii_case(initial))
        .unwrap_or(0);
    // The toolbar reads the active manager path from 当前打开 regardless of
    // which group supplies the preview rows. DO also needs a row for its tab.
    if active != 0 {
        groups[0].1.push(rows[0].clone());
    }
    if active != 4 {
        groups[4].1.push(Entry::plain(r"D:\收藏夹".into()));
    }
    groups[active].1 = rows;
    (groups, active)
}

fn move_samples(data: &mut Model, source: usize) {
    let rows = std::mem::take(&mut data.groups[source].1);
    if matches!(source, 0 | 4) {
        data.groups[source].1.push(rows[0].clone());
    }
    data.groups[data.active].1 = rows;
}

fn refresh_samples(data: &mut Model, groups_changed: bool) {
    let source = if groups_changed {
        let rows = std::mem::take(&mut data.groups[data.active].1);
        let (groups, source) = sample_groups(&data.cfg, rows);
        data.groups = groups;
        source
    } else {
        data.active
    };
    data.buttons = model::buttons(&data.cfg, &data.groups);
    data.active = model::visible_group(&data.buttons, source);
    if source != data.active {
        move_samples(data, source);
    }
    if groups_changed || source != data.active {
        data.search();
        data.selected = Some(1);
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        unsafe {
            RemovePropW(self.owner, PROPERTY);
            RemovePropW(self.owner, INSET);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_sample_groups_keeps_the_manager_path_and_selected_row() {
        let cfg = Config::from_text(
            "[基础配置]\n初始文本框内容=历史打开\n常用路径开关3=1\n常用路径名称3=项目",
        );
        let rows = vec![
            Entry::plain(r"C:\current".into()),
            Entry::plain(r"D:\work".into()),
        ];
        let (groups, _) = sample_groups(&cfg, rows);
        let mut data = Model::new(&cfg, groups);
        assert_eq!(data.active_path(), Some(r"C:\current"));
        for name in ["do收藏夹", "当前打开", "项目", "常用路径", "当前打开"] {
            data.cfg.set("初始文本框内容", name);
            refresh_samples(&mut data, true);
            assert_eq!(data.groups[data.active].0, name);
            assert_eq!(data.active_path(), Some(r"C:\current"));
            assert_eq!(data.path(), Some(r"D:\work"));
            assert_eq!(data.len(), 2);
        }
        for name in ["当前打开", "常用路径", "历史打开", "全部路径", "do收藏夹"]
        {
            data.cfg.set(&format!("自定义_{name}"), "关闭");
            refresh_samples(&mut data, false);
            assert_eq!(data.active_path(), Some(r"C:\current"));
            assert_eq!(data.path(), Some(r"D:\work"));
            assert_ne!(data.groups[data.active].0, name);
        }
        // The custom tab is still enabled independently of the main 常用 button.
        assert_eq!(data.groups[data.active].0, "项目");
    }

    #[test]
    fn opposite_previews_use_only_the_current_monitor_and_surplus_width() {
        let work = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1040,
        };
        let centered = RECT {
            left: -1350,
            top: 120,
            right: -570,
            bottom: 720,
        };
        for dpi in [96, 144] {
            let size = SIZE { cx: 510, cy: 500 };
            let (left, l) =
                split_layout(work, centered, centered, size, dpi, dpi, Surface::Menu).unwrap();
            let (right, r) =
                split_layout(work, centered, centered, size, dpi, dpi, Surface::Panel).unwrap();
            assert!(left.left >= work.left && left.right < centered.left);
            assert!(right.left > centered.right && right.right <= work.right);
            assert_eq!(l + r, 0);
            let (left, l) = split_layout(work, work, work, size, dpi, dpi, Surface::Menu).unwrap();
            let (right, r) =
                split_layout(work, work, work, size, dpi, dpi, Surface::Panel).unwrap();
            assert!(l > 0 && r > 0 && left.right <= work.left + l && right.left >= work.right - r);
            assert!(work.right - work.left - l - r >= scale(crate::popup::SETTINGS_WIDTH, 96, dpi));
        }
    }

    #[test]
    fn single_previews_prefer_their_side_and_fall_back_at_the_screen_edge() {
        let work = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1040,
        };
        let size = SIZE { cx: 300, cy: 430 };
        for x in [-1500, -1200] {
            let owner = RECT {
                left: x,
                right: x + 800,
                top: 150,
                bottom: 750,
            };
            assert!(
                menu_layout(work, owner, owner, size, 96, 96, false)
                    .unwrap()
                    .0
                    .right
                    < owner.left
            );
            assert!(
                layout(work, owner, owner, size, 96, 96, false)
                    .unwrap()
                    .0
                    .left
                    > owner.right
            );
        }
        let edge = RECT {
            right: -1100,
            ..work
        };
        assert!(
            menu_layout(work, edge, edge, size, 96, 96, false)
                .unwrap()
                .0
                .left
                > edge.right
        );
        let (r, inset) = menu_layout(work, work, work, size, 96, 96, true).unwrap();
        assert!(r.left >= work.left && r.right == work.left + inset && inset > 0);
    }

    #[test]
    fn toolbar_preview_uses_the_same_signed_gap_above_and_below() {
        let work = RECT {
            left: -1600,
            top: -960,
            right: 0,
            bottom: -40,
        };
        let owner = RECT {
            left: -1400,
            top: -800,
            right: -400,
            bottom: -180,
        };
        let place = |y| toolbar_layout(work, owner, 48, 144, POINT { x: -9, y }).unwrap();
        assert_eq!(place(0).top, owner.bottom);
        let r = place(10);
        assert_eq!((r.left, r.top, r.right), (-1414, -165, -414));
        assert_eq!(place(-10).top, owner.bottom - 15);
        let low = RECT {
            bottom: -50,
            ..owner
        };
        for (y, gap) in [(0, 0), (10, 15), (-10, -15)] {
            let r = toolbar_layout(work, low, 48, 144, POINT { x: 0, y }).unwrap();
            assert_eq!(r.bottom, low.top - gap);
        }
    }

    #[test]
    fn toolbar_preview_hides_rather_than_covering_settings_when_neither_edge_fits() {
        let work = RECT {
            left: -1280,
            top: -800,
            right: 0,
            bottom: -40,
        };
        let mut owner = RECT {
            left: -1100,
            top: -710,
            right: -300,
            bottom: -50,
        };
        let r = toolbar_layout(work, owner, 48, 96, POINT::default()).unwrap();
        assert_eq!((r.left, r.right), (owner.left, owner.right));
        assert!(r.bottom <= owner.top);
        owner.top = -780;
        assert!(toolbar_layout(work, owner, 48, 96, POINT::default()).is_none());
        assert!(toolbar_layout(work, work, 48, 96, POINT::default()).is_none());
    }

    #[test]
    fn maximized_preview_reserves_a_column_in_scaled_settings_not_monitor_units() {
        let work = RECT {
            left: -1280,
            top: -920,
            right: 0,
            bottom: -40,
        };
        let client = RECT { top: -880, ..work };
        let size = SIZE { cx: 600, cy: 720 };
        let (r, inset) = layout(work, work, client, size, 192, 144, true).unwrap();
        assert_eq!((r.left, r.right, inset), (-158, -16, 158));
        assert_eq!((r.top, r.bottom), (-862, -142));
        assert_eq!(client.right - inset, r.left);
    }

    #[test]
    fn inset_clips_to_the_visible_client_and_keeps_the_footer_clear() {
        let work = RECT {
            left: 40,
            top: 48,
            right: 1200,
            bottom: 768,
        };
        let owner = RECT {
            left: 10,
            top: -40,
            right: 1300,
            bottom: 700,
        };
        let client = RECT {
            left: 18,
            top: -10,
            right: 1292,
            bottom: 692,
        };
        let size = SIZE { cx: 360, cy: 1200 };
        let (r, inset) = layout(work, owner, client, size, 120, 120, false).unwrap();
        assert_eq!((r.left, r.top, r.right, r.bottom), (953, 48, 1190, 607));
        assert_eq!(inset, 339);
    }

    #[test]
    fn no_space_never_creates_an_empty_or_overlapping_preview() {
        let work = RECT {
            left: 0,
            top: -640,
            right: 748,
            bottom: 0,
        };
        let size = SIZE { cx: 300, cy: 360 };
        assert!(layout(work, work, work, size, 96, 96, true).is_none());
        let short = RECT {
            right: 1440,
            bottom: -600,
            ..work
        };
        assert!(layout(short, short, short, size, 96, 96, true).is_none());
    }

    #[test]
    fn dock_uses_monitor_local_space_and_clamps_to_work_area() {
        let work = RECT {
            left: -1920,
            top: -150,
            right: 0,
            bottom: 890,
        };
        let mut settings = RECT {
            left: -1860,
            top: -140,
            right: -1100,
            bottom: 360,
        };
        let r = placement(work, settings, 300, 410, 4).unwrap();
        assert_eq!((r.left, r.right, r.top), (-1096, -796, -140));
        settings = RECT {
            left: -800,
            top: 600,
            right: -40,
            bottom: 1100,
        };
        let r = placement(work, settings, 300, 410, 4).unwrap();
        assert_eq!((r.left, r.right, r.bottom), (-1104, -804, 890));
        let work = RECT {
            left: 1920,
            top: 40,
            right: 2944,
            bottom: 768,
        };
        settings = RECT {
            left: 2052,
            top: 0,
            right: 2812,
            bottom: 500,
        };
        let r = placement(work, settings, 300, 900, 4).unwrap();
        assert_eq!((r.left, r.right, r.top, r.bottom), (2816, 2944, 40, 768));
    }
}
