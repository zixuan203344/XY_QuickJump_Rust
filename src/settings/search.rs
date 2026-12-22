use super::*;

const DIAGNOSIS: &str = "窗口诊断";

#[derive(Default)]
pub(super) struct Search {
    query: String,
    results: Vec<Hit>,
}

#[derive(Clone, Copy)]
struct Hit {
    page: Page,
    page_name: &'static str,
    group: usize,
    key: &'static str,
    label: &'static str,
}

impl Search {
    pub(super) fn active(&self) -> bool {
        !self.query.is_empty()
    }

    fn filter(&mut self, query: &str, cfg: &Config) {
        self.query.clear();
        self.query.push_str(query);
        self.results.clear();
        for &(page, page_name) in PAGES {
            let mut add =
                |group, key: &'static str, label: &'static str, keywords: &str, extra: &[&str]| {
                    let parts = [page_name, key, label, keywords];
                    if query.split_whitespace().all(|word| {
                        parts.iter().chain(extra).any(|part| {
                            part.as_bytes()
                                .windows(word.len())
                                .any(|s| s.eq_ignore_ascii_case(word.as_bytes()))
                        })
                    }) {
                        self.results.push(Hit {
                            page,
                            page_name,
                            group,
                            key,
                            label,
                        });
                    }
                };
            if page == Page::Favorites {
                for (group, &(section, enabled, name, default)) in
                    pages::FAVORITES.iter().enumerate()
                {
                    if group == 0 {
                        add(
                            group,
                            section,
                            "主列表",
                            "路径列表 添加目录 文件夹 变量",
                            &[],
                        );
                    } else {
                        let tab = ["主列表", "分组1", "分组2", "分组3", "分组4", "分组5"][group];
                        let aliases = [tab, section, default, cfg.get(name, default)];
                        add(group, section, "路径列表", "添加目录 文件夹 变量", &aliases);
                        add(group, enabled, "启用此组", "开关", &aliases);
                        add(group, name, "显示名称", "分组名称 重命名", &aliases);
                    }
                }
            } else {
                for &(key, label, keywords) in fields(page) {
                    add(0, key, label, keywords, &[]);
                }
            }
        }
        // Keep page order within each rank, but Enter on a complete INI key
        // should not land on a different field that happens to mention it.
        self.results.sort_by_key(|hit| {
            if hit.key.eq_ignore_ascii_case(query) {
                0
            } else if hit.page_name == query || hit.label.eq_ignore_ascii_case(query) {
                1
            } else {
                2
            }
        });
    }
}

impl Form {
    pub(super) unsafe fn filter_settings(&mut self, draft: &mut Config) -> Result<()> {
        let text = window_text(GetDlgItem(self.hwnd, SEARCH));
        let query = text.trim();
        // Posted EN_CHANGE messages can refer to the same edit, or to our own clear.
        if self.search.query.eq_ignore_ascii_case(query) {
            return Ok(());
        }
        if query.is_empty() {
            self.clear_search();
        } else {
            if !self.search.active() && !self.collect(draft) {
                self.clear_search();
                return Ok(());
            }
            self.search.filter(query, draft);
        }
        self.render(draft)
    }

    pub(super) unsafe fn clear_search(&mut self) {
        self.search.query.clear();
        self.search.results.clear();
        let edit = GetDlgItem(self.hwnd, SEARCH);
        if GetWindowTextLengthW(edit) != 0 {
            SetWindowTextW(edit, w!(""));
        }
    }

    pub(super) unsafe fn draw_results(&mut self) -> Result<()> {
        let count = self.search.results.len();
        if count == 0 {
            self.section("没有找到匹配的设置", 12)?;
            return self.label(
                "请尝试其他名称、配置键或页面名。按 Esc 返回原页。",
                [176, 48, 551, 24],
            );
        }
        self.section(
            &format!("搜索结果（{count}）    单击定位，↑ ↓ 选择，回车打开，Esc 返回"),
            12,
        )?;
        let list = self.control(
            w!("LISTBOX"),
            "",
            WS_TABSTOP | WS_VSCROLL | (LBS_NOTIFY | LBS_NOINTEGRALHEIGHT) as u32,
            RESULTS,
            [176, 44, 551, 350],
        )?;
        SendMessageW(list, LB_SETITEMHEIGHT, 0, self.px(26) as isize);
        for hit in &self.search.results {
            let title = if hit.group == 0 {
                format!("  {}　›　{}", hit.page_name, hit.label)
            } else {
                format!(
                    "  {}　›　分组 {}　›　{}",
                    hit.page_name, hit.group, hit.label
                )
            };
            ensure!(
                SendMessageW(list, LB_ADDSTRING, 0, wide(&title).as_ptr() as isize) >= 0,
                "无法显示设置搜索结果。"
            );
        }
        // No initial selection: the first row must fire LBN_SELCHANGE on click too.
        Ok(())
    }

