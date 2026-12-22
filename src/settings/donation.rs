use super::*;
use windows::Win32::{
    Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
        WICConvertBitmapSource, WICDecodeMetadataCacheOnLoad,
    },
    System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER},
    UI::Shell::SHCreateMemStream,
};

const FIRST: i32 = 115;
const CODES: &[(&str, &[u8])] = &[
    #[cfg(wechat_code)]
    (
        "微信赞赏码",
        include_bytes!("../../赞赏码、捐赠码/微信.png"),
    ),
    #[cfg(alipay_code)]
    (
        "支付宝捐赠码",
        include_bytes!("../../赞赏码、捐赠码/支付宝.png"),
    ),
];

pub(super) fn is_card(id: i32) -> bool {
    (FIRST..FIRST + CODES.len() as i32).contains(&id)
}

pub(super) struct Image {
    info: BITMAPINFO,
    pixels: Vec<u8>,
}

fn fit(w: i32, h: i32, area: RECT) -> [i32; 4] {
    let scale = ((area.right - area.left) as f64 / w as f64)
        .min((area.bottom - area.top) as f64 / h as f64)
        .min(1.0);
    let (width, height) = (
        (w as f64 * scale).round() as i32,
        (h as f64 * scale).round() as i32,
    );
    [
        (area.left + area.right - width) / 2,
        (area.top + area.bottom - height) / 2,
        width,
        height,
    ]
}

impl Image {
    unsafe fn decode(factory: &IWICImagingFactory, bytes: &[u8]) -> Result<Self> {
        let stream =
            SHCreateMemStream(Some(bytes)).ok_or_else(|| anyhow::anyhow!("无法读取图片"))?;
        let decoder =
            factory.CreateDecoderFromStream(&stream, null(), WICDecodeMetadataCacheOnLoad)?;
        let bitmap = WICConvertBitmapSource(&GUID_WICPixelFormat32bppPBGRA, &decoder.GetFrame(0)?)?;
        let (mut width, mut height) = (0, 0);
        bitmap.GetSize(&mut width, &mut height)?;
        ensure!(
            (1..=4096).contains(&width) && (1..=4096).contains(&height),
            "图片尺寸须在 1 至 4096 像素之间"
        );
        let mut pixels = vec![0; (width * height * 4) as usize];
        bitmap.CopyPixels(null(), width * 4, &mut pixels)?;
        // GDI ignores alpha. Composite premultiplied PNG pixels on white once.
        for pixel in pixels.chunks_exact_mut(4) {
            let white = 255 - pixel[3];
            for c in &mut pixel[..3] {
                *c = c.saturating_add(white);
            }
        }
        let mut info = BITMAPINFO::default();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        };
        Ok(Self { info, pixels })
    }

    unsafe fn paint(&self, dc: HDC, area: RECT) {
        let (w, h) = (self.info.bmiHeader.biWidth, -self.info.bmiHeader.biHeight);
        let [x, y, width, height] = fit(w, h, area);
        SetStretchBltMode(dc, HALFTONE);
        SetBrushOrgEx(dc, 0, 0, null_mut());
        StretchDIBits(
            dc,
            x,
            y,
            width,
            height,
            0,
            0,
            w,
            h,
            self.pixels.as_ptr().cast(),
            &self.info,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
    }
}

impl Form {
    pub(super) unsafe fn donate(&mut self) -> Result<()> {
        self.section("捐赠与赞赏", 12)?;
        self.label(
            "如果 XYJump 为你节省了时间，欢迎自愿支持后续开发。感谢你的支持！",
            [176, 42, 551, 22],
        )?;
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        self.codes = CODES
            .iter()
            .map(|(_, png)| Image::decode(&factory, png))
            .collect::<Result<_>>()?;
        for (i, &(name, _)) in CODES.iter().enumerate() {
            let rect = if CODES.len() == 1 {
                [176, 75, 551, 286]
            } else {
                [176 + i as i32 * 283, 75, 268, 286]
            };
            let button = self.control(w!("BUTTON"), name, WS_TABSTOP, FIRST + i as i32, rect)?;
            // Form owns the boxed slice until after all page controls are destroyed.
            SetWindowLongPtrW(
                button,
                GWLP_USERDATA,
                &self.codes[i] as *const Image as isize,
            );
        }
        self.label(
            "点击图片放大查看，再次点击或按 Esc 返回。",
            [176, 376, 551, 22],
        )?;
        Ok(())
    }

