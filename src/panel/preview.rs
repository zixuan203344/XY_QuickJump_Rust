use super::*;

const PROPERTY: *const u16 = w!("XYQuickJump.AppearancePreview");
const INSET: *const u16 = w!("XYQuickJump.PreviewInset");
pub(super) const DOCK: u32 = WM_APP + 50;

pub(super) struct Dock {
    pub owner: HWND,
    pub width: i32,
    pub height: i32,
}

// All coordinates are in the work area of the monitor containing the largest
// part of the settings window. Adjacent monitors must not affect side selection.
fn placement(work: RECT, owner: RECT, width: i32, height: i32, gap: i32) -> Option<RECT> {
    let left = owner.left - work.left;
    let right = work.right - owner.right;
    let available = left.max(right) - gap;
    if available <= 0 {
        return None;
    }
    let w = width.min(available);
    let h = height.min(work.bottom - work.top);
    let x = if right >= left {
        owner.right + gap
    } else {
        owner.left - gap - w
    };
    let y = owner.top.clamp(work.top, work.bottom - h);
    Some(RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    })
}

impl Dock {
    pub(super) unsafe fn place(&self, ui: &Ui) {
        if IsIconic(self.owner) != 0 {
            return;
        }
        let work = position::work_area(MonitorFromWindow(self.owner, MONITOR_DEFAULTTONEAREST));
        let mut owner = RECT::default();
        GetWindowRect(self.owner, &mut owner);
        let dpi = GetDpiForWindow(self.owner);
        let px = |n: i32| (n * dpi as i32 + 48) / 96;
        let mut size = RECT {
            right: px(self.width),
            bottom: px(self.height),
            ..Default::default()
        };
        let flags = ui.view.borrow().style.flags();
        AdjustWindowRectExForDpi(&mut size, flags, 0, WS_EX_TOOLWINDOW, dpi);
        let width = size.right - size.left;
        let height = size.bottom - size.top;
        let gap = px(4);
        let space = (owner.left - work.left).max(work.right - owner.right) - gap;
        let mut client = RECT::default();
        GetClientRect(self.owner, &mut client);
        let inset = if space < width.min(px(220)) {
            (client.right - px(crate::settings::WIDTH)).clamp(0, width + px(16))
        } else {
            0
        };
        let r = if inset > gap && inset - gap > space {
            // With a maximized owner there is no exterior space. Reserve an
            // internal right column, leaving the footer and input fields clear.
            let mut p = POINT {
                x: client.right - inset,
                y: px(12),
            };
            ClientToScreen(self.owner, &mut p);
            SetPropW(self.owner, INSET, inset as _);
            RECT {
                left: p.x,
                top: p.y,
                right: p.x + inset - px(8).min(inset - 1),
                bottom: p.y + height.min(client.bottom - px(80)),
            }
        } else {
            RemovePropW(self.owner, INSET);
            let Some(r) = placement(work, owner, width, height, gap) else {
                ShowWindow(ui.hwnd, SW_HIDE);
                return;
            };
            r
        };
        SetWindowPos(
            ui.hwnd,
            null_mut(),
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_SHOWWINDOW,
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
        let mut groups: Groups = ["当前打开", "常用路径", "历史打开", "全部路径", "do收藏夹"]
            .into_iter()
            .map(|name| (name.to_owned(), Vec::new()))
            .collect();
        for i in 1..=5 {
            if cfg.on(&format!("常用路径开关{i}"), false) {
                groups.push((
                    cfg.get(&format!("常用路径名称{i}"), &format!("常用{i}"))
                        .to_owned(),
                    Vec::new(),
                ));
            }
        }
        let active = groups
            .iter()
            .position(|(name, _)| name.eq_ignore_ascii_case(cfg.get("初始文本框内容", "当前打开")))
            .unwrap_or(0);
        groups[active].1 = rows.into_iter().map(|p| Entry::plain(p.into())).collect();
        if groups[4].1.is_empty() {
            groups[4].1.push(Entry::plain(r"D:\收藏夹".into()));
        }
        let panel = Panel::create(owner, false, cfg, groups, true)?;
        panel.ui.data.borrow_mut().selected = Some(1);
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
        !GetPropW(owner, PROPERTY).is_null()
    }
    pub unsafe fn inset(owner: HWND) -> i32 {
        GetPropW(owner, INSET) as i32
    }

    pub unsafe fn dock(owner: HWND) {
        let preview = GetPropW(owner, PROPERTY);
        if !preview.is_null() {
            SendMessageW(preview, DOCK, 0, 0);
        }
    }

    pub fn update(&self, change: impl FnOnce(&mut Config)) {
        let ui = &self.panel.ui;
        change(&mut ui.data.borrow_mut().cfg);
        ui.restyle(unsafe { GetDpiForWindow(self.owner) });
        unsafe {
            Self::dock(self.owner);
        }
        ui.redraw();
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