    pub(super) unsafe fn open_result(&mut self, draft: &Config) -> Result<()> {
        let list = GetDlgItem(self.hwnd, RESULTS);
        if list.is_null() {
            return Ok(());
        }
        let index = SendMessageW(list, LB_GETCURSEL, 0, 0) as usize;
        let Some(&hit) = self.search.results.get(index) else {
            return Ok(());
        };
        self.clear_search();
        self.page = hit.page;
        if hit.page == Page::Favorites {
            self.group = hit.group;
        }
        self.render(draft)?;
        let target = if matches!(hit.page, Page::About | Page::Donate) {
            // Read-only pages have no bound input fields.
            let tab = PAGES.iter().position(|p| p.0 == hit.page).unwrap();
            GetDlgItem(self.hwnd, NAV + tab as i32)
        } else if hit.key == DIAGNOSIS {
            GetDlgItem(self.hwnd, PICK_DIAGNOSE)
        } else if hit.page == Page::Appearance && self.input(hit.key).is_null() {
            // Searching must not unlink the two surfaces. Focus the switch
            // that reveals the requested controls instead.
            let scope = if let Some(i) = palette::SCOPES.iter().position(|&s| s == hit.key) {
                i
            } else if palette::MENU.keys().any(|k| k == hit.key)
                || matches!(hit.key, "菜单行内留白" | "菜单名称列宽")
            {
                palette::Scope::Menu as usize
            } else {
                palette::Scope::Panel as usize
            };
            GetDlgItem(self.hwnd, LOOK + scope as i32)
        } else {
            self.input(hit.key)
        };
        // Focus the choice that enables an inactive setting.
        let target = if IsWindowEnabled(target) == 0 {
            match hit.page {
                Page::Appearance if hit.key.starts_with("彩虹外框") => self.input("彩虹外框"),
                Page::Appearance => self.input("界面风格"),
                Page::Panel => self.input("窗口位置"),
                Page::Menu if hit.key == "文件夹名显示在前" => self.input("只显示文件夹名"),
                _ => target,
            }
        } else {
            target
        };
        SendMessageW(self.hwnd, WM_NEXTDLGCTL, target as usize, 1);
        Ok(())
    }

    pub(super) unsafe fn search_key(&mut self, msg: &MSG, draft: &Config) -> Result<bool> {
        if msg.message == WM_LBUTTONDOWN
            && self.search.active()
            && msg.hwnd == GetDlgItem(self.hwnd, RESULTS)
        {
            // A keyboard selection is only a highlight. Clicking that same row
            // must still notify the dialog; LB_SETCURSEL itself does not notify.
            SendMessageW(msg.hwnd, LB_SETCURSEL, usize::MAX, 0);
            return Ok(false);
        }
        if msg.message != WM_KEYDOWN || (msg.hwnd != self.hwnd && IsChild(self.hwnd, msg.hwnd) == 0)
        {
            return Ok(false);
        }
        let key = msg.wParam as u16;
        let edit = GetDlgItem(self.hwnd, SEARCH);
        if GetKeyState(VK_CONTROL as i32) < 0 && (key == VK_F || (key == VK_A && msg.hwnd == edit))
        {
            SetFocus(edit);
            SendMessageW(edit, EM_SETSEL, 0, -1);
            return Ok(true);
        }
        if key == VK_ESCAPE && self.search.active() {
            self.clear_search();
            self.render(draft)?;
            SetFocus(edit);
            return Ok(true);
        }
        if !matches!(key, VK_UP | VK_DOWN | VK_RETURN) {
            return Ok(false);
        }
        let list = GetDlgItem(self.hwnd, RESULTS);
        if msg.hwnd != edit && msg.hwnd != list {
            return Ok(false);
        }
        if list.is_null() {
            return Ok(key == VK_RETURN);
        }
        let selected = SendMessageW(list, LB_GETCURSEL, 0, 0);
        let last = self.search.results.len() as isize - 1;
        let next = match key {
            VK_UP if selected < 0 => last,
            VK_UP => (selected - 1).max(0),
            VK_DOWN => (selected + 1).min(last),
            _ => selected.max(0),
        };
        if selected != next {
            SendMessageW(list, LB_SETCURSEL, next as usize, 0);
        }
        if key == VK_RETURN {
            self.open_result(draft)?;
        }
        Ok(true)
    }
}

