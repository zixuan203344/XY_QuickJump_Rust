//! Ctrl+G outline. Only the modal loop changes the draft; the dialog procedure
//! forwards native notifications without holding a reference to the form.
mod drag;

use super::*;
use std::time::{Duration, Instant};
use windows_sys::Win32::UI::Controls::{
    LVCF_TEXT, LVCF_WIDTH, LVCOLUMNW, LVIF_STATE, LVIF_TEXT, LVIS_FOCUSED, LVIS_SELECTED,
    LVIS_STATEIMAGEMASK, LVITEMW, LVM_DELETEITEM, LVM_ENSUREVISIBLE, LVM_GETCOLUMNWIDTH,
    LVM_GETITEMCOUNT, LVM_GETITEMSTATE, LVM_GETNEXTITEM, LVM_INSERTCOLUMNW, LVM_INSERTITEMW,
    LVM_SETCOLUMNWIDTH, LVM_SETEXTENDEDLISTVIEWSTYLE, LVM_SETITEMSTATE, LVM_SETITEMTEXTW,
    LVNI_SELECTED, LVN_BEGINDRAG, LVN_ITEMCHANGED, LVS_EX_CHECKBOXES, LVS_EX_DOUBLEBUFFER,
    LVS_EX_FULLROWSELECT, LVS_EX_LABELTIP, LVS_NOSORTHEADER, LVS_REPORT, LVS_SHOWSELALWAYS,
    LVS_SINGLESEL, NMHDR, NMLISTVIEW, NM_CUSTOMDRAW, WC_LISTVIEWW,
};
use xyjump::quick_menu::{Item, Kind as MenuKind, Layout, ALIGN, MAX_DEPTH, SECTION};

pub(super) const LIST: i32 = 160;
const UP: i32 = 161;
const DOWN: i32 = 162;
const INDENT: i32 = 163;
const OUTDENT: i32 = 164;
const DIVIDER: i32 = 165;
const SUBMENU: i32 = 166;
const DELETE: i32 = 167;
const NAME: i32 = 168;
const KEY: i32 = 169;
const DISPLAY: i32 = 170;
const LIST_CHANGED: u32 = WM_APP + 60;
const DROP_ROW: u32 = WM_APP + 61;
const SYNCING: isize = -1;

pub(super) fn button(id: i32) -> bool {
    (UP..=DELETE).contains(&id)
}

pub(super) struct Editor {
    layout: Layout,
    selected: Option<usize>,
    typing: Option<(i32, Instant)>,
    text: Vec<u16>,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            layout: Layout { items: Vec::new() },
            selected: None,
            typing: None,
            text: Vec::new(),
        }
    }
}

impl Editor {
    pub(super) fn selected(&self) -> Option<usize> {
        self.selected
    }
}

