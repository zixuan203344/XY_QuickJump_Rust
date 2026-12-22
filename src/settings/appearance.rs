use super::*;
use palette::{Scope, MENU, PANEL};
use std::{borrow::Cow, time::Instant};

#[derive(Default)]
pub(super) struct Controls {
    hint: HWND,
    secondary: HWND,
    common_children: usize,
    common_fields: usize,
}

fn hint(scope: Scope) -> &'static str {
    match scope {
        Scope::Panel => "只调整右侧跳转窗口，左侧快捷菜单保留独立外观。",
        Scope::Menu => "只调整左侧 Ctrl+G 快捷菜单，右侧跳转窗口保持不变。",
        Scope::Linked => "菜单跟随跳转窗口的风格、明暗、配色与字体。退出联动会恢复菜单独立方案。",
    }
}

fn secondary_label(menu: bool) -> &'static str {
    if menu {
        "路径文字色"
    } else {
        "列表底色"
    }
}

pub(super) const SLIDE_TIMER: usize = 2;
const DURATION: f32 = 0.17;

pub(super) struct Slide {
    start: Option<Instant>,
    from: [i32; 3],
    to: [i32; 3],
}

fn positions(scope: Scope) -> [i32; 3] {
    std::array::from_fn(|i| if i == scope as usize { 256 } else { 0 })
}

fn interpolate(from: [i32; 3], to: [i32; 3], t: f32) -> [i32; 3] {
    let eased = t * t * (3.0 - 2.0 * t);
    std::array::from_fn(|i| from[i] + ((to[i] - from[i]) as f32 * eased).round() as i32)
}

pub(super) const EDIT_MENU: i32 = 183;
pub(super) const FILLING: *const u16 = w!("XYJump.FillingAppearance");

// Apply owns both profiles, including edits made before switching the visible
// controls. Never copy shortcuts, menu contents or other pages from the draft.
pub(super) fn project(saved: &Config, draft: &Config) -> Config {
    let mut out = saved.clone();
    for key in PANEL
        .keys()
        .chain(MENU.keys())
        .chain(palette::Interface::ALL.map(|style| style.opacity().0))
        .chain([
            palette::SCOPE,
            "彩虹外框",
            "彩虹外框速度",
            "彩虹外框粗细",
            "菜单行内留白",
            "菜单名称列宽",
        ])
    {
        out.copy_setting(draft, key, false);
    }
    out
}

impl Form {
    // A rapid change starts at the current positions, not the old endpoints.
    pub(super) unsafe fn take_switch_positions(&mut self) -> Option<[i32; 3]> {
        if self.slide.take().is_some() {
            KillTimer(self.hwnd, SLIDE_TIMER);
        }
        if self.page != Page::Appearance
            || self.search.active()
            || GetDlgItem(self.hwnd, LOOK).is_null()
        {
            return None;
        }
        Some(std::array::from_fn(|i| {
            GetWindowLongPtrW(GetDlgItem(self.hwnd, LOOK + i as i32), GWLP_USERDATA) as i32
        }))
    }

    unsafe fn show_positions(&self, values: [i32; 3]) {
        for (id, value) in LOOKS.zip(values) {
            let button = GetDlgItem(self.hwnd, id);
            if GetWindowLongPtrW(button, GWLP_USERDATA) != value as isize {
                SetWindowLongPtrW(button, GWLP_USERDATA, value as isize);
                InvalidateRect(button, null(), 0);
            }
        }
    }

