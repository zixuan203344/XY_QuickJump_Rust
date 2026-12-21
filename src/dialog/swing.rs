//! SunAwtDialog is shared by Swing file choosers and ordinary application
//! dialogs. A class/title rule alone must never enable typed navigation.
mod layout;
use super::{post_key, send_picker, Target, Window};
use anyhow::{bail, ensure, Result};
use layout::{Ink, Layout, View};
use std::{
    path::Path,
    thread::sleep,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, VK_CONTROL, VK_DELETE, VK_END, VK_HOME, VK_MENU, VK_SHIFT,
        },
        WindowsAndMessaging::*,
    },
};

pub(super) fn candidate(window: &Window) -> bool {
    window.class == "SunAwtDialog"
        && ["javaw.exe", "java.exe"]
            .iter()
            .any(|name| window.exe.eq_ignore_ascii_case(name))
}

fn file_title(title: &str) -> bool {
    let title = title.trim();
    [
        "打开",
        "打開",
        "选择文件",
        "選擇檔案",
        "保存",
        "另存为",
        "另存為",
        "Open",
        "Open File",
        "Select File",
        "Save",
        "Save As",
    ]
    .iter()
    .any(|s| s.eq_ignore_ascii_case(title))
}

pub(super) struct Chooser {
    target: Target,
    view: View,
    layout: Layout,
}

pub(super) fn inspect(target: Target, window: &Window) -> Option<Chooser> {
    if !candidate(window)
        || !file_title(&window.title)
        || send_picker(&window.exe, &window.title, "")
        || unsafe { IsWindowVisible(target.hwnd) == 0 || IsIconic(target.hwnd) != 0 }
    {
        return None;
    }
    let view = View::new(target)?;
    let layout = view.layout()?;
    Some(Chooser {
        target,
        view,
        layout,
    })
}