impl Form {
    pub(super) unsafe fn quick_page(&mut self, cfg: &Config) -> Result<()> {
        self.check(cfg, ALIGN, ALIGN, false, [176, 12, 134])?;
        let scope = palette::Scope::read(cfg);
        let fields = if scope == palette::Scope::Linked {
            palette::PANEL
        } else {
            palette::MENU
        };
        let scheme = match cfg.get(fields.theme, "跟随外观") {
            "跟随外观" => cfg.get(palette::KEY, palette::DEFAULT),
            name => name,
        };
        let look = palette::menu_appearance(cfg);
        let summary = format!(
            "{} · {} · {} 磅",
            scheme,
            palette::STYLES[look.style as usize],
            look.points
        );
        self.label(&summary, [322, 16, 254, 22])?;
        self.button(
            if scope == palette::Scope::Linked {
                "调整联动外观…"
            } else {
                "调整菜单外观…"
            },
            appearance::EDIT_MENU,
            [585, 12, 142, 26],
        )?;
        self.label(
            "Ctrl+G：勾选显示，拖动排序。两段式优先显示文件夹名或别名，路径左对齐。",
            [176, 44, 551, 22],
        )?;
        let list = self.control(
            WC_LISTVIEWW,
            "",
            WS_TABSTOP
                | WS_BORDER
                | LVS_REPORT
                | LVS_SINGLESEL
                | LVS_SHOWSELALWAYS
                | LVS_NOSORTHEADER,
            LIST,
            [176, 68, 551, 242],
        )?;
        let style =
            LVS_EX_CHECKBOXES | LVS_EX_FULLROWSELECT | LVS_EX_LABELTIP | LVS_EX_DOUBLEBUFFER;
        SendMessageW(list, LVM_SETEXTENDEDLISTVIEWSTYLE, 0, style as isize);
        for (i, title) in ["显示 / 菜单名称", "快捷键", "类型", "默认名称"]
            .iter()
            .enumerate()
        {
            let mut title = wide(title);
            let column = LVCOLUMNW {
                mask: LVCF_TEXT | LVCF_WIDTH,
                pszText: title.as_mut_ptr(),
                ..Default::default()
            };
            ensure!(
                SendMessageW(list, LVM_INSERTCOLUMNW, i, &column as *const _ as isize) >= 0,
                "无法创建快捷菜单列表。"
            );
        }
        self.fields.push(Field {
            hwnd: list,
            key: SECTION,
            kind: Kind::Lines,
        });
        for (id, label, x, width) in [
            (UP, "上移", 176, 62),
            (DOWN, "下移", 245, 62),
            (INDENT, "移入", 314, 62),
            (OUTDENT, "移出", 383, 62),
            (DIVIDER, "加分隔线", 452, 94),
            (SUBMENU, "加子菜单", 553, 94),
            (DELETE, "删除", 654, 73),
        ] {
            self.button(label, id, [x, 317, width, 28])?;
        }
        self.caption("名称", 176, 352, 46)?;
        self.caption("快捷键", 410, 352, 65)?;
        let margin = self.px(5) as isize;
        for (id, x, width, style) in [(NAME, 222, 176, 0), (KEY, 475, 60, ES_UPPERCASE)] {
            let edit = self.control(
                w!("EDIT"),
                "",
                WS_TABSTOP | WS_BORDER | (ES_AUTOHSCROLL | style) as u32,
                id,
                [x, 352, width, 26],
            )?;
            SendMessageW(edit, EM_SETMARGINS, 3, margin | (margin << 16));
            if id == KEY {
                SendMessageW(edit, EM_LIMITTEXT, 1, 0);
            }
        }
        self.caption("路径来源", 549, 352, 66)?;
        self.combo(
            &["子菜单", "直接展开"],
            CBS_DROPDOWNLIST as u32,
            DISPLAY,
            [615, 352, 112],
        )?;
        self.label(
            "名称留空用默认值；同级快捷键不能重复。移入上一个子菜单，移出返回上级。",
            [176, 385, 551, 22],
        )?;
        self.page_tips([
            (
                GetDlgItem(self.hwnd, KEY),
                w!("填一个英文字母或数字，留空不指定。"),
            ),
            (
                GetDlgItem(self.hwnd, DISPLAY),
                w!("直接展开时，路径显示在当前层级，快捷键用于第一条路径。"),
            ),
            (
                GetDlgItem(self.hwnd, DELETE),
                w!("只删除分隔线或子菜单。子菜单中的项目会移到上一级。"),
            ),
            (
                GetDlgItem(self.hwnd, INDENT),
                w!("列表中按 Ctrl + 左右方向键移出或移入子菜单，Ctrl + 上下方向键排序。"),
            ),
        ])?;
        self.quick.layout = Layout::load(cfg);
        let index = self
            .quick
            .selected
            .unwrap_or(0)
            .min(self.quick.layout.items.len() - 1);
        self.quick.show(self.hwnd, cfg, Some(index), true)?;
        Ok(())
    }