    pub(super) unsafe fn enlarge(&self, id: i32) -> Result<()> {
        let i = (id - FIRST) as usize;
        let template = Template {
            header: DLGTEMPLATE {
                style: WS_POPUP | WS_CAPTION | WS_SYSMENU | DS_MODALFRAME as u32,
                dwExtendedStyle: WS_EX_DLGMODALFRAME,
                ..Default::default()
            },
            strings: [0; 3],
        };
        let rc = DialogBoxIndirectParamW(
            GetModuleHandleW(null()),
            &template.header,
            self.hwnd,
            Some(zoom),
            i as isize,
        );
        if rc == -1 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(())
    }
}

pub(super) unsafe fn draw(child: HWND, dc: HDC, mut area: RECT) {
    if let Some(image) = (GetWindowLongPtrW(child, GWLP_USERDATA) as *const Image).as_ref() {
        let max = (image.info.bmiHeader.biWidth * 2 / 3).min(area.right - area.left);
        area.left += (area.right - area.left - max) / 2;
        area.right = area.left + max;
        image.paint(dc, area);
    }
}

unsafe extern "system" fn zoom(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    match msg {
        WM_INITDIALOG => {
            let owner = GetParent(hwnd);
            let card = GetDlgItem(owner, FIRST + lp as i32);
            let image = GetWindowLongPtrW(card, GWLP_USERDATA);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, image);
            SetWindowTextW(
                hwnd,
                wide(&format!("{} · 点击图片或按 Esc 返回", CODES[lp as usize].0)).as_ptr(),
            );
            let info = &(*(image as *const Image)).info.bmiHeader;
            let mut work = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            GetMonitorInfoW(
                MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST),
                &mut work,
            );
            let r = work.rcWork;
            let mut frame = RECT::default();
            AdjustWindowRectExForDpi(
                &mut frame,
                GetWindowLongW(hwnd, GWL_STYLE) as u32,
                0,
                WS_EX_DLGMODALFRAME,
                GetDpiForWindow(owner),
            );
            let w = (info.biWidth + 32 + frame.right - frame.left).min(r.right - r.left);
            let h = (-info.biHeight + 32 + frame.bottom - frame.top).min(r.bottom - r.top);
            let mut parent = RECT::default();
            GetWindowRect(owner, &mut parent);
            let x = ((parent.left + parent.right - w) / 2).clamp(r.left, r.right - w);
            let y = ((parent.top + parent.bottom - h) / 2).clamp(r.top, r.bottom - h);
            SetWindowPos(hwnd, null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut client = RECT::default();
            GetClientRect(hwnd, &mut client);
            FillRect(dc, &client, GetStockObject(WHITE_BRUSH));
            InflateRect(&mut client, -12, -12);
            if let Some(image) = (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Image).as_ref() {
                image.paint(dc, client);
            }
            EndPaint(hwnd, &ps);
        }
        WM_CLOSE | WM_LBUTTONUP => {
            EndDialog(hwnd, 1);
        }
        WM_COMMAND if matches!(wp as i32, IDOK | IDCANCEL) => {
            EndDialog(hwnd, 1);
        }
        _ => return 0,
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fit_preserves_whole_codes_and_centers_without_stretching() {
        let area = RECT {
            left: 10,
            top: 20,
            right: 310,
            bottom: 220,
        };
        assert_eq!(fit(544, 544, area), [60, 20, 200, 200]);
        assert_eq!(fit(682, 663, area), [57, 20, 206, 200]);
        assert_eq!(fit(480, 160, area), [10, 70, 300, 100]);
        assert_eq!(fit(100, 80, area), [110, 80, 100, 80]);
    }
}
