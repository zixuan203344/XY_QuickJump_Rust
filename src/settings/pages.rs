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
                self.box_at("启动与后台", 10, 101)?;
                self.check(
                    cfg,
                    "只保留核心后台",
                    "只保留核心后台",
                    false,
                    [176, 34, 162],
                )?;
                self.label(
                    "保存后关闭界面。重新运行图形程序可恢复界面。",
                    [344, 38, 389, 24],
                )?;
                self.check(cfg, "开机自启", "开机自启", false, [176, 70, 145])?;
                self.check(cfg, "管理员启动", "以管理员身份启动", false, [333, 70, 184])?;
                self.check(
                    cfg,
                    "隐藏软件托盘图标",
                    "隐藏托盘图标（慎用）",
                    false,
                    [531, 70, 201],
                )?;
                self.box_at("仅在文件对话框中生效", 119, 136)?;
                self.shortcut(cfg, 0, "呼出菜单", 145)?;
                self.shortcut(cfg, 1, "一键跳转", 181)?;
                self.shortcut(cfg, 2, "呼出跟随窗口", 217)?;
                self.box_at("全局快捷键", 263, 136)?;
                self.shortcut(cfg, 3, "呼出菜单", 289)?;
                self.shortcut(cfg, 4, "呼出跟随窗口", 325)?;
                self.choice(
                    cfg,
                    "全局性菜单项功能",
                    "选择路径后",
                    &["复制到剪切板", "直接打开"],
                    [176, 361, 421],
                )?;
                self.label("点击「录制」后按组合键，Esc 取消录制。清空快捷键即可停用。\r\n也可输入 ^g 等写法：^ Ctrl　! Alt　+ Shift　# Win。",[164,410,575,54])?;
            }
            Page::Jump => {
                self.box_at("打开对话框时", 10, 105)?;
                self.check(
                    cfg,
                    "自动弹出常驻窗口",
                    "自动弹出跟随窗口",
                    true,
                    [176, 38, 266],
                )?;
                self.check(cfg, "自动弹出菜单", "自动弹出菜单", false, [460, 38, 264])?;
                self.field(
                    cfg,
                    "延迟自动弹出时间",
                    "延迟（毫秒）",
                    "100",
                    Number(0, i32::MAX),
                    [176, 75, 266],
                )?;
                self.box_at("默认目录", 127, 174)?;
                self.check(
                    cfg,
                    "自动跳转到文件管理器路径",
                    "自动跳到文件管理器的活动目录",
                    false,
                    [176, 155, 548],
                )?;
                self.check(
                    cfg,
                    "自动跳转到默认路径",
                    "自动跳转到默认目录",
                    false,
                    [176, 190, 266],
                )?;
                self.check(
                    cfg,
                    "历史路径设为默认路径",
                    "将最近的历史路径设为默认",
                    false,
                    [460, 190, 272],
                )?;
                self.edit(
                    "默认路径",
                    cfg.get("默认路径", ""),
                    Kind::Value("", Text),
                    [176, 227, 452, 27],
                )?;
                self.button("浏览…", BROWSE, [637, 226, 90, 29])?;
                self.label(
                    "优先顺序：文件管理器、最近的历史路径、上方固定目录。",
                    [176, 265, 548, 24],
                )?;
                self.box_at("跳转选项", 313, 145)?;
                self.choice(
                    cfg,
                    "跳转方式",
                    "跳转方式",
                    &["1", "2", "3", "4", "5"],
                    [176, 341, 266],
                )?;
                self.field(
                    cfg,
                    "历史跳转保留数",
                    "历史保留条数",
                    "5",
                    Number(0, i32::MAX),
                    [460, 341, 267],
                )?;
                self.check(
                    cfg,
                    "自动按修改时间排序",
                    "跳转后按修改时间排序",
                    false,
                    [176, 379, 266],
                )?;
                self.choice(
                    cfg,
                    "修改时间排序方向",
                    "排序方向",
                    &["降序", "升序"],
                    [460, 379, 267],
                )?;
                self.check(
                    cfg,
                    "不存在时新建",
                    "目标目录不存在时新建",
                    false,
                    [176, 417, 266],
                )?;
                self.label("方式 1 为智能跳转，2–5 为兼容方式。", [460, 421, 275, 26])?;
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
                        [160 + i as i32 * 98, 14, 94, 33],
                    )?;
                }
                self.sync_tabs();
                let (section, enabled, name, default) = FAVORITES[self.group];
                self.box_at("路径列表（每行一条）", 60, 283)?;
                if self.group == 0 {
                    self.label(
                        "主列表始终启用。点击上方分组可单独设置名称和路径。",
                        [176, 93, 440, 25],
                    )?;
                } else {
                    self.check(cfg, enabled, "启用此组", false, [176, 89, 118])?;
                    self.field(cfg, name, "显示名称", default, Text, [301, 89, 300])?;
                }
                self.button("添加目录…", ADD, [617, 87, 110, 30])?;
                self.lines(cfg, section, [176, 129, 551, 198])?;
                self.label("路径可包含变量；在末尾加 ? 和名称自定义显示文字。例如：\r\n%A_MyDocuments%?我的文档\r\nD:\\项目\\%A_YYYY%-%A_MM%\r\n仅对指定程序显示：ahk_exe QQ.exe=D:\\下载?接收文件",[164,359,580,102])?;
            }
            Page::Rules => {
                self.box_at("自动弹出（白名单）", 10, 160)?;
                self.button("点选窗口…", PICK_ALLOW, [608, 30, 119, 28])?;
                self.label("除标准对话框外，也在以下窗口自动弹出。", [176, 34, 420, 24])?;
                self.lines(cfg, "窗口列表1", [176, 65, 551, 91])?;
                self.box_at("屏蔽自动弹出（黑名单）", 181, 160)?;
                self.button("点选窗口…", PICK_BLOCK, [608, 201, 119, 28])?;
                self.label(
                    "每行一条，如：ahk_class #32770 ahk_exe IDMan.exe",
                    [176, 205, 424, 24],
                )?;
                self.lines(cfg, "窗口列表2", [176, 236, 551, 91])?;
                self.box_at("屏蔽程序（用逗号分隔程序名）", 352, 72)?;
                self.edit(
                    "屏蔽xiaoyao程序列表",
                    cfg.get("屏蔽xiaoyao程序列表", ""),
                    Kind::Value("", Text),
                    [176, 382, 551, 26],
                )?;
                self.label(
                    "先移开设置窗口，再按「点选窗口」并单击目标；按 Esc 可取消。",
                    [164, 436, 578, 24],
                )?;
            }
            Page::Menu => {
                self.box_at("菜单显示", 10, 178)?;
                self.check(cfg, "是否加载图标", "显示图标", true, [176, 38, 266])?;
                self.check(
                    cfg,
                    "显示此电脑子菜单",
                    "显示「此电脑」子菜单",
                    true,
                    [460, 38, 265],
                )?;
                self.check(
                    cfg,
                    "只显示文件夹名",
                    "只显示文件夹名",
                    false,
                    [176, 75, 266],
                )?;
                self.check(
                    cfg,
                    "文件夹名显示在前",
                    "文件夹名显示在前",
                    false,
                    [460, 75, 265],
                )?;
                self.check(
                    cfg,
                    "失效路径显示设置",
                    "显示失效路径",
                    true,
                    [176, 112, 266],
                )?;
                self.field(
                    cfg,
                    "常用路径最多显示数量",
                    "常用路径上限",
                    "9",
                    Number(0, i32::MAX),
                    [460, 112, 267],
                )?;
                self.check(
                    cfg,
                    "替换双斜杠单反斜杠双引号",
                    "规范常用路径中的斜杠并移除双引号",
                    false,
                    [176, 149, 548],
                )?;
                self.box_at("菜单相对位置", 200, 72)?;
                self.field(
                    cfg,
                    "弹出位置X坐标",
                    "水平偏移 X",
                    "100",
                    Number(i32::MIN, i32::MAX),
                    [176, 228, 266],
                )?;
                self.field(
                    cfg,
                    "弹出位置Y坐标",
                    "垂直偏移 Y",
                    "100",
                    Number(i32::MIN, i32::MAX),
                    [460, 228, 267],
                )?;
                self.box_at("文件管理器", 284, 173)?;
                self.check(
                    cfg,
                    "DirectoryOpus全标签路径",
                    "获取 Directory Opus 全部标签（关闭后仅获取当前标签）",
                    true,
                    [176, 312, 548],
                )?;
                self.check(
                    cfg,
                    "DO的收藏夹",
                    "获取 Directory Opus 收藏夹",
                    true,
                    [176, 347, 548],
                )?;
                self.shortcut(cfg, 5, "发送给 DC 的键", 383)?;
                self.label(
                    "上方组合键用于让 Double Commander 导出标签路径。",
                    [176, 422, 548, 25],
                )?;
            }
            Page::Panel => {
                self.box_at("窗口位置与大小", 10, 194)?;
                self.field(
                    cfg,
                    "窗口初始坐标x",
                    "初始坐标 X",
                    "父窗口X + 父窗口W",
                    Text,
                    [176, 38, 551],
                )?;
                self.field(
                    cfg,
                    "窗口初始坐标y",
                    "初始坐标 Y",
                    "父窗口Y + 20",
                    Text,
                    [176, 76, 551],
                )?;
                self.label(
                    "坐标变量：父窗口X、父窗口Y、父窗口W、父窗口H、鼠标位置X、鼠标位置Y",
                    [176, 115, 557, 25],
                )?;
                self.field(
                    cfg,
                    "窗口初始宽度",
                    "初始宽度",
                    "300",
                    Number(1, i32::MAX),
                    [176, 156, 266],
                )?;
                self.field(
                    cfg,
                    "窗口初始高度",
                    "初始高度",
                    "360",
                    Number(1, i32::MAX),
                    [460, 156, 267],
                )?;
                self.box_at("操作与显示", 216, 241)?;
                self.choice(
                    cfg,
                    "初始文本框内容",
                    "初始内容",
                    &["当前打开", "常用路径", "历史打开", "全部路径", "do收藏夹"],
                    [176, 246, 551],
                )?;
                self.field(
                    cfg,
                    "名称列最大宽度",
                    "名称列最大宽度",
                    "200",
                    Number(1, i32::MAX),
                    [176, 288, 266],
                )?;
                self.field(
                    cfg,
                    "窗口文本行距",
                    "文本行距",
                    "20",
                    Number(1, i32::MAX),
                    [460, 288, 267],
                )?;
                self.check(cfg, "隐藏标题栏", "隐藏标题栏", false, [176, 330, 266])?;
                self.check(
                    cfg,
                    "单击运行跳转",
                    "单击路径直接跳转",
                    false,
                    [460, 330, 267],
                )?;
                self.check(
                    cfg,
                    "悬停提示状态",
                    "鼠标悬停时显示提示",
                    true,
                    [176, 372, 266],
                )?;
                self.field(
                    cfg,
                    "延迟悬停显示",
                    "延迟（毫秒）",
                    "300",
                    Number(0, i32::MAX),
                    [460, 372, 267],
                )?;
                self.label(
                    "在「顶部按钮」页设置单行或多行布局、显示的分类和按钮文字。",
                    [176, 417, 551, 24],
                )?;
            }
            Page::Appearance => {
                self.box_at("界面", 10, 78)?;
                self.choice(
                    cfg,
                    "界面风格",
                    "界面风格",
                    &["现代", "经典"],
                    [176, 39, 266],
                )?;
                self.choice(
                    cfg,
                    "深浅主题切换",
                    "主题",
                    &["跟随系统", "浅色", "深色"],
                    [460, 39, 267],
                )?;
                self.box_at("颜色与字体", 101, 202)?;
                self.field(cfg, "菜单背景颜色", "菜单背景色", "", Text, [176, 132, 266])?;
                self.field(cfg, "现代UI强调色", "现代强调色", "", Text, [460, 132, 267])?;
                self.field(cfg, "窗口背景颜色", "窗口背景色", "", Text, [176, 174, 266])?;
                self.field(cfg, "窗口字体颜色", "文字颜色", "", Text, [460, 174, 267])?;
                self.field(cfg, "窗口字体名称", "字体名称", "", Text, [176, 216, 266])?;
                self.field(
                    cfg,
                    "窗口字体大小",
                    "字号",
                    "9",
                    Number(1, 256),
                    [460, 216, 267],
                )?;
                self.label(
                    "颜色填写六位 RRGGBB，例如 0F8A6A。留空使用内置颜色或字体。",
                    [176, 262, 551, 24],
                )?;
                self.box_at("透明度", 315, 142)?;
                self.field(
                    cfg,
                    "现代UI透明度",
                    "现代（200–255）",
                    "255",
                    Number(200, 255),
                    [176, 350, 266],
                )?;
                self.field(
                    cfg,
                    "窗口透明度",
                    "经典（0–255）",
                    "245",
                    Number(0, 255),
                    [460, 350, 267],
                )?;
                self.label("255 表示完全不透明，数值越小越透明。\r\n如果窗口不可见，可从托盘菜单重新打开设置。",[176,392,551,53])?;
            }
            Page::Buttons => {
                self.box_at("跟随窗口顶部按钮", 10, 447)?;
                self.choice(
                    cfg,
                    "分组按钮布局",
                    "分组按钮布局",
                    &["单行模式", "多行模式"],
                    [176, 38, 300],
                )?;
                self.label("单行左右滚动，多行自动换行。", [488, 41, 246, 25])?;
                self.label(
                    "勾选要显示的按钮。右侧可更改按钮文字，留空使用默认名称。",
                    [176, 80, 552, 25],
                )?;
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
                    let y = 119 + i as i32 * 47;
                    self.check(cfg, key, label, true, [178, y, 227])?;
                    self.field(cfg, title_key, "按钮文字", default, Text, [406, y, 318])?;
                }
            }
            Page::Search => {
                self.box_at("Everything 搜索", 10, 156)?;
                self.check(
                    cfg,
                    "启用ev进行搜索",
                    "使用 Everything 扩展搜索范围",
                    true,
                    [176, 39, 551],
                )?;
                self.field(
                    cfg,
                    "返回的最多结果次数",
                    "最多返回条数",
                    "150",
                    Number(1, i32::MAX),
                    [176, 81, 266],
                )?;
                self.field(
                    cfg,
                    "搜索延迟",
                    "延迟（毫秒）",
                    "200",
                    Number(0, i32::MAX),
                    [460, 81, 267],
                )?;
                self.label(
                    "需要先运行 Everything。未运行时仍可在已收集的路径中搜索。",
                    [176, 124, 551, 27],
                )?;
                self.box_at("Everything 排除条件", 179, 278)?;
                self.edit(
                    "ev排除列表",
                    cfg.get("ev排除列表", ""),
                    Kind::Value("", Query),
                    [176, 211, 551, 152],
                )?;
                self.label("按 Everything 语法输入。可分行编辑，保存时自动用空格连接。\r\n例如排除系统目录与回收站：\r\n!C:\\Windows* !?:\\$RECYCLE.BIN*",[176,376,551,70])?;
            }
            Page::Advanced => {
                self.label(
                    "个人配置.ini 全文　·　包含其他页面的修改、注释和自定义配置。",
                    [160, 15, 584, 24],
                )?;
                self.edit("个人配置.ini", &cfg.text(), Kind::Ini, [160, 47, 584, 375])?;
                self.label(
                    "切换页面时解析此处内容。Ctrl+A 全选，Ctrl+S 保存。",
                    [160, 435, 584, 26],
                )?;
            }
            Page::About => {
                self.box_at("XiaoYao 快速跳转", 10, 211)?;
                self.label(concat!("XY QuickJump Rust  ",env!("CARGO_PKG_VERSION"),"\r\n\r\n在打开或保存对话框中，快速跳转到已打开的文件夹。\r\n支持资源管理器、Directory Opus、Total Commander、\r\nDouble Commander、XYplorer 和 Q-Dir。\r\n\r\n原作者：逍遥　https://github.com/lch319/XiaoYao_QuickJump"),[176,43,551,169])?;
                self.box_at("使用统计", 234, 151)?;
                let panel = i64::from(cfg.num("自动弹出常驻窗口次数", 0));
                let menu = i64::from(cfg.num("自动弹出菜单计数", 0));
                let manual = i64::from(cfg.num("手动弹出计数", 0));
                self.label(&format!("自动弹出跟随窗口：{panel} 次\r\n自动弹出菜单：{menu} 次\r\n手动呼出：{manual} 次\r\n合计：{} 次",panel+menu+manual),[176,265,551,107])?;
                self.label(
                    "配置文件位于程序目录。高级配置页可以查看和修改完整内容。",
                    [164, 406, 576, 49],
                )?;
            }
        }
        Ok(())
    }
}