    pub(super) unsafe fn quick_event(&mut self, msg: &MSG, draft: &mut Config) -> Result<bool> {
        let hwnd = self.hwnd;
        let mut selected = self.quick.selected;
        let action = if msg.message == WM_KEYDOWN {
            let key = msg.wParam as u16;
            if key == VK_ESCAPE && drag::cancel(hwnd) {
                return Ok(true);
            }
            if GetKeyState(VK_CONTROL as i32) >= 0 || GetParent(msg.hwnd) != hwnd {
                return Ok(false);
            }
            match (GetDlgCtrlID(msg.hwnd), key) {
                (NAME | KEY, VK_A) => {
                    SendMessageW(msg.hwnd, EM_SETSEL, 0, -1);
                    return Ok(true);
                }
                (LIST, VK_UP) => UP,
                (LIST, VK_DOWN) => DOWN,
                (LIST, VK_LEFT) => OUTDENT,
                (LIST, VK_RIGHT) => INDENT,
                _ => return Ok(false),
            }
        } else if msg.hwnd == hwnd {
            match msg.message {
                ACTION if button(msg.wParam as i32) => msg.wParam as i32,
                FIELD_CHANGED if msg.lParam != 0 => {
                    let id = GetDlgCtrlID(msg.lParam as HWND);
                    if !matches!(id, NAME | KEY | DISPLAY) {
                        self.quick.typing = None;
                        return Ok(false);
                    }
                    id
                }
                LIST_CHANGED if msg.lParam as HWND == GetDlgItem(hwnd, LIST) => {
                    if msg.wParam == 0 {
                        let row = SendMessageW(
                            msg.lParam as HWND,
                            LVM_GETNEXTITEM,
                            usize::MAX,
                            LVNI_SELECTED as isize,
                        )
                        .try_into()
                        .ok();
                        if row == selected {
                            return Ok(false);
                        }
                        self.quick.show(hwnd, draft, row, false)?;
                        return Ok(true);
                    }
                    selected = Some(msg.wParam - 1);
                    LIST
                }
                DROP_ROW => {
                    selected = Some(msg.wParam);
                    DROP_ROW as i32
                }
                ACTION | FIELD_CHANGED => {
                    self.quick.typing = None;
                    return Ok(false);
                }
                _ => return Ok(false),
            }
        } else {
            return Ok(false);
        };
        let Some(index) = selected else {
            return Ok(false);
        };
        let list = GetDlgItem(hwnd, LIST);
        let layout = &mut self.quick.layout;
        let len = layout.items.len();
        let Some(item) = layout.items.get_mut(index) else {
            return Ok(false);
        };
        let mut row = index;
        let structural = button(action) || msg.message == DROP_ROW;
        match action {
            NAME => {
                let name = window_text(msg.lParam as HWND);
                if item.title.trim() == name.trim() {
                    return Ok(false);
                }
                item.title = name;
            }
            KEY => {
                let edit = msg.lParam as HWND;
                let mut value = [0; 2];
                GetWindowTextW(edit, value.as_mut_ptr(), 2);
                let key = char::from_u32(value[0] as u32).filter(char::is_ascii_alphanumeric);
                if value[0] != 0 && key.is_none() {
                    syncing(list, || set_key(edit, item.key));
                    SendMessageW(edit, EM_SETSEL, 0, -1);
                    return Ok(true);
                }
                if item.key == key {
                    return Ok(false);
                }
                item.key = key;
            }
            DISPLAY => {
                let inline = SendMessageW(msg.lParam as HWND, CB_GETCURSEL, 0, 0) == 1;
                if item.inline == inline {
                    return Ok(false);
                }
                item.inline = inline;
            }
            LIST => {
                let state =
                    SendMessageW(list, LVM_GETITEMSTATE, index, LVIS_STATEIMAGEMASK as isize);
                item.visible = state == 2 << 12;
            }
            _ if structural => {
                let depth = item.depth;
                row = match action {
                    UP => layout.up(index),
                    DOWN => layout.down(index),
                    INDENT => layout.indent(index),
                    OUTDENT => layout.outdent(index),
                    DIVIDER => layout.insert_after(index, MenuKind::Divider),
                    SUBMENU => layout.insert_after(index, MenuKind::Submenu),
                    DELETE => layout.delete(index),
                    _ => layout.move_to(index, msg.lParam as usize),
                };
                if row == index && len == layout.items.len() && depth == layout.items[row].depth {
                    return Ok(true);
                }
            }
            _ => unreachable!(),
        }
        let typing = matches!(action, NAME | KEY);
        let merge = typing
            && self.quick.typing.is_some_and(|(id, last)| {
                id == action && last.elapsed() < Duration::from_millis(800)
            });
        let before = (!merge).then(|| draft.text());
        layout.save(draft);
        if let Some(before) = before {
            self.edits.checkpoint(self.page, self.group, before, draft);
            self.sync_undo();
        }
        self.quick.typing = typing.then(|| (action, Instant::now()));
        if structural || action == LIST {
            self.quick.show(hwnd, draft, Some(row), structural)?;
            if structural {
                resize(hwnd, self.scale);
                if action == SUBMENU {
                    let edit = GetDlgItem(hwnd, NAME);
                    SetFocus(edit);
                    SendMessageW(edit, EM_SETSEL, 0, -1);
                } else {
                    SetFocus(list);
                }
            }
        } else {
            // Keep the caret, selection and IME composition in the native edit.
            let column = match action {
                NAME => 0,
                KEY => 1,
                _ => 2,
            };
            show_cell(
                list,
                row,
                column,
                &self.quick.layout.items[row],
                draft,
                &mut self.quick.text,
            )?;
        }
        Ok(true)
    }
}

