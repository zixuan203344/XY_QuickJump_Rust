use super::{
    Config, Form, Kind, Result,
    Rule::{Number, Query, Text},
    ADD, BROWSE, GROUP, PICK_ALLOW, PICK_BLOCK,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Page {
    General,
    Jump,
    Favorites,
    Rules,
    Menu,
    Panel,
    Appearance,
    Buttons,
    Search,
    Advanced,
    About,
}

pub(super) const PAGES: &[(Page, &str)] = &[
    (Page::General, "常规与快捷键"),
    (Page::Jump, "自动与跳转"),
    (Page::Favorites, "常用路径"),
    (Page::Rules, "窗口规则"),
    (Page::Menu, "菜单与来源"),
    (Page::Panel, "跟随窗口"),
    (Page::Appearance, "外观"),
    (Page::Buttons, "顶部按钮"),
    (Page::Search, "搜索"),
    (Page::Advanced, "高级配置"),
    (Page::About, "关于"),
];

// INI section, enable switch, display name, fallback name.
pub(super) const FAVORITES: [(&str, &str, &str, &str); 6] = [
    ("常用路径", "", "", "主列表"),
    ("常用路径1", "常用路径开关1", "常用路径名称1", "常用1"),
    ("常用路径2", "常用路径开关2", "常用路径名称2", "常用2"),
    ("常用路径3", "常用路径开关3", "常用路径名称3", "常用3"),
    ("常用路径4", "常用路径开关4", "常用路径名称4", "常用4"),
    ("常用路径5", "常用路径开关5", "常用路径名称5", "常用5"),
];

impl Form {
    pub(super) unsafe fn draw_page(&mut self, cfg: &Config) -> Result<()> {
        match self.page {
            Page::General => {
                self.section("启动与后台", 12)?;
                self.check(
                    cfg,
                    "只保留核心后台",
                    "只保留核心后台",
                    false,
                    [176, 41, 174],
                )?;
                self.label(
                    "保存后关闭界面，重新运行图形程序可恢复。",
                    [360, 45, 367, 22],
                )?;
                self.check(cfg, "开机自启", "开机自启", false, [176, 74, 138])?;
                self.check(cfg, "管理员启动", "以管理员身份启动", false, [330, 74, 180])?;
                self.check(
                    cfg,
                    "隐藏软件托盘图标",
                    "隐藏托盘图标",
                    false,
                    [530, 74, 197],
                )?;

                self.section("文件对话框快捷键", 112)?;
                self.shortcut(cfg, 0, "呼出菜单", 141)?;
                self.shortcut(cfg, 1, "一键跳转", 174)?;
                self.shortcut(cfg, 2, "呼出跟随窗口", 207)?;

                self.section("全局快捷键", 246)?;
                self.shortcut(cfg, 3, "呼出菜单", 275)?;
                self.shortcut(cfg, 4, "呼出跟随窗口", 308)?;
                self.choice(
                    cfg,
                    "全局性菜单项功能",
                    "选择路径后",
                    &["复制到剪切板", "直接打开"],
                    [176, 341, 551],
                )?;
                self.label(
                    "点击「录制」后按组合键，Esc 取消，清空停用。也可输入 ^g（Ctrl+G）。",
                    [176, 378, 551, 24],
                )?;
            }
            Page::Jump => {
                self.section("打开对话框时", 12)?;
                self.check(
                    cfg,
                    "自动弹出常驻窗口",
                    "自动弹出跟随窗口",
                    true,
                    [176, 42, 174],
                )?;
                self.check(cfg, "自动弹出菜单", "自动弹出菜单", false, [366, 42, 146])?;
                self.field(
                    cfg,
                    "延迟自动弹出时间",
                    "延迟（毫秒）",
                    "100",
                    Number(0, 60_000),
                    [524, 42, 203],
                )?;

                self.section("默认目录", 84)?;
                self.check(
                    cfg,
                    "自动跳转到文件管理器路径",
                    "自动跳到文件管理器的活动目录",
                    false,
                    [176, 113, 551],
                )?;
                self.check(
                    cfg,
                    "自动跳转到默认路径",
                    "自动跳转到默认目录",
                    false,
                    [176, 146, 266],
                )?;
                self.check(
                    cfg,
                    "历史路径设为默认路径",
                    "将最近的历史路径设为默认",
                    false,
                    [460, 146, 267],
                )?;
                self.caption("默认路径", 176, 179, 112)?;
                self.edit(
                    "默认路径",
                    cfg.get("默认路径", ""),
                    Kind::Value("", Text),
                    [288, 179, 341, 26],
                )?;
                self.button("浏览…", BROWSE, [639, 179, 88, 26])?;
                self.label(
                    "优先使用文件管理器的活动目录，其次是最近的历史路径和固定目录。",
                    [176, 215, 551, 23],
                )?;

                self.section("跳转选项", 248)?;
                self.field(
                    cfg,
                    "跳转方式",
                    "跳转方式",
                    "1",
                    Number(1, 5),
                    [176, 277, 266],
                )?;
                self.field(
                    cfg,
                    "历史跳转保留数",
                    "历史保留条数",
                    "5",
                    Number(0, i32::MAX),
                    [460, 277, 267],
                )?;
                self.check(
                    cfg,
                    "自动按修改时间排序",
                    "跳转后按修改时间排序",
                    false,
                    [176, 310, 266],
                )?;
                self.choice(
                    cfg,
                    "修改时间排序方向",
                    "排序方向",
                    &["降序", "升序"],
                    [460, 310, 267],
                )?;
                self.check(
                    cfg,
                    "不存在时新建",
                    "目标目录不存在时新建",
                    false,
                    [176, 343, 551],
                )?;
                self.label(
                    "方式 1 为智能跳转。遇到不兼容的对话框时，可尝试方式 2–5。",
                    [176, 378, 551, 23],
                )?;
            }
            Page::Favorites => {
                for (i, label) in ["主列表", "分组 1", "分组 2", "分组 3", "分组 4", "分组 5"]
                    .iter()
                    .enumerate()
                {
                    self.tab(
                        label,
                        GROUP + i as i32,
                        i == 0,
                        [176 + i as i32 * 93, 15, 86, 30],
                    )?;
                }
                self.sync_tabs();
                let (section, enabled, name, default) = FAVORITES[self.group];
                self.section("路径列表（每行一条）", 57)?;
                if self.group == 0 {
                    self.label(
                        "主列表始终启用。选择上方分组可单独设置名称和路径。",
                        [176, 91, 446, 23],
                    )?;
                } else {
                    self.check(cfg, enabled, "启用此组", false, [176, 87, 114])?;
                    self.field(cfg, name, "显示名称", default, Text, [306, 87, 303])?;
                }
                self.button("添加目录…", ADD, [621, 87, 106, 26])?;
                self.lines(cfg, section, [176, 123, 551, 187])?;
                self.label("路径可包含变量，在末尾加 ? 和名称可自定义显示文字。例如：\r\n%A_MyDocuments%?我的文档\r\nD:\\项目\\%A_YYYY%-%A_MM%\r\n仅对指定程序显示：ahk_exe QQ.exe=D:\\下载?接收文件",[176,320,551,84])?;
            }
            Page::Rules => {
                for (y, title, hint, id, key) in [
                    (
                        10,
                        "自动弹出（白名单）",
                        "补充未识别的对话框，每行一条。",
                        PICK_ALLOW,
                        "窗口列表1",
                    ),
                    (
                        165,
                        "屏蔽自动弹出（黑名单）",
                        "禁用自动弹出和跳转，保留热键。",
                        PICK_BLOCK,
                        "窗口列表2",
                    ),
                ] {
                    self.control(
                        super::w!("STATIC"),
                        title,
                        super::SS_OWNERDRAW | super::WS_GROUP,
                        super::theme::SECTION,
                        [176, y, 178, 26],
                    )?;
                    self.label(hint, [362, y + 4, 251, 22])?;
                    self.button("点选窗口…", id, [617, y, 110, 26])?;
                    self.lines(cfg, key, [176, y + 30, 551, 118])?;
                }
                self.section("屏蔽程序（用逗号分隔程序名）", 320)?;
                self.edit(
                    "屏蔽xiaoyao程序列表",
                    cfg.get("屏蔽xiaoyao程序列表", ""),
                    Kind::Value("", Text),
                    [176, 347, 551, 26],
                )?;
                self.label(
                    "推荐：进程=示例.exe | 类名=#32770 | 标题=打开。可点选窗口，Esc 取消。",
                    [176, 380, 551, 22],
                )?;
            }
            Page::Menu => {
                self.section("菜单显示", 12)?;
                self.check(cfg, "是否加载图标", "显示图标", true, [176, 41, 266])?;
                self.check(
                    cfg,
                    "显示此电脑子菜单",
                    "显示「此电脑」子菜单",
                    true,
                    [460, 41, 267],
                )?;
                self.check(
                    cfg,
                    "只显示文件夹名",
                    "只显示文件夹名",
                    false,
                    [176, 74, 266],
                )?;
                self.check(
                    cfg,
                    "文件夹名显示在前",
                    "文件夹名显示在前",
                    false,
                    [460, 74, 267],
                )?;
                self.check(
                    cfg,
                    "失效路径显示设置",
                    "显示失效路径",
                    true,
                    [176, 107, 266],
                )?;
                self.field(
                    cfg,
                    "常用路径最多显示数量",
                    "常用路径上限",
                    "9",
                    Number(0, i32::MAX),
                    [460, 107, 267],
                )?;
                self.check(
                    cfg,
                    "替换双斜杠单反斜杠双引号",
                    "规范常用路径中的斜杠并移除双引号",
                    false,
                    [176, 140, 551],
                )?;

                self.section("菜单相对位置", 180)?;
                self.field(
                    cfg,
                    "弹出位置X坐标",
                    "水平偏移 X",
                    "100",
                    Number(i32::MIN, i32::MAX),
                    [176, 209, 266],
                )?;
                self.field(
                    cfg,
                    "弹出位置Y坐标",
                    "垂直偏移 Y",
                    "100",
                    Number(i32::MIN, i32::MAX),
                    [460, 209, 267],
                )?;
                self.section("文件管理器", 249)?;
                self.check(
                    cfg,
                    "DirectoryOpus全标签路径",
                    "获取 Directory Opus 全部标签（关闭后仅获取当前标签）",
                    true,
                    [176, 278, 551],
                )?;
                self.check(
                    cfg,
                    "DO的收藏夹",
                    "获取 Directory Opus 收藏夹",
                    true,
                    [176, 311, 551],
                )?;
                self.shortcut(cfg, 5, "发送给 DC 的键", 344)?;
                self.label(
                    "上方组合键用于让 Double Commander 导出标签路径。",
                    [176, 379, 551, 23],
                )?;
            }
            Page::Panel => {
                self.section("窗口位置与大小", 12)?;
                self.field(
                    cfg,
                    "窗口初始坐标x",
                    "初始坐标 X",
                    "父窗口X + 父窗口W",
                    Text,
                    [176, 41, 551],
                )?;
                self.field(
                    cfg,
                    "窗口初始坐标y",
                    "初始坐标 Y",
                    "父窗口Y + 20",
                    Text,
                    [176, 74, 551],
                )?;
                self.field(
                    cfg,
                    "窗口初始宽度",
                    "初始宽度",
                    "300",
                    Number(220, 16384),
                    [176, 107, 266],
                )?;
                self.field(
                    cfg,
                    "窗口初始高度",
                    "初始高度",
                    "360",
                    Number(160, 16384),
                    [460, 107, 267],
                )?;
                self.label(
                    "坐标变量：父窗口X、父窗口Y、父窗口W、父窗口H、鼠标位置X、鼠标位置Y",
                    [176, 143, 551, 24],
                )?;
                self.section("操作与显示", 177)?;
                self.choice(
                    cfg,
                    "初始文本框内容",
                    "初始内容",
                    &["当前打开", "常用路径", "历史打开", "全部路径", "do收藏夹"],
                    [176, 206, 551],
                )?;
                self.field(
                    cfg,
                    "名称列最大宽度",
                    "名称列最大宽度",
                    "200",
                    Number(1, 4096),
                    [176, 239, 266],
                )?;
                self.field(
                    cfg,
                    "窗口文本行距",
                    "文本行距",
                    "20",
                    Number(1, 200),
                    [460, 239, 267],
                )?;
                self.check(cfg, "隐藏标题栏", "隐藏标题栏", false, [176, 272, 266])?;
                self.check(
                    cfg,
                    "单击运行跳转",
                    "单击路径直接跳转",
                    false,
                    [460, 272, 267],
                )?;
                self.check(
                    cfg,
                    "悬停提示状态",
                    "鼠标悬停时显示提示",
                    true,
                    [176, 305, 266],
                )?;
                self.field(
                    cfg,
                    "延迟悬停显示",
                    "延迟（毫秒）",
                    "300",
                    Number(0, i32::MAX),
                    [460, 305, 267],
                )?;
                self.label(
                    "在「顶部按钮」页设置单行或多行布局、显示的分类和按钮文字。",
                    [176, 349, 551, 40],
                )?;
            }
            Page::Appearance => {
                self.section("界面", 12)?;
                self.choice(
                    cfg,
                    "界面风格",
                    "界面风格",
                    &["现代", "经典"],
                    [176, 41, 266],
                )?;
                self.choice(
                    cfg,
                    "深浅主题切换",
                    "明暗模式",
                    &["跟随系统", "浅色", "深色"],
                    [460, 41, 267],
                )?;
                let names = super::PALETTES.map(|p| p.name);
                self.choice(cfg, crate::palette::KEY, "配色主题", &names, [176, 74, 266])?;
                for (i, name) in names[1..].iter().enumerate() {
                    self.button(
                        name,
                        super::SWATCH + i as i32,
                        [460 + i as i32 * 45, 74, 42, 26],
                    )?;
                }
                self.section("颜色与字体", 115)?;
                self.color_field(cfg, "菜单背景颜色", "菜单背景色", 0, [176, 144, 266])?;
                self.color_field(cfg, "现代UI强调色", "现代强调色", 1, [460, 144, 267])?;
                self.color_field(cfg, "窗口背景颜色", "窗口背景色", 2, [176, 177, 266])?;
                self.color_field(cfg, "窗口字体颜色", "文字颜色", 3, [460, 177, 267])?;
                self.font_field(cfg, [176, 210, 266])?;
                self.field(
                    cfg,
                    "窗口字体大小",
                    "字号",
                    "",
                    Number(6, 36),
                    [460, 210, 267],
                )?;
                self.label(
                    "切换主题会填入预设颜色、字体和字号。可继续修改，清空后跟随主题。",
                    [176, 246, 551, 24],
                )?;
                self.section("透明度", 278)?;
                self.opacity_fields(cfg)?;
                self.fill_palette(None);
                self.label("255 表示完全不透明，数值越小越透明。\r\n悬停在数值框上滚动，每格调整 1；按住 Ctrl 每格调整 5。",[176,346,551,52])?;
            }
            Page::Buttons => {
                self.section("跟随窗口顶部按钮", 12)?;
                self.choice(
                    cfg,
                    "分组按钮布局",
                    "分组按钮布局",
                    &["单行模式", "多行模式"],
                    [176, 41, 266],
                )?;
                self.label("单行左右滚动，多行自动换行。", [460, 45, 267, 24])?;
                self.section("显示的按钮与自定义名称", 84)?;
                for (i, (key, title_key, label, default)) in [
                    (
                        "自定义_当前打开",
                        "自定义_当前打开_文本",
                        "当前打开",
                        "当前",
                    ),
                    (
                        "自定义_常用路径",
                        "自定义_常用路径_文本",
                        "常用路径",
                        "常用",
                    ),
                    (
                        "自定义_历史打开",
                        "自定义_历史打开_文本",
                        "历史打开",
                        "历史",
                    ),
                    (
                        "自定义_全部路径",
                        "自定义_全部路径_文本",
                        "全部路径",
                        "全部",
                    ),
                    (
                        "自定义_do收藏夹",
                        "自定义_do收藏夹_文本",
                        "Directory Opus 收藏夹",
                        "dopus",
                    ),
                    ("自定义_粘贴", "自定义_粘贴_文本", "粘贴", "粘贴"),
                    ("自定义_更多", "自定义_更多_文本", "更多", "更多"),
                ]
                .into_iter()
                .enumerate()
                {
                    let y = 113 + i as i32 * 36;
                    self.check(cfg, key, label, true, [176, y, 246])?;
                    self.edit(
                        title_key,
                        cfg.get(title_key, default),
                        Kind::Value(default, Text),
                        [440, y, 287, 26],
                    )?;
                }
                self.label(
                    "勾选要显示的按钮。右侧可更改按钮文字，留空使用默认名称。",
                    [176, 371, 551, 27],
                )?;
            }
            Page::Search => {
                self.section("Everything 搜索", 12)?;
                self.check(
                    cfg,
                    "启用ev进行搜索",
                    "使用 Everything 扩展搜索范围",
                    true,
                    [176, 41, 551],
                )?;
                self.field(
                    cfg,
                    "返回的最多结果次数",
                    "最多返回条数",
                    "150",
                    Number(1, i32::MAX),
                    [176, 74, 266],
                )?;
                self.field(
                    cfg,
                    "搜索延迟",
                    "延迟（毫秒）",
                    "200",
                    Number(0, i32::MAX),
                    [460, 74, 267],
                )?;
                self.sdk_field(cfg)?;
                self.section("Everything 排除条件", 201)?;
                self.edit(
                    "ev排除列表",
                    cfg.get("ev排除列表", ""),
                    Kind::Value("", Query),
                    [176, 231, 551, 97],
                )?;
                self.label("按 Everything 语法输入。可分行编辑，保存时自动用空格连接。\r\n例如排除系统目录与回收站：\r\n!C:\\Windows* !?:\\$RECYCLE.BIN*",[176,335,551,66])?;
            }
            Page::Advanced => {
                self.label(
                    "个人配置.ini 全文，包含其他页面的修改、注释和自定义配置。",
                    [176, 16, 551, 24],
                )?;
                self.edit("个人配置.ini", &cfg.text(), Kind::Ini, [176, 45, 551, 322])?;
                self.label(
                    "切换页面时解析此处内容。Ctrl+A 全选，Ctrl+S 保存。",
                    [176, 378, 551, 24],
                )?;
            }
            Page::About => {
                self.section(
                    concat!("XY QuickJump Rust    v", env!("CARGO_PKG_VERSION")),
                    12,
                )?;
                self.label(
                    "在「打开」「另存为」或「选择文件夹」时，直接跳到文件管理器中的目录。\r\n也可以从常用路径和历史记录中选择，或使用 Everything 搜索本机文件。\r\n采用 Rust 和 Windows 原生界面重构，后台核心可独立运行，无需 AutoHotkey。",
                    [176,45,551,78],
                )?;
                self.section("项目与作者", 134)?;
                self.caption("Rust 重构作者", 176, 164, 112)?;
                self.caption(env!("CARGO_PKG_AUTHORS"), 288, 164, 439)?;
                self.caption("原版作者", 176, 195, 112)?;
                self.caption("逍遥", 288, 195, 439)?;
                self.caption("原版项目", 176, 226, 112)?;
                self.label(
                    "https://github.com/lch319/XiaoYao_QuickJump",
                    [288, 230, 439, 22],
                )?;
                self.section("使用统计", 269)?;
                let panel = i64::from(cfg.num("自动弹出常驻窗口次数", 0));
                let menu = i64::from(cfg.num("自动弹出菜单计数", 0));
                let manual = i64::from(cfg.num("手动弹出计数", 0));
                for (label, count, x, y) in [
                    ("自动弹出跟随窗口", panel, 176, 299),
                    ("自动弹出菜单", menu, 460, 299),
                    ("手动呼出", manual, 176, 331),
                    ("合计", panel + menu + manual, 460, 331),
                ] {
                    self.caption(label, x, y, 145)?;
                    self.label(&format!("{count} 次"), [x + 146, y + 4, 118, 23])?;
                }
                self.label(
                    "配置文件位于程序目录。可在「高级配置」中查看和修改完整内容。",
                    [176, 377, 551, 24],
                )?;
            }
        }
        Ok(())
    }
}