    pub(super) unsafe fn start_slide(&mut self, previous: Option<[i32; 3]>) {
        let to = positions(self.widgets.scope);
        let mut enabled = 0i32;
        if let Some(from) = previous.filter(|p| *p != to) {
            if SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                std::ptr::from_mut(&mut enabled).cast(),
                0,
            ) != 0
                && enabled != 0
                && SetTimer(self.hwnd, SLIDE_TIMER, 15, None) != 0
            {
                self.show_positions(from);
                self.slide = Some(Slide {
                    start: None,
                    from,
                    to,
                });
                return;
            }
        }
        self.show_positions(to);
    }

    pub(super) unsafe fn tick_slide(&mut self) {
        let Some(slide) = &mut self.slide else { return };
        // WM_TIMER is delivered after the new fields and previews have painted.
        let t = slide
            .start
            .get_or_insert_with(Instant::now)
            .elapsed()
            .as_secs_f32()
            / DURATION;
        let values = interpolate(slide.from, slide.to, t.min(1.0));
        if t >= 1.0 {
            KillTimer(self.hwnd, SLIDE_TIMER);
            self.slide = None;
        }
        self.show_positions(values);
    }

    pub(super) unsafe fn switch_look(&mut self, draft: &mut Config, scope: Scope) -> Result<()> {
        let current = Scope::read(draft);
        let on_page = self.page == Page::Appearance && !self.search.active();
        if on_page && current == scope {
            return Ok(());
        }
        if !self.collect(draft) {
            if self.page == Page::Appearance {
                self.sync_look(current);
            }
            return Ok(());
        }
        self.clear_search();
        self.page = Page::Appearance;
        if current != scope {
            let before = draft.text();
            scope.select(draft);
            self.edits.checkpoint(self.page, self.group, before, draft);
        }
        if on_page {
            let from = self.take_switch_positions();
            self.sync_look(scope);
            SetWindowTextW(self.widgets.look.hint, wide(hint(scope)).as_ptr());
            self.widgets.scope = scope;
            if (current == Scope::Menu) != (scope == Scope::Menu) {
                self.bind_profile(draft, current, scope)?;
            }
            // Switching scope doesn't change the jump profile. Only the
            // menu needs new data when entering or leaving linked mode.
            if current == Scope::Linked || scope == Scope::Linked {
                self.update_menu_preview(draft);
            }
            self.sync_undo();
            self.start_slide(from);
        } else {
            self.render(draft)?;
        }
        SetFocus(GetDlgItem(self.hwnd, LOOK + scope as i32));
        Ok(())
    }

    // Retain both previews, the populated font combo and the shared controls.
    // Only the lower section (menu spacing vs. panel borders) changes structure.
    unsafe fn bind_profile(&mut self, cfg: &Config, old: Scope, scope: Scope) -> Result<()> {
        let menu = scope == Scope::Menu;
        let keys = scope.fields();
        let keep = self.widgets.look.common_children;
        self.layout.page(self.page, keep);
        for child in self.children.drain(keep..) {
            DestroyWindow(child);
        }
        self.fields.truncate(self.widgets.look.common_fields);
        SetWindowTextW(
            self.widgets.look.secondary,
            wide(secondary_label(menu)).as_ptr(),
        );
        SetPropW(self.hwnd, FILLING, self.hwnd);
        for (previous, next) in old.fields().keys().zip(keys.keys()) {
            let field = self.fields.iter_mut().find(|f| f.key == previous).unwrap();
            field.key = next;
            let Kind::Value(default, _) = field.kind else {
                unreachable!()
            };
            let value = wide(cfg.get(next, default));
            if [keys.style, keys.theme, keys.mode].contains(&next) {
                let index = SendMessageW(
                    field.hwnd,
                    CB_FINDSTRINGEXACT,
                    usize::MAX,
                    value.as_ptr() as isize,
                );
                SendMessageW(field.hwnd, CB_SETCURSEL, index.max(0) as usize, 0);
            } else {
                SetWindowTextW(field.hwnd, value.as_ptr());
            }
        }
        let result = self.profile_options(cfg, menu);
        RemovePropW(self.hwnd, FILLING);
        result?;
        self.fill_palette(None);
        theme::select(self.hwnd, cfg.get(keys.theme, palette::DEFAULT));
        layout::resize(self.hwnd);
        RedrawWindow(
            self.hwnd,
            null(),
            null_mut(),
            RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN,
        );
        Ok(())
    }

    unsafe fn sync_look(&self, scope: Scope) {
        for id in LOOKS {
            SendMessageW(
                GetDlgItem(self.hwnd, id),
                BM_SETCHECK,
                (id == LOOK + scope as i32) as usize,
                0,
            );
        }
    }

    pub(super) unsafe fn appearance_page(&mut self, cfg: &Config) -> Result<()> {
        let scope = Scope::read(cfg);
        self.widgets.scope = scope;
        let menu = scope == Scope::Menu;
        // Project legacy '跟随外观' into concrete choices without rewriting
        // an installation simply because the user looked at this page.
        let mut config = Cow::Borrowed(cfg);
        if menu && cfg.value(palette::SCOPE).is_none() {
            scope.select(config.to_mut());
        }
        let cfg = config.as_ref();
        let fields = scope.fields();
        theme::select(self.hwnd, cfg.get(fields.theme, palette::DEFAULT));
        for (i, name) in palette::SCOPES.iter().enumerate() {
            self.tab(
                name,
                LOOK + i as i32,
                i == 0,
                [176 + 188 * i as i32, 8, 175, 32],
            )?;
        }
        self.sync_look(scope);
        self.widgets.look.hint = self.control(
            w!("STATIC"),
            hint(scope),
            0,
            theme::NOTE,
            [176, 46, 551, 22],
        )?;
        self.choice(
            cfg,
            fields.style,
            "界面风格",
            &palette::STYLES,
            [176, 72, 266],
        )?;
        self.choice(
            cfg,
            fields.mode,
            "明暗模式",
            &["跟随系统", "浅色", "深色"],
            [460, 72, 267],
        )?;
        let names = PALETTES.map(|p| p.name);
        self.choice(cfg, fields.theme, "配色主题", &names, [176, 105, 266])?;
        for (i, name) in names[1..].iter().enumerate() {
            self.button(name, SWATCH + i as i32, [460 + i as i32 * 45, 105, 42, 26])?;
        }
        self.section("颜色与字体", 140)?;
        let [extra, accent, bg, fg, font, points] = fields.values;
        self.color_field(cfg, bg, "背景色", 0, [176, 169, 266])?;
        self.color_field(cfg, fg, "文字颜色", 1, [460, 169, 267])?;
        self.widgets.look.secondary =
            self.color_field(cfg, extra, secondary_label(menu), 2, [176, 202, 266])?;
        self.color_field(cfg, accent, "强调色", 3, [460, 202, 267])?;
        self.font_field(cfg, font, [176, 235, 266])?;
        self.field(
            cfg,
            points,
            "字号",
            "",
            Rule::Number(6, 36),
            [460, 235, 267],
        )?;
        self.fill_palette(None);
        self.widgets.look.common_children = self.children.len();
        self.widgets.look.common_fields = self.fields.len();
        self.profile_options(cfg, menu)
    }

    unsafe fn profile_options(&mut self, cfg: &Config, menu: bool) -> Result<()> {
        if menu {
            self.section("菜单排版", 275)?;
            self.field(
                cfg,
                "菜单行内留白",
                "行内留白",
                "10",
                Rule::Number(0, 40),
                [176, 307, 266],
            )?;
            self.field(
                cfg,
                "菜单名称列宽",
                "名称列最大宽度",
                "200",
                Rule::Number(1, 4096),
                [460, 307, 267],
            )?;
            self.label("路径文字色和名称列宽用于两段式对齐，可在「快捷菜单」中开启。\r\n颜色留空时跟随主题，文字对比度不足时自动调整。",[176,348,551,49])?;
        } else {
            self.section("跳转窗口 · 透明度与边框", 275)?;
            self.opacity_fields(cfg)?;
            self.label(
                "透明度按风格单独保存。列表底色、透明度和彩虹外框仅用于跳转窗口。",
                [176, 342, 551, 23],
            )?;
            self.marquee_fields(cfg)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn interrupted_slide_continues_from_the_visible_position() {
        let first = positions(Scope::Panel);
        let second = positions(Scope::Menu);
        let third = positions(Scope::Linked);
        let mid = interpolate(first, second, 0.4);
        assert!(mid[0] > mid[1] && mid[1] > 0 && mid[2] == 0);
        assert_eq!(interpolate(mid, third, 0.0), mid);
        let next = interpolate(mid, third, 0.5);
        assert!(next[0] < mid[0] && next[1] < mid[1] && next[2] > 0);
        assert_eq!(interpolate(mid, third, 1.0), [0, 0, 256]);
    }

    #[test]
    fn apply_includes_both_profiles_without_saving_menu_structure_or_hotkey() {
        let old =
            Config::from_text("[基础配置]\n热键=^g\n配色主题=晴海\n[快捷菜单]\n0|1|关闭|C|0|");
        let mut draft = old.clone();
        Scope::Panel.select(&mut draft);
        draft.set("窗口字体大小", "12");
        draft.set("界面风格", "MahApps.Metro");
        draft.set("MahApps.Metro透明度", "234");
        draft.set("Rubyer WPF透明度", "245");
        Scope::Menu.select(&mut draft);
        draft.set("菜单字体大小", "16");
        draft.set("菜单行内留白", "14");
        draft.set("热键", "^j");
        draft.set_lines(quick_menu::SECTION, &["0|1|关闭|Q|0|".to_owned()]);
        let applied = project(&old, &draft);
        assert_eq!(applied.num("窗口字体大小", 0), 12);
        assert_eq!(applied.num("MahApps.Metro透明度", 0), 234);
        assert_eq!(applied.num("Rubyer WPF透明度", 0), 245);
        assert_eq!(palette::menu_appearance(&applied).points, 16);
        assert_eq!(palette::menu_appearance(&applied).spacing, 14);
        assert_eq!(applied.get("热键", ""), "^g");
        assert!(applied
            .lines(quick_menu::SECTION)
            .eq(old.lines(quick_menu::SECTION)));
        assert_eq!(project(&applied, &old).text(), old.text());
    }
}