impl Editor {
    unsafe fn show(
        &mut self,
        hwnd: HWND,
        cfg: &Config,
        selected: Option<usize>,
        rebuild: bool,
    ) -> Result<()> {
        self.selected = selected;
        self.typing = None;
        let list = GetDlgItem(hwnd, LIST);
        let items = &self.layout.items;
        syncing(list, || {
            if rebuild {
                let count = SendMessageW(list, LVM_GETITEMCOUNT, 0, 0) as usize;
                for i in (items.len()..count).rev() {
                    SendMessageW(list, LVM_DELETEITEM, i, 0);
                }
                for (i, item) in items.iter().enumerate() {
                    if i >= count {
                        let field = LVITEMW {
                            iItem: i as i32,
                            ..Default::default()
                        };
                        ensure!(
                            SendMessageW(list, LVM_INSERTITEMW, 0, &field as *const _ as isize)
                                >= 0,
                            "无法添加快捷菜单第 {} 行。",
                            i + 1
                        );
                    }
                    // LVS_EX_CHECKBOXES initializes inserted rows as unchecked.
                    let state = LVITEMW {
                        state: (1 + item.visible as u32) << 12,
                        stateMask: LVIS_STATEIMAGEMASK,
                        ..Default::default()
                    };
                    SendMessageW(list, LVM_SETITEMSTATE, i, &state as *const _ as isize);
                    for column in 0..4 {
                        show_cell(list, i, column, item, cfg, &mut self.text)?;
                    }
                }
            }
            let mut up = false;
            let mut down = false;
            let mut indent = false;
            if let Some(i) = selected {
                let state = LVIS_SELECTED | LVIS_FOCUSED;
                let item = LVITEMW {
                    state,
                    stateMask: state,
                    ..Default::default()
                };
                SendMessageW(list, LVM_SETITEMSTATE, i, &item as *const _ as isize);
                SendMessageW(list, LVM_ENSUREVISIBLE, i, 0);
                let depth = items[i].depth;
                let end = self.layout.end(i);
                let previous = items[..i]
                    .iter()
                    .rev()
                    .find(|v| v.depth <= depth)
                    .filter(|v| v.depth == depth);
                up = previous.is_some();
                down = items.get(end).is_some_and(|v| v.depth == depth);
                indent = previous.is_some_and(|v| v.kind == MenuKind::Submenu)
                    && items[i..end].iter().all(|v| v.depth < MAX_DEPTH);
            }
            let item = selected.map(|i| &items[i]);
            let named = item.is_some_and(|v| v.kind != MenuKind::Divider);
            let keyed = named && item.is_some_and(|v| v.kind != MenuKind::Hint);
            let source = item.filter(|v| v.kind.is_source());
            let can_delete = items.len() > 1
                && item.is_some_and(|v| matches!(v.kind, MenuKind::Divider | MenuKind::Submenu));
            for (id, enabled) in [
                (UP, up),
                (DOWN, down),
                (INDENT, indent),
                (OUTDENT, item.is_some_and(|v| v.depth > 0)),
                (DIVIDER, item.is_some()),
                (SUBMENU, item.is_some()),
                (DELETE, can_delete),
                (NAME, named),
                (KEY, keyed),
                (DISPLAY, source.is_some()),
            ] {
                EnableWindow(GetDlgItem(hwnd, id), enabled as i32);
            }
            let name = GetDlgItem(hwnd, NAME);
            let title = item.filter(|_| named);
            SetWindowTextW(name, wide(title.map_or("", |v| v.title.as_str())).as_ptr());
            let cue = wide(title.map_or("", |v| v.default_label(cfg)));
            SendMessageW(name, EM_SETCUEBANNER, 1, cue.as_ptr() as isize);
            set_key(
                GetDlgItem(hwnd, KEY),
                item.filter(|_| keyed).and_then(|v| v.key),
            );
            SendMessageW(
                GetDlgItem(hwnd, DISPLAY),
                CB_SETCURSEL,
                source.map_or(usize::MAX, |v| v.inline as usize),
                0,
            );
            Ok(())
        })
    }
}

