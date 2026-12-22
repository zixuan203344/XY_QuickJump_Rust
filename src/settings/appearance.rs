use super::*;
use palette::{Scope, MENU, PANEL};
use std::borrow::Cow;

pub(super) const EDIT_MENU: i32 = 183;
pub(super) const FILLING: *const u16 = w!("XYJump.FillingAppearance");

// Apply owns both profiles, including edits made before switching the visible
// controls. Never copy shortcuts, menu contents or other pages from the draft.
pub(super) fn project(saved: &Config, draft: &Config) -> Config {
    let mut out = saved.clone();
    for key in PANEL.keys().chain(MENU.keys()).chain([
        palette::SCOPE,
        "现代UI透明度",
        "窗口透明度",
        "WPF UI透明度",
        "彩虹外框",
        "彩虹外框速度",
        "彩虹外框粗细",
        "菜单行内留白",
        "菜单名称列宽",
    ]) {
        out.copy_setting(draft, key, false);
    }
    out
}

impl Form {
    pub(super) unsafe fn switch_look(&mut self, draft: &mut Config, scope: Scope) -> Result<()> {
        let current = Scope::read(draft);
        if self.page == Page::Appearance && !self.search.active() && current == scope {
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
        self.render(draft)?;
        SetFocus(GetDlgItem(self.hwnd, LOOK + scope as i32));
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
        self.label(
            match scope {
                Scope::Panel => "只调整左侧跳转窗口，右侧快捷菜单保留独立外观。",
                Scope::Menu => "只调整右侧 Ctrl+G 快捷菜单，左侧跳转窗口保持不变。",
                Scope::Linked => {
                    "菜单跟随跳转窗口的风格、明暗、配色与字体。退出联动会恢复菜单独立方案。"
                }
            },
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
        self.color_field(
            cfg,
            extra,
            if menu {
                "路径文字色"
            } else {
                "列表底色"
            },
            2,
            [176, 202, 266],
        )?;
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
                "现代和 WPF UI：200–255，经典：0–255。列表底色、透明度与边框仅用于跳转窗口。",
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
    fn apply_includes_both_profiles_without_saving_menu_structure_or_hotkey() {
        let old =
            Config::from_text("[基础配置]\n热键=^g\n配色主题=晴海\n[快捷菜单]\n0|1|关闭|C|0|");
        let mut draft = old.clone();
        Scope::Panel.select(&mut draft);
        draft.set("窗口字体大小", "12");
        Scope::Menu.select(&mut draft);
        draft.set("菜单字体大小", "16");
        draft.set("菜单行内留白", "14");
        draft.set("热键", "^j");
        draft.set_lines(quick_menu::SECTION, &["0|1|关闭|Q|0|".to_owned()]);
        let applied = project(&old, &draft);
        assert_eq!(applied.num("窗口字体大小", 0), 12);
        assert_eq!(palette::menu_appearance(&applied).points, 16);
        assert_eq!(palette::menu_appearance(&applied).spacing, 14);
        assert_eq!(applied.get("热键", ""), "^g");
        assert!(applied
            .lines(quick_menu::SECTION)
            .eq(old.lines(quick_menu::SECTION)));
        assert_eq!(project(&applied, &old).text(), old.text());
    }
}