// INI key, visible setting name, additional search terms. No page controls
// (in particular the font picker and live preview) are created to build this index.
fn fields(page: Page) -> &'static [(&'static str, &'static str, &'static str)] {
    match page {
        Page::General => &[
            ("只保留核心后台", "只保留核心后台", "启动与后台 隐藏托盘 按需显示跳转窗口"),
            ("开机自启", "开机自启", "开机启动 自动启动 自启动"),
            ("管理员启动", "以管理员身份启动", "权限 提权"),
            ("隐藏软件托盘图标", "隐藏托盘图标", "通知区域"),
            ("列表自动刷新", "列表自动刷新", "当前 分组 文件管理器 已打开目录 资源管理器 标签 同步"),
            ("自动跳转目录", "自动跳转目录", "重新激活 切回 文件选择器 文件管理器 上次活动目录 跟随"),
            (SHORTCUTS[0], "文件对话框快捷键 · 呼出菜单", "录制 组合键"),
            (SHORTCUTS[1], "文件对话框快捷键 · 一键跳转", "录制 组合键"),
            (
                SHORTCUTS[2],
                "文件对话框快捷键 · 呼出跟随窗口",
                "录制 组合键",
            ),
            (SHORTCUTS[3], "全局快捷键 · 呼出菜单", "录制 组合键"),
            (SHORTCUTS[4], "全局快捷键 · 呼出跟随窗口", "录制 组合键"),
            (
                "全局性菜单项功能",
                "全局快捷键 · 选择路径后",
                "复制到剪切板 剪贴板 直接打开",
            ),
        ],
        Page::Jump => &[
            ("自动弹出常驻窗口", "自动弹出跟随窗口", "打开对话框时"),
            ("自动弹出菜单", "自动弹出菜单", "打开对话框时"),
            ("延迟自动弹出时间", "自动弹出延迟（毫秒）", "打开对话框时"),
            (
                jump::AUTO_KEYS[0],
                "默认跳转模式",
                concat!(
                    "打开对话框时 不自动跳转 上次活动的文件管理器目录 最近跳转的历史目录 指定默认目录 ",
                    "Explorer.exe 资源管理器 Directory Opus dopus 自动跳到文件管理器的活动目录 ",
                    "自动跳转到默认路径 自动跳转到默认目录 历史路径设为默认路径 将最近的历史路径设为默认",
                ),
            ),
            ("默认路径", "默认路径", "固定目录 默认目录 浏览"),
            (
                jump::MODE,
                "全局跳转方式",
                "智能跳转 标准对话框优先 目录树定位并确认 目录树智能确认 文件名输入框 兼容",
            ),
            (jump::PROTECT, jump::PROTECT, "防误发送 发送窗口 附件"),
            (
                xyjump::target::JUMP_RULES,
                "应用程序独立跳转规则",
                "进程名称 窗口标题 跳转方式 点选窗口 添加 增加 编辑 删除 启用 停用 Qt通用跳转",
            ),
            ("历史跳转保留数", "历史保留条数", "历史记录 数量"),
            (DIAGNOSIS, "探测", "文件选择窗口 文件夹选择窗口 点选 窗口探测 控件结构 复制报告 反馈 适配"),
            ("自动按修改时间排序", "跳转后按修改时间排序", ""),
            ("修改时间排序方向", "排序方向", "升序 降序"),
            ("不存在时新建", "目标目录不存在时新建", "创建文件夹"),
        ],
        Page::Favorites => &[], // Indexed by group from pages::FAVORITES.
        Page::Rules => &[
            (
                DIAGNOSIS,
                DIAGNOSIS,
                "点选窗口 进程 窗口类名 UIA 控件结构 窗口类型 跳转方式 失败原因 复制报告",
            ),
            (
                "窗口列表1",
                "自动弹出（白名单）",
                "允许 点选窗口 标题 类名 进程 ahk_class ahk_exe",
            ),
            (
                "窗口列表2",
                "屏蔽自动弹出（黑名单）",
                "阻止 点选窗口 标题 类名 进程 ahk_class ahk_exe",
            ),
            (
                "屏蔽xiaoyao程序列表",
                "屏蔽程序",
                "禁用 排除 进程 程序黑名单",
            ),
        ],
        Page::Menu => &[
            ("是否加载图标", "显示图标", "菜单显示"),
            ("只显示文件夹名", "只显示文件夹名", ""),
            ("文件夹名显示在前", "文件夹名显示在前", ""),
            ("失效路径显示设置", "显示失效路径", "无效路径"),
            ("常用路径最多显示数量", "常用直显上限", "常用路径上限 快捷菜单 更多常用"),
            (
                "替换双斜杠单反斜杠双引号",
                "规范常用路径中的斜杠并移除双引号",
                "",
            ),
            ("弹出位置X坐标", "水平偏移 X", "菜单相对位置 横向"),
            ("弹出位置Y坐标", "垂直偏移 Y", "菜单相对位置 纵向"),
            (
                "DirectoryOpus全标签路径",
                "获取 Directory Opus 全部标签",
                "文件管理器 dopus 当前标签",
            ),
            (
                "DO的收藏夹",
                "获取 Directory Opus 收藏夹",
                "文件管理器 dopus do收藏夹",
            ),
            (
                SHORTCUTS[5],
                "发送给 DC 的键",
                "文件管理器 Double Commander 导出标签路径 录制 快捷键 组合键",
            ),
        ],
        Page::Quick => &[
            (quick_menu::SECTION,"菜单项与顺序","Ctrl+G 勾选 显示 拖动 排序 名称 快捷字母 分隔线 子菜单 缩进 路径来源 直接展开 更多常用 显示此电脑子菜单 我的电脑 历史打开 关闭菜单"),
            (quick_menu::ALIGN,"两段式对齐","文件夹名 路径名 两列 左对齐"),
        ],
        Page::Panel => &[
            (
                "窗口位置",
                "窗口位置",
                "两侧 上下 横向 单行 工具栏 下方 上方",
            ),
            (
                "按钮展开方式",
                "按钮展开方式",
                "两侧 上下 工具栏 点击展开 划过展开 鼠标悬停 切换分组 下拉列表",
            ),
            (
                "窗口初始坐标x",
                "初始坐标 X",
                "窗口位置 父窗口 鼠标位置 水平",
            ),
            (
                "窗口初始坐标y",
                "初始坐标 Y",
                "窗口位置 父窗口 鼠标位置 垂直",
            ),
            ("工具栏水平偏移", "工具栏偏移 X", "上下 水平 横向 坐标 停靠"),
            ("工具栏垂直偏移", "工具栏间距 Y", "工具栏偏移 Y 上下 垂直 纵向 坐标 停靠 紧贴 重叠"),
            ("窗口初始宽度", "列表宽度", "初始宽度 窗口大小 尺寸 两侧 上下 展开"),
            ("窗口初始高度", "列表高度", "初始高度 窗口大小 尺寸 两侧 上下 展开"),
            (
                "初始文本框内容",
                "初始内容",
                "当前打开 常用路径 历史打开 全部路径 do收藏夹",
            ),
            ("名称列最大宽度", "经典名称列宽", "名称列最大宽度 列宽"),
            ("窗口文本行距", "文本行距", "行间距 行高"),
            ("隐藏标题栏", "隐藏标题栏", ""),
            ("单击运行跳转", "单击路径直接跳转", "点击"),
            ("悬停提示状态", "鼠标悬停时显示提示", "悬停提示"),
            ("延迟悬停显示", "悬停提示延迟（毫秒）", "鼠标"),
        ],
        Page::Appearance => &[
            ("跳转窗口","跳转窗口","独立 外观 模式"),
            ("快捷菜单","快捷菜单外观","独立 外观 模式 Ctrl+G"),
            ("联动设置","联动设置","外观模式 同步 一起 跟随外观"),
            (quick_menu::THEME,"快捷菜单主题","配色 默认 晴海 松石 紫藤 琥珀 蔷薇 青苔"),
            (quick_menu::MODE,"快捷菜单明暗","明暗模式 深色 浅色 跟随系统"),
            ("快捷菜单风格","快捷菜单风格","现代 经典 WPF UI WinUI 3 MahApps.Metro WPFDevelopers Rubyer WPF"),
            ("菜单强调色","菜单强调色","快捷菜单 RGB 颜色"),
            ("菜单文字颜色","菜单文字颜色","快捷菜单 RGB 颜色"),
            ("菜单路径颜色","菜单路径文字色","两段式 对齐 颜色"),
            ("菜单字体名称","菜单字体名称","快捷菜单 字体"),
            ("菜单字体大小","菜单字号","快捷菜单 字号"),
            ("菜单行内留白","菜单行内留白","快捷菜单 高度 行距 间距"),
            ("菜单名称列宽","菜单名称列宽","快捷菜单 两段式 名称列最大宽度"),
            ("窗口列表底色","列表底色","跳转窗口 背景色 卡片"),
            ("界面风格", "界面风格", "现代 经典 WPF UI WPFUI Fluent 流畅设计 WinUI 3 MahApps.Metro WPFDevelopers Rubyer WPF"),
            (
                palette::KEY,
                "配色主题",
                "界面风格 默认 晴海 松石 紫藤 琥珀 蔷薇 青苔 蓝 绿 紫 橙 粉",
            ),
            (
                "深浅主题切换",
                "明暗模式",
                "主题 跟随系统 浅色 深色 暗色 夜间模式",
            ),
            ("菜单背景颜色", "菜单背景色", "选色 RGB"),
            ("现代UI强调色", "界面强调色", "现代强调色 WPF UI 颜色 选色 RGB"),
            ("窗口背景颜色", "窗口背景色", "选色 RGB"),
            ("窗口字体颜色", "文字颜色", "文字色 选色 RGB"),
            ("窗口字体名称", "字体名称", ""),
            ("窗口字体大小", "字号", "文字大小"),
            ("现代UI透明度", "现代透明度", "不透明"),
            ("窗口透明度", "经典透明度", "不透明"),
            ("WPF UI透明度", "WPF UI 透明度", "不透明 WPFUI Fluent"),
            ("WinUI 3透明度", "WinUI 3 透明度", "不透明 WinUI3"),
            ("MahApps.Metro透明度", "MahApps.Metro 透明度", "不透明 Metro"),
            ("WPFDevelopers透明度", "WPFDevelopers 透明度", "不透明"),
            ("Rubyer WPF透明度", "Rubyer WPF 透明度", "不透明"),
            ("彩虹外框", "彩虹外框", "外框跑马灯 边框 外轮廓 流动 动画 渐变 灯效"),
            ("彩虹外框速度", "彩虹外框速度", "跑马灯 边框 流速 动画 快慢"),
            ("彩虹外框粗细", "彩虹外框粗细", "跑马灯 边框 宽度 线宽 厚度 像素"),
        ],
        Page::Buttons => &[
            (
                "分组按钮布局",
                "分组按钮布局",
                "跟随窗口 单行模式 多行模式 滚动 换行",
            ),
            ("自定义_当前打开", "显示当前打开", ""),
            ("自定义_当前打开_文本", "当前打开 · 按钮文字", "名称"),
            ("自定义_常用路径", "显示常用路径", ""),
            ("自定义_常用路径_文本", "常用路径 · 按钮文字", "名称"),
            ("自定义_历史打开", "显示历史打开", ""),
            ("自定义_历史打开_文本", "历史打开 · 按钮文字", "名称"),
            ("自定义_全部路径", "显示全部路径", ""),
            ("自定义_全部路径_文本", "全部路径 · 按钮文字", "名称"),
            ("自定义_do收藏夹", "显示 Directory Opus 收藏夹", "dopus"),
            (
                "自定义_do收藏夹_文本",
                "Directory Opus 收藏夹 · 按钮文字",
                "名称 dopus",
            ),
            ("自定义_粘贴", "显示粘贴", ""),
            ("自定义_粘贴_文本", "粘贴 · 按钮文字", "名称"),
            ("自定义_更多", "显示更多", ""),
            ("自定义_更多_文本", "更多 · 按钮文字", "名称"),
        ],
        Page::Search => &[
            ("启用ev进行搜索", "使用 Everything 扩展搜索范围", ""),
            (
                sdk::KEY,
                "Everything64.dll 路径",
                "SDK 自动识别 插件 plugin 浏览 自定义 文件",
            ),
            (
                "返回的最多结果次数",
                "Everything · 最多返回条数",
                "ev 结果数量 上限",
            ),
            ("搜索延迟", "Everything · 延迟（毫秒）", "ev"),
            ("ev排除列表", "Everything 排除条件", "过滤 排除目录 回收站"),
        ],
        Page::Advanced => &[(
            "个人配置.ini",
            "个人配置.ini 全文",
            "配置文件 编辑器 源码 注释",
        )],
        Page::Donate => &[("", "捐赠与赞赏", "支持作者 微信 支付宝 捐赠码 赞赏码 扫码 放大")],
        Page::About => &[(
            "",
            "XYJump · 作者、GitHub、检查更新与统计",
            concat!(
                "版本 ",
                env!("CARGO_PKG_VERSION"),
                " 重构作者 ",
                env!("CARGO_PKG_AUTHORS"),
                " 逍遥 项目 仓库 发布 自动更新 立即更新 升级 下载 新版本 自动弹出常驻窗口次数 自动弹出菜单计数 手动弹出计数"
            ),
        )],
    }
}
