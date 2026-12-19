# <img src="assets/quickjump.svg" width="40" alt=""> XY QuickJump Rust

Windows x64 文件对话框快速跳转。用 Rust、Win32、Shell COM 和 UI Automation 重写 XiaoYao 快速跳转，不需要 AutoHotkey。核心与图形界面是两个独立进程，使用同目录配置。

## 选择运行方式

| 入口 | 行为 |
| --- | --- |
| `xy-quickjump.exe` | 蓝色箭头文件夹。显示托盘，连接或启动同目录核心；提供菜单、跟随面板、搜索和设置。 |
| `xy-quickjump.exe --settings` | 直接打开设置。图形程序已在运行时，再运行一次也能打开设置。 |
| `xy-quickjump-core.exe` | 青色闪电文件夹。可单文件部署。无托盘、菜单和跟随窗口；保留 `Ctrl+F` 一键跳转、自动跳转、程序和窗口规则、历史记录。 |
| `xy-quickjump-core.exe --reload` | 通知已运行的核心重读配置。 |
| `xy-quickjump-core.exe --stop` | 停止独立后台。完整模式请从托盘选择「退出」，同时退出两个进程。 |

**只保留后台**：设置 → 常规与快捷键 → 勾选「只保留核心后台」→ 保存。图形进程退出，核心继续运行；若已启用开机自启，启动项也指向核心。恢复界面时运行 `xy-quickjump.exe`，取消勾选后保存。仅隐藏托盘图标不会关闭图形进程。

## 构建与发布

安装 Rust stable MSVC、Visual Studio C++ 生成工具及 Windows SDK。在本目录运行 PowerShell：

```powershell
.\package.ps1
.\dist\xy-quickjump.exe --settings
```

发布目录为 `dist/`，包含两个已嵌入图标的 EXE 和 `辅助/` 下的 `Everything64.dll`、`get_tabs.lua`。完整部署复制整个目录；仅需后台时可单独复制 `xy-quickjump-core.exe`。`target/` 是构建缓存，不用于分发。重新打包前请退出程序；脚本仅更新这四个文件，若直接在发布目录运行过，分享前请移走个人配置和历史。

依赖已缓存时可运行 `.\package.ps1 -Offline`。只构建核心：`cargo build --release --locked --bin xy-quickjump-core`。运行 `cargo test --locked` 执行单元测试。

## 操作

1. 在文件管理器打开目标目录，再打开任意支持的文件对话框。`Ctrl+F` 选取最近活动的文件管理器路径；`Ctrl+G` 弹出菜单；`Ctrl+D` 显示跟随窗口或聚焦已有搜索框。后两个热键仅在图形程序运行时注册。
2. 菜单支持数字和字母加速键。按住 `Shift` 选择复制路径，按住 `Ctrl` 选择在资源管理器中打开。全局热键默认留空，可另设为在普通窗口中复制或打开。
3. 面板按当前打开、常用、历史、全部、DO 收藏及自定义分组浏览。在「设置 → 顶部按钮 → 分组按钮布局」选择「单行模式」（默认，放不下时左右滚动）或「多行模式」（随窗口宽度自动换行，不显示左右箭头）。保存后已打开的面板同步更新。输入关键词过滤，回车或双击执行；右键维护常用和默认路径。Everything 不可用时仍可本地过滤。
4. 在「自动与跳转」分别设置弹出、默认目录与跳转方式。自动跳到文件管理器路径开启时只取活动路径，无可用管理器则不跳；否则可用历史首条或固定默认目录。程序屏蔽同时禁用热键与自动动作，窗口黑名单仅排除自动动作。

在「设置 → 外观」点击「选色」或输入六位十六进制颜色，字体可以从系统字体列表选择，也可输入名称前缀自动补全。留空恢复默认。数值框支持上下箭头和鼠标滚轮，每格增减 1，按住 `Ctrl` 每格增减 5。多行编辑区只在内容超出时显示对应方向的滚动条。

### 设置窗口

- 调整窗口大小时，常用路径、窗口规则和高级配置等编辑区会随之扩展。底栏左侧支持跨页搜索，按 `Ctrl+F` 进入搜索框；输入关键词后单击结果或按回车定位。
- 打开「外观」后，当前显示器内会出现只读样式预览。修改风格、主题、颜色、字体、字号或透明度可直接查看效果；预览不接收点击，也不会触发跳转。空间不足时预览可停靠在窗体内部。
- 「恢复本页默认」只影响当前页或当前路径分组；高级配置页可撤销全部修改。「恢复全部默认」需确认，并重置常用路径和窗口规则，不删除跳转历史和使用统计。修改仅在点击「保存」后写入，点击「取消」放弃。

## 配置迁移

首次运行在 EXE 目录创建 `个人配置.ini`，默认普通权限、自动跟随开启，自动跳转关闭。请使用可写目录。旧版用户先退出两版，备份并**复制**原 `个人配置.ini` 与 `ICO\历史跳转.ini` 到对应位置。支持带 BOM 的 UTF-16 LE、UTF-8 及本机 ANSI，写回为 UTF-16 LE。不要让两版争用热键。旧配置中的「管理员启动」会影响图形程序的启动权限。

```ini
[基础配置]
只保留核心后台=关闭
一键跳转热键=^f
自动跳转到默认路径=开启
默认路径=%A_MyDocuments%
历史路径设为默认路径=关闭
历史跳转保留数=5

[常用路径]
%A_Desktop%
D:\下载?我的下载
ahk_exe QQ.exe=D:\接收文件

[窗口列表1]
选择解压路径 ahk_class #32770 ahk_exe Bandizip.exe
[窗口列表2]
ahk_exe IDMan.exe
```

完整模板见 [assets/default.ini](assets/default.ini)。热键修饰符为 `^` Ctrl、`!` Alt、`+` Shift、`#` Win，可配字母、数字、功能键等；不执行 AHK 脚本表达式。常用路径支持 `?别名`、进程限定、环境变量、常见 `A_` 目录及日期变量。子分类使用 `[常用路径1]` 到 `[常用路径5]`。历史按真实路径去重，默认保留 5 条。`常驻窗口.dat` 保存跟随目标，恢复时校验窗口和进程。后台最近一次错误见 `核心错误.log`。

## 可选集成与限制

- 资源管理器使用 Shell COM。Directory Opus 使用 `dopusrt.exe`、标签信息与 `favorites.ofv`；Total Commander、XYplorer 使用窗口消息和剪贴板；Q-Dir 提取控件中的目录。
- Double Commander 新增 `cm_ExecuteScript` 按钮，参数为 `辅助\get_tabs.lua` 的完整路径，绑定 `Ctrl+Shift+F12`，在杂项中启用标题栏显示当前目录。
- Everything 需运行 64 位 SDK 可连接的实例并保留 `辅助\Everything64.dll`；1.5a 可将 `alpha_instance` 设为 `false`。
- 标准、旧式、目录树和 WPS 自绘对话框采用不同导航策略。特殊窗口可通过规则补充，实际支持取决于应用暴露的控件、目录可访问性及双方权限。跳转异常时检查权限和路径，或切换跳转方式。自定义窗口规则不保证每种私有控件都能操作。
- `assets/get_tabs.lua`、`assets/Everything64.dll` 沿用原项目资源。Everything SDK 属于 [voidtools](https://www.voidtools.com/support/everything/sdk/)。WPS 适配使用 Windows UI Automation API，不加载原 AHK UIA 库。迁移范围与验收见 [PLAN.md](PLAN.md)。