unsafe fn set_key(edit: HWND, key: Option<char>) {
    SetWindowTextW(edit, [key.unwrap_or_default() as u16, 0].as_ptr());
}

unsafe fn show_cell(
    list: HWND,
    row: usize,
    column: i32,
    item: &Item,
    cfg: &Config,
    text: &mut Vec<u16>,
) -> Result<()> {
    text.clear();
    match column {
        0 => {
            text.resize(item.depth, '　' as u16);
            if item.kind == MenuKind::Submenu {
                text.extend("▸ ".encode_utf16());
            }
            let name = if item.kind == MenuKind::Divider {
                "──────────"
            } else {
                item.label(cfg)
            };
            text.extend(name.encode_utf16());
        }
        1 => {
            if let Some(key) = item.key {
                text.push(key as u16);
            }
        }
        2 => {
            let kind = match item.kind {
                MenuKind::Divider => "分隔线",
                MenuKind::Submenu => "子菜单",
                MenuKind::Hint => "提示",
                kind if kind.is_source() => {
                    if item.inline {
                        "直接展开"
                    } else {
                        "来源子菜单"
                    }
                }
                _ => "命令",
            };
            text.extend(kind.encode_utf16());
        }
        _ => text.extend(item.default_label(cfg).encode_utf16()),
    }
    text.push(0);
    let field = LVITEMW {
        mask: LVIF_TEXT,
        iItem: row as i32,
        iSubItem: column,
        pszText: text.as_mut_ptr(),
        ..Default::default()
    };
    ensure!(
        SendMessageW(list, LVM_SETITEMTEXTW, row, &field as *const _ as isize) != 0,
        "无法显示快捷菜单第 {} 行。",
        row + 1
    );
    Ok(())
}

pub(super) unsafe fn resize(hwnd: HWND, dpi: i32) {
    let list = GetDlgItem(hwnd, LIST);
    let mut client = RECT::default();
    if list.is_null() || GetClientRect(list, &mut client) == 0 {
        return;
    }
    let key = (66 * dpi + 48) / 96;
    let kind = (100 * dpi + 48) / 96;
    let free = client.right - key - kind;
    let name = free * 57 / 100;
    for (i, width) in [name, key, kind, free - name].into_iter().enumerate() {
        if SendMessageW(list, LVM_GETCOLUMNWIDTH, i, 0) != width as isize {
            SendMessageW(list, LVM_SETCOLUMNWIDTH, i, width as isize);
        }
    }
}

// Negative while reflecting the model; positive values are the insertion gap + 1.
unsafe fn syncing<T>(list: HWND, f: impl FnOnce() -> T) -> T {
    let previous = SetWindowLongPtrW(list, GWLP_USERDATA, SYNCING);
    let result = f();
    SetWindowLongPtrW(list, GWLP_USERDATA, previous);
    result
}

pub(super) unsafe fn dialog(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<isize> {
    match msg {
        WM_COMMAND if matches!(wp as u16 as i32, NAME | KEY) && wp >> 16 == EN_CHANGE as usize => {
            (GetWindowLongPtrW(GetDlgItem(hwnd, LIST), GWLP_USERDATA) == SYNCING).then_some(1)
        }
        WM_NOTIFY if wp == LIST as usize => {
            let header = &*(lp as *const NMHDR);
            let list = header.hwndFrom;
            let state = GetWindowLongPtrW(list, GWLP_USERDATA);
            match header.code {
                LVN_ITEMCHANGED if state != SYNCING => {
                    let change = &*(lp as *const NMLISTVIEW);
                    let diff = change.uOldState ^ change.uNewState;
                    if change.uChanged & LVIF_STATE != 0
                        && diff & (LVIS_SELECTED | LVIS_STATEIMAGEMASK) != 0
                    {
                        let row = if diff & LVIS_STATEIMAGEMASK != 0 {
                            (change.iItem + 1) as usize
                        } else {
                            0
                        };
                        PostMessageW(hwnd, LIST_CHANGED, row, list as isize);
                    }
                }
                LVN_BEGINDRAG => drag::begin(hwnd, (*(lp as *const NMLISTVIEW)).iItem),
                NM_CUSTOMDRAW if state > 0 => return Some(drag::paint(hwnd, lp, state - 1)),
                _ => {}
            }
            Some(0)
        }
        _ => drag::dialog(hwnd, msg, wp),
    }
}