impl Chooser {
    pub(super) fn description(&self) -> &'static str {
        if self.view.read(self.layout).0.blank() {
            "识别类型：Java Swing 文件选择器\n已定位：目录栏、文件视图、文件名框、文件类型及操作按钮\n可用方式：Swing 目录过滤导航（文件名框须为空且有焦点）"
        } else {
            "识别类型：Java Swing 文件选择器\n可用方式：Swing 目录过滤导航（请先清空文件名并单击输入框）"
        }
    }

    fn focused(&self) -> bool {
        self.target.active()
            && self.target.focused() == Some(self.target.hwnd)
            && [VK_CONTROL, VK_MENU, VK_SHIFT]
                .iter()
                .all(|key| unsafe { GetAsyncKeyState(*key as i32) >= 0 })
    }

    fn sample(&mut self) -> Result<(Ink, Ink)> {
        ensure!(self.focused(), "Java 文件选择器已失去焦点");
        ensure!(
            self.view.capture(self.target, false),
            "Java 选择器大小或控件已改变"
        );
        Ok(self.view.read(self.layout))
    }

    fn wait(&mut self, test: impl Fn(Ink, Ink) -> bool, error: &str) -> Result<Ink> {
        let deadline = Instant::now() + Duration::from_millis(1800);
        let mut previous: Option<(Ink, Ink)> = None;
        loop {
            let (edit, filter) = self.sample()?;
            // AWT dispatches the posted characters asynchronously. The marker
            // may be visible partway through a long path, before the End key.
            if test(edit, filter) {
                if previous.is_some_and(|(e, f)| e.same(edit) && f.same(filter)) {
                    return Ok(edit);
                }
                previous = Some((edit, filter));
            } else {
                previous = None;
            }
            ensure!(Instant::now() < deadline, "{error}");
            sleep(Duration::from_millis(32));
        }
    }

    fn type_text(&self, text: &str) -> Result<()> {
        for unit in text.encode_utf16() {
            ensure!(self.focused(), "Java 文件选择器已失去焦点");
            ensure!(
                unsafe { PostMessageW(self.target.hwnd, WM_CHAR, unit as usize, 1) } != 0,
                "无法写入 Java 文件名框"
            );
        }
        Ok(())
    }

    pub(super) fn jump(mut self, path: &str, method: &mut &'static str) -> Result<()> {
        ensure!(
            Path::new(path).is_absolute()
                && !path.contains(['*', '?', '"'])
                && !path.chars().any(char::is_control),
            "Java 目标路径无效"
        );
        let mut directory = path.replace('/', "\\");
        if !directory.ends_with('\\') {
            directory.push('\\');
        }
        let count = directory.encode_utf16().count() + 1;
        ensure!(count <= 1024, "Java 目录路径过长");
        self.target.activate()?;
        let hwnd = self.target.hwnd;
        let deadline = Instant::now() + Duration::from_millis(1200);
        let original = loop {
            if self.focused() {
                let (edit, filter) = self.sample()?;
                if !edit.blank() {
                    bail!("Java 文件名框已有内容，请先清空再跳转");
                }
                if edit.caret {
                    ensure!(!filter.blank(), "无法读取 Java 文件类型过滤器");
                    break filter;
                }
            }
            ensure!(
                Instant::now() < deadline,
                "请先单击 Java 选择器的空白文件名框，再跳转"
            );
            sleep(Duration::from_millis(35));
        };
        *method = "Java Swing · 目录过滤导航";
        // BasicFileChooserUI handles a glob before approveSelection, including
        // FILES_AND_DIRECTORIES. Never send a bare path to the default button.
        // Establish the wildcard first and verify it in the intended field.
        self.type_text("*")?;
        let marker = self.wait(
            |e, f| e.marker() && e.caret && f.same(original),
            "Java 文件名框未接收过滤标记，未提交选择",
        )?;
        post_key(hwnd, VK_HOME)?;
        self.type_text(&directory)?;
        post_key(hwnd, VK_END)?;
        let entered = self.wait(
            |e, f| e.ends_in(marker) && e.caret && f.same(original),
            "Java 输入框未显示完整的过滤标记，未提交选择",
        )?;
        self.target.enter(hwnd)?;
        // The distinct file-type control changes only after Swing has consumed
        // the directory and applied the glob. The typed text is not proof.
        let result = self.wait(
            |_, filter| !filter.same(original) && filter.marker(),
            "无法确认 Java 目录过滤导航，请检查选择器",
        );
        let (current, filter) = self.sample()?;
        if current.same(entered) {
            self.wait(
                |e, _| e.same(entered) && e.caret,
                "Java 文件名框已失去焦点，未继续操作",
            )?;
            post_key(hwnd, VK_HOME)?;
            for _ in 0..count {
                ensure!(self.focused(), "Java 文件选择器已失去焦点");
                post_key(hwnd, VK_DELETE)?;
            }
        } else if !current.blank() {
            bail!("Java 文件名已被修改，未覆盖新内容");
        }
        // An empty filename resets Swing's temporary GlobFilter to the user's
        // previous filter. Never invoke this action with any filename present.
        self.wait(
            |e, _| e.blank() && e.caret,
            "Java 文件名框未清空，未提交选择",
        )?;
        result?;
        let (empty, active_filter) = self.sample()?;
        ensure!(
            empty.blank() && active_filter.same(filter) && filter.marker(),
            "Java 文件名或文件类型已改变，未提交选择"
        );
        self.target.enter(hwnd)?;
        self.wait(
            |e, f| e.blank() && f.same(original),
            "无法还原 Java 文件类型过滤器",
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ordinary_awt_dialogs_are_not_choosers() {
        assert!(file_title("打开"));
        assert!(file_title("Open File"));
        for title in [
            "文档管理",
            "打开项目设置",
            "发送文件",
            "选择文件夹",
            "登录",
            "",
        ] {
            assert!(!file_title(title));
        }
    }
}
