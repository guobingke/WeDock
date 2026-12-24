use super::*;
use client::{Client, Kind};
use dialogs::modal::{self, focus_ring, Control, Dialog, Panel, INPUT, REFRESH};
use std::collections::HashMap;
use windows::core::{w as ws, Result};
use windows::Win32::Graphics::{
    Direct2D::{Common::*, *},
    DirectWrite::*,
    Dxgi::Common::*,
};
use windows_sys::Win32::UI::{
    Controls::EM_SETLIMITTEXT,
    Shell::{DefSubclassProc, SetWindowSubclass},
};

pub const LAUNCH: usize = 102;
pub const SCAN: usize = 103;
pub const MENU: usize = 104;
pub const NOTE: usize = 105;
pub const LOCATE: usize = 106;
pub const DOCK: usize = 107;
pub const POP: usize = 108;
pub const DOCK_ALL: usize = 109;
pub const TOGGLE_SIDE: usize = 111;
pub const FILTER_UNREAD: usize = 112;
pub const NEXT_UNREAD: usize = 113;
pub const MANAGE_WINDOWS: usize = 114;
pub const SHORTCUTS: usize = 115;
pub const WIN_MIN: usize = 116;
pub const WIN_MAX: usize = 117;
pub const WIN_CLOSE: usize = 118;
pub const PIN_FIRST: usize = 119;
pub const DIALOG_REFRESH: u32 = WM_APP + 20;

#[cfg(feature = "desktop-tests")]
pub const MOVE: u32 = WM_APP + 3;
#[cfg(feature = "desktop-tests")]
pub const SELECT: u32 = WM_APP + 4;
#[cfg(feature = "desktop-tests")]
pub const QUERY_STATE: u32 = WM_APP + 10;
#[cfg(feature = "desktop-tests")]
pub const QUERY_HIT_POINT: u32 = WM_APP + 11;
#[cfg(feature = "desktop-tests")]
pub const QUERY_ITEM_CHAR: u32 = WM_APP + 12;

pub unsafe fn reduced_motion() -> bool {
    let mut anim = 1i32;
    if SystemParametersInfoW(
        0x1042, // SPI_GETCLIENTAREAANIMATION
        0,
        (&mut anim as *mut i32).cast(),
        0,
    ) != 0
    {
        anim == 0
    } else {
        false
    }
}

pub fn validate_note(original: &str, candidate: &str) -> std::result::Result<String, &'static str> {
    if candidate.chars().any(char::is_control) {
        return Err("备注不能包含换行或控制字符");
    }
    let trimmed = candidate.trim();
    let len16 = trimmed.encode_utf16().count();
    // 新备注按 16 个 UTF-16 单元校验；旧的长备注若未被改写则原值保留，不静默截断。
    if len16 > 16 && trimmed != original.trim() {
        return Err("备注最多 16 个字符");
    }
    Ok(trimmed.to_owned())
}

// 内嵌 WeDock 图标，微信标识使用 Direct2D 矢量绘制。
const ICON_APP_PNG: &[u8] = include_bytes!("assets/wedock.png");

// 微信矢量标识 (viewBox 0 0 50 50)
const WECHAT_SVG_GREEN: &str = "M4.77,20.83c0,3.73,1.97,7.09,5.06,9.36,.25,.18,.41,.47,.41,.81,0,.11-.02,.21-.05,.32-.25,.93-.64,2.43-.66,2.5-.03,.12-.08,.24-.08,.36,0,.27,.22,.5,.49,.5,.11,0,.19-.04,.28-.09l3.21-1.88c.24-.14,.5-.23,.78-.23,.15,0,.29,.02,.43,.07,1.5,.44,3.11,.68,4.78,.68,8.09,0,14.65-5.54,14.65-12.38s-6.56-12.38-14.65-12.38S4.77,13.99,4.77,20.83";
const WECHAT_SVG_WHITE: &str = "M20.82,30.03c0,5.7,5.46,10.31,12.2,10.31,1.39,0,2.74-.2,3.98-.57,.11-.03,.23-.05,.36-.05,.23,0,.45,.07,.65,.19l2.67,1.56c.07,.04,.15,.08,.23,.08,.22,0,.41-.18,.41-.41,0-.1-.04-.2-.07-.3-.02-.06-.34-1.3-.55-2.08-.02-.09-.04-.17-.04-.26,0-.28,.13-.52,.34-.67,2.57-1.89,4.22-4.69,4.22-7.79,0-5.7-5.46-10.31-12.2-10.31s-12.2,4.62-12.2,10.31";
const WECHAT_SVG_EYES_GRAY: &str = "M35.59,26.88c0,.92,.73,1.66,1.63,1.66s1.63-.74,1.63-1.66-.73-1.66-1.63-1.66-1.63,.74-1.63,1.66M27.43,26.88c0,.92,.73,1.66,1.63,1.66s1.63-.74,1.63-1.66-.73-1.66-1.63-1.66-1.63,.74-1.63,1.66";
const WECHAT_SVG_EYES_GREEN: &str = "M16.48,16.85c0,1.1-.88,1.99-1.96,1.99s-1.96-.89-1.96-1.99,.88-1.99,1.96-1.99,1.96,.89,1.96,1.99M26.28,16.85c0,1.1-.88,1.99-1.96,1.99s-1.96-.89-1.96-1.99,.88-1.99,1.96-1.99,1.96,.89,1.96,1.99";

macro_rules! pt2 {
    ($x:expr, $y:expr) => {{
        let mut p = D2D1_ELLIPSE::default().point;
        p.X = $x;
        p.Y = $y;
        p
    }};
}

// 极简标准 SVG Path `d` 解析器，支持官方平台图标全部指令 (M/m/L/l/H/h/V/v/C/c/S/s/Z/z)。
unsafe fn build_svg_geometry(factory: &ID2D1Factory, d: &str) -> Result<ID2D1PathGeometry> {
    let geom = factory.CreatePathGeometry()?;
    let sink = geom.Open()?;
    let bytes = d.as_bytes();
    let mut i = 0usize;
    let skip_sep = |i: &mut usize| {
        while *i < bytes.len() && (bytes[*i].is_ascii_whitespace() || bytes[*i] == b',') {
            *i += 1;
        }
    };
    let read_num = |i: &mut usize| -> Option<f32> {
        skip_sep(i);
        let start = *i;
        if *i < bytes.len() && (bytes[*i] == b'+' || bytes[*i] == b'-') {
            *i += 1;
        }
        let mut digits = false;
        while *i < bytes.len() && bytes[*i].is_ascii_digit() {
            digits = true;
            *i += 1;
        }
        if *i < bytes.len() && bytes[*i] == b'.' {
            *i += 1;
            while *i < bytes.len() && bytes[*i].is_ascii_digit() {
                digits = true;
                *i += 1;
            }
        }
        if !digits {
            *i = start;
            return None;
        }
        d[start..*i].parse::<f32>().ok()
    };

    let mut cmd = 0u8;
    let mut prev_cmd = 0u8;
    let (mut cx, mut cy) = (0.0f32, 0.0f32);
    let (mut sx, mut sy) = (0.0f32, 0.0f32);
    let (mut last_cp2x, mut last_cp2y) = (0.0f32, 0.0f32);
    let mut open = false;

    loop {
        skip_sep(&mut i);
        if i >= bytes.len() {
            break;
        }
        if bytes[i].is_ascii_alphabetic() {
            cmd = bytes[i];
            i += 1;
        } else if cmd == 0 {
            break;
        }
        match cmd {
            b'M' | b'm' => {
                let Some(x) = read_num(&mut i) else { break };
                let Some(y) = read_num(&mut i) else { break };
                if open {
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                }
                if cmd == b'm' {
                    cx += x;
                    cy += y;
                } else {
                    cx = x;
                    cy = y;
                }
                sx = cx;
                sy = cy;
                sink.BeginFigure(pt2!(cx, cy), D2D1_FIGURE_BEGIN_FILLED);
                open = true;
                prev_cmd = cmd;
                cmd = if cmd == b'm' { b'l' } else { b'L' };
            }
            b'L' | b'l' => {
                let Some(x) = read_num(&mut i) else { break };
                let Some(y) = read_num(&mut i) else { break };
                if cmd == b'l' {
                    cx += x;
                    cy += y;
                } else {
                    cx = x;
                    cy = y;
                }
                sink.AddLine(pt2!(cx, cy));
                prev_cmd = cmd;
            }
            b'H' | b'h' => {
                let Some(x) = read_num(&mut i) else { break };
                cx = if cmd == b'h' { cx + x } else { x };
                sink.AddLine(pt2!(cx, cy));
                prev_cmd = cmd;
            }
            b'V' | b'v' => {
                let Some(y) = read_num(&mut i) else { break };
                cy = if cmd == b'v' { cy + y } else { y };
                sink.AddLine(pt2!(cx, cy));
                prev_cmd = cmd;
            }
            b'C' | b'c' => {
                let (Some(x1), Some(y1), Some(x2), Some(y2), Some(x), Some(y)) = (
                    read_num(&mut i),
                    read_num(&mut i),
                    read_num(&mut i),
                    read_num(&mut i),
                    read_num(&mut i),
                    read_num(&mut i),
                ) else {
                    break;
                };
                let (ax1, ay1, ax2, ay2, ax, ay) = if cmd == b'c' {
                    (cx + x1, cy + y1, cx + x2, cy + y2, cx + x, cy + y)
                } else {
                    (x1, y1, x2, y2, x, y)
                };
                sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                    point1: pt2!(ax1, ay1),
                    point2: pt2!(ax2, ay2),
                    point3: pt2!(ax, ay),
                });
                last_cp2x = ax2;
                last_cp2y = ay2;
                cx = ax;
                cy = ay;
                prev_cmd = cmd;
            }
            b'S' | b's' => {
                let (Some(x2), Some(y2), Some(x), Some(y)) = (
                    read_num(&mut i),
                    read_num(&mut i),
                    read_num(&mut i),
                    read_num(&mut i),
                ) else {
                    break;
                };
                let (ax1, ay1) = if matches!(prev_cmd, b'C' | b'c' | b'S' | b's') {
                    (2.0 * cx - last_cp2x, 2.0 * cy - last_cp2y)
                } else {
                    (cx, cy)
                };
                let (ax2, ay2, ax, ay) = if cmd == b's' {
                    (cx + x2, cy + y2, cx + x, cy + y)
                } else {
                    (x2, y2, x, y)
                };
                sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                    point1: pt2!(ax1, ay1),
                    point2: pt2!(ax2, ay2),
                    point3: pt2!(ax, ay),
                });
                last_cp2x = ax2;
                last_cp2y = ay2;
                cx = ax;
                cy = ay;
                prev_cmd = cmd;
            }
            b'Z' | b'z' => {
                if open {
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                    open = false;
                }
                cx = sx;
                cy = sy;
                prev_cmd = cmd;
                cmd = 0;
            }
            _ => break,
        }
    }
    if open {
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
    }
    sink.Close()?;
    Ok(geom)
}

struct PlatformVectors {
    wx_green: ID2D1PathGeometry,
    wx_white: ID2D1PathGeometry,
    wx_eyes_gray: ID2D1PathGeometry,
    wx_eyes_green: ID2D1PathGeometry,
}

struct PlatformGradients {
    wx_green: ID2D1LinearGradientBrush,
    wx_white: ID2D1LinearGradientBrush,
}

unsafe fn build_platform_vectors(factory: &ID2D1Factory) -> Option<PlatformVectors> {
    let wx_green = build_svg_geometry(factory, WECHAT_SVG_GREEN).ok()?;
    let wx_white = build_svg_geometry(factory, WECHAT_SVG_WHITE).ok()?;
    let wx_eyes_gray = build_svg_geometry(factory, WECHAT_SVG_EYES_GRAY).ok()?;
    let wx_eyes_green = build_svg_geometry(factory, WECHAT_SVG_EYES_GREEN).ok()?;
    Some(PlatformVectors {
        wx_green,
        wx_white,
        wx_eyes_gray,
        wx_eyes_green,
    })
}

unsafe fn build_platform_gradients(dc: &ID2D1DCRenderTarget) -> Option<PlatformGradients> {
    let green_stops = [
        D2D1_GRADIENT_STOP {
            position: 0.06,
            color: color(0x05CD66),
        },
        D2D1_GRADIENT_STOP {
            position: 0.22,
            color: color(0x0DD068),
        },
        D2D1_GRADIENT_STOP {
            position: 0.48,
            color: color(0x26DA6F),
        },
        D2D1_GRADIENT_STOP {
            position: 0.81,
            color: color(0x4DEA7A),
        },
        D2D1_GRADIENT_STOP {
            position: 0.95,
            color: color(0x61F380),
        },
    ];
    let green_col = dc
        .CreateGradientStopCollection(&green_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        .ok()?;
    let wx_green = dc
        .CreateLinearGradientBrush(
            &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: pt2!(19.42, 34.67),
                endPoint: pt2!(19.42, 8.45),
            },
            None,
            &green_col,
        )
        .ok()?;
    let white_stops = [
        D2D1_GRADIENT_STOP {
            position: 0.08,
            color: color(0xD9D9D9),
        },
        D2D1_GRADIENT_STOP {
            position: 1.0,
            color: color(0xF0F0F0),
        },
    ];
    let white_col = dc
        .CreateGradientStopCollection(&white_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        .ok()?;
    let wx_white = dc
        .CreateLinearGradientBrush(
            &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: pt2!(33.03, 41.55),
                endPoint: pt2!(33.03, 19.71),
            },
            None,
            &white_col,
        )
        .ok()?;
    Some(PlatformGradients { wx_green, wx_white })
}

mod images {
    use super::*;
    use windows::core::Interface;
    use windows_sys::Win32::Graphics::GdiPlus as gp;

    unsafe fn ready() -> bool {
        static INIT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *INIT.get_or_init(|| {
            let input = gp::GdiplusStartupInput {
                GdiplusVersion: 1,
                SuppressExternalCodecs: 1,
                ..Default::default()
            };
            let mut token = 0;
            gp::GdiplusStartup(&mut token, &input, null_mut()) == 0
        })
    }

    struct Image(*mut gp::GpImage);
    impl Drop for Image {
        fn drop(&mut self) {
            unsafe {
                gp::GdipDisposeImage(self.0);
            }
        }
    }

    // Draw directly into a bounded premultiplied buffer, never copy the original
    // into a second full-resolution Rust allocation. Hold the stream through draw.
    unsafe fn draw(source: Image, size: Option<u32>) -> Option<(u32, u32, Vec<u8>)> {
        let (mut w, mut h) = (0, 0);
        if gp::GdipGetImageWidth(source.0, &mut w) != 0
            || gp::GdipGetImageHeight(source.0, &mut h) != 0
            || !(1..=8192).contains(&w)
            || !(1..=8192).contains(&h)
        {
            return None;
        }
        let (width, height, sw, sh) = match size {
            Some(d @ 1..=256) => (d, d, w.min(h), w.min(h)),
            None if w <= 512 && h <= 512 => (w, h, w, h),
            _ => return None,
        };
        let mut pixels = vec![0u8; (width * height * 4) as usize];
        let mut target = null_mut();
        const PARGB: i32 = 0x000e_200b;
        if gp::GdipCreateBitmapFromScan0(
            width as _,
            height as _,
            (width * 4) as _,
            PARGB,
            pixels.as_mut_ptr(),
            &mut target,
        ) != 0
            || target.is_null()
        {
            return None;
        }
        let bitmap = Image(target.cast());
        let mut graphics = null_mut();
        if gp::GdipGetImageGraphicsContext(bitmap.0, &mut graphics) != 0 {
            return None;
        }
        gp::GdipSetInterpolationMode(graphics, gp::InterpolationModeHighQualityBicubic);
        let result = gp::GdipDrawImageRectRectI(
            graphics,
            source.0,
            0,
            0,
            width as _,
            height as _,
            ((w - sw) / 2) as _,
            ((h - sh) / 2) as _,
            sw as _,
            sh as _,
            gp::UnitPixel,
            null(),
            0,
            null_mut(),
        );
        gp::GdipDeleteGraphics(graphics);
        drop(bitmap);
        (result == 0).then_some((width, height, pixels))
    }

    pub(super) unsafe fn decode_png_premul(png: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
        if !ready() {
            return None;
        }
        let stream = windows_sys::Win32::UI::Shell::SHCreateMemStream(
            png.as_ptr(),
            png.len().try_into().ok()?,
        );
        if stream.is_null() {
            return None;
        }
        let owner = windows::core::IUnknown::from_raw(stream);
        let mut img = null_mut();
        if gp::GdipCreateBitmapFromStream(owner.as_raw(), &mut img) != 0 || img.is_null() {
            return None;
        }
        draw(Image(img.cast()), None)
    }

    pub(super) unsafe fn local(path: &str, dim: u32) -> Option<Vec<u8>> {
        if !ready() || path.contains('\0') {
            return None;
        }
        let mut img = null_mut();
        if gp::GdipCreateBitmapFromFile(wide(path).as_ptr(), &mut img) != 0 || img.is_null() {
            return None;
        }
        draw(Image(img.cast()), Some(dim)).map(|(_, _, pixels)| pixels)
    }
}
use images::decode_png_premul;

unsafe fn cached_app_icon() -> Option<&'static (u32, u32, Vec<u8>)> {
    static ICON: std::sync::OnceLock<Option<(u32, u32, Vec<u8>)>> = std::sync::OnceLock::new();
    ICON.get_or_init(|| decode_png_premul(ICON_APP_PNG))
        .as_ref()
}

// 精确面积加权盒滤波（Area-Averaging Box Filter）降采样 Premultiplied BGRA，
// 彻底消除 Direct2D 1.0 LINEAR 在 >2x 缩小（如 128px -> 36px/17px）时的走样锯齿与过度锐化。
fn downsample_premul(src: &[u8], sw: u32, sh: u32, tw: u32, th: u32) -> Vec<u8> {
    let (sw_f, sh_f, tw_f, th_f) = (sw as f32, sh as f32, tw as f32, th as f32);
    let scale_x = sw_f / tw_f;
    let scale_y = sh_f / th_f;
    let mut out = vec![0u8; (tw * th * 4) as usize];
    for ty in 0..th {
        let sy0 = ty as f32 * scale_y;
        let sy1 = ((ty + 1) as f32 * scale_y).min(sh_f);
        let iy0 = sy0.floor() as u32;
        let iy1 = (sy1.ceil() as u32).min(sh);
        for tx in 0..tw {
            let sx0 = tx as f32 * scale_x;
            let sx1 = ((tx + 1) as f32 * scale_x).min(sw_f);
            let ix0 = sx0.floor() as u32;
            let ix1 = (sx1.ceil() as u32).min(sw);
            let mut sum = [0.0f32; 4];
            let mut area = 0.0f32;
            for sy in iy0..iy1 {
                let wy = ((sy + 1) as f32).min(sy1) - (sy as f32).max(sy0);
                if wy <= 0.0 {
                    continue;
                }
                let row = (sy * sw) as usize;
                for sx in ix0..ix1 {
                    let wx = ((sx + 1) as f32).min(sx1) - (sx as f32).max(sx0);
                    if wx <= 0.0 {
                        continue;
                    }
                    let w = wx * wy;
                    let p = (row + sx as usize) * 4;
                    sum[0] += src[p] as f32 * w;
                    sum[1] += src[p + 1] as f32 * w;
                    sum[2] += src[p + 2] as f32 * w;
                    sum[3] += src[p + 3] as f32 * w;
                    area += w;
                }
            }
            if area > 0.0 {
                let dst = ((ty * tw + tx) * 4) as usize;
                out[dst] = (sum[0] / area).round().clamp(0.0, 255.0) as u8;
                out[dst + 1] = (sum[1] / area).round().clamp(0.0, 255.0) as u8;
                out[dst + 2] = (sum[2] / area).round().clamp(0.0, 255.0) as u8;
                out[dst + 3] = (sum[3] / area).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

// 通过系统自带 gdiplus.dll 动态加载解码本地图片（零外部 crate 依赖，绝不截取客户端画面），
// 居中裁剪方形缩放为 80×80 并做圆形抗锯齿 alpha 预乘，输出 BGRA 字节供 Direct2D CreateBitmap 使用。
unsafe fn load_circular_avatar_bgra(path: &str, out_dim: u32) -> Option<Vec<u8>> {
    let mut out = images::local(path, out_dim)?;
    let d = out_dim as usize;
    let center = out_dim as f32 * 0.5;
    let radius = center - 0.5;
    for y in 0..d {
        for x in 0..d {
            let dist = (x as f32 + 0.5 - center).hypot(y as f32 + 0.5 - center);
            let mask = (radius - dist + 0.5).clamp(0.0, 1.0);
            let dst = (y * d + x) * 4;
            if mask <= 0.0 {
                out[dst..dst + 4].fill(0);
            } else if mask < 1.0 {
                out[dst] = (out[dst] as f32 * mask).round() as u8;
                out[dst + 1] = (out[dst + 1] as f32 * mask).round() as u8;
                out[dst + 2] = (out[dst + 2] as f32 * mask).round() as u8;
                out[dst + 3] = (out[dst + 3] as f32 * mask).round() as u8;
            }
        }
    }
    Some(out)
}

pub const SIDE_COLLAPSED: i32 = 88;
pub const SIDE_OPEN: i32 = 216;
pub const MIN_CLIENT_W: i32 = 696;
pub const MIN_HOST_H: i32 = 560;

pub const TONES: [u32; 6] = [0x137956, 0x4764AA, 0xA75C3F, 0x9367AD, 0xA03963, 0x3D5363];

const D2DERR_RECREATE_TARGET: windows::core::HRESULT = windows::core::HRESULT(0x8899000Cu32 as i32);

pub fn side_width(collapsed: bool) -> i32 {
    if collapsed {
        SIDE_COLLAPSED
    } else {
        SIDE_OPEN
    }
}

pub fn min_host_width(collapsed: bool) -> i32 {
    MIN_CLIENT_W + side_width(collapsed)
}

pub fn item_height(collapsed: bool) -> i32 {
    if collapsed {
        56
    } else {
        60
    }
}

pub fn scale(n: i32, dpi: i32) -> i32 {
    (n * dpi + 48) / 96
}

pub fn colorref(rgb: u32) -> u32 {
    (rgb & 0xff00) | (rgb >> 16) | ((rgb & 0xff) << 16)
}

pub unsafe fn rect(w: HWND) -> RECT {
    let mut r = RECT::default();
    GetClientRect(w, &mut r);
    r
}

pub unsafe fn embed_area(host: HWND, collapsed: bool) -> RECT {
    let r = rect(host);
    let dpi = GetDpiForWindow(host).max(96) as i32;
    RECT {
        left: scale(side_width(collapsed), dpi),
        top: 0,
        right: r.right,
        bottom: r.bottom,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Hit {
    #[default]
    None,
    Caption,
    Fold,
    Account(usize),
    NoUnreadReset,
    Add,
    Filter,
    NextUnread,
    Settings,
    WinMin,
    WinMax,
    WinClose,
    HeroPrimary,
    HeroSecondary,
    HeroLink,
}

#[derive(Clone)]
pub struct ItemView {
    pub id: u64,
    pub kind: Kind,
    pub tint: u32,
    pub badge_mode: desktop::BadgeMode,
    pub avatar_path: Option<String>,
    pub account_avatar: Option<std::sync::Arc<client::Avatar>>,
    #[allow(dead_code)]
    pub pid: u32,
    pub name: String,
    pub status: String,
    pub badge_text: String,
    pub embedded: bool,
    pub failed: Option<&'static str>,
    pub unread: bool,
    pub count: u32,
}

fn note_initial(note: &str) -> String {
    match note.trim().chars().next() {
        Some(ch) if ch.is_ascii_lowercase() => ch.to_ascii_uppercase().to_string(),
        Some(ch) => ch.to_string(),
        None => String::new(),
    }
}

fn badge_text(note: &str, nickname: Option<&str>, number: usize) -> String {
    let source = if note.trim().is_empty() {
        nickname.unwrap_or_default()
    } else {
        note
    };
    let initial = note_initial(source);
    if initial.is_empty() {
        format!("{number:02}")
    } else {
        initial
    }
}

pub(crate) fn account_status(c: &Client) -> String {
    let state = if c.embedded.is_some() {
        "已接入"
    } else if c.failed.is_some() {
        "接入失败"
    } else {
        "独立窗口"
    };
    format!("{} · {state}", c.kind.label())
}

impl From<&Client> for ItemView {
    fn from(c: &Client) -> Self {
        let badge_text = badge_text(&c.note, c.nickname(), c.number);
        let count = c.unread_count();
        let tone_idx = c.tone.unwrap_or_else(|| c.number.saturating_sub(1)) % TONES.len();
        Self {
            id: c.id,
            kind: c.kind,
            tint: TONES[tone_idx],
            badge_mode: c.badge_mode,
            avatar_path: c.avatar_path.clone(),
            account_avatar: c.account_avatar.clone(),
            pid: c.pid,
            name: c.name(),
            status: account_status(c),
            badge_text,
            embedded: c.embedded.is_some(),
            failed: c.failed,
            unread: count > 0,
            count,
        }
    }
}

#[derive(Clone, Default)]
pub struct Layout {
    pub dpi: i32,
    pub w_dip: f32,
    pub h_dip: f32,
    pub side_px: i32,
    #[cfg(feature = "desktop-tests")]
    pub embed: RECT,
    pub rail: [f32; 4],
    pub rail_radius: f32,
    pub fold_btn: [f32; 4],
    pub rail_title: [f32; 4],
    pub account_clip: [f32; 4],
    pub account_rows: Vec<[f32; 4]>,
    pub no_unread_btn: Option<[f32; 4]>,
    pub add_btn: [f32; 4],
    pub filter_btn: [f32; 4],
    pub next_btn: [f32; 4],
    pub divider_y: f32,
    pub settings_btn: [f32; 4],
    pub max_scroll: f32,
    pub show_vacant: bool,
    pub win_min: [f32; 4],
    pub win_max: [f32; 4],
    pub win_close: [f32; 4],
    pub hero_primary: Option<[f32; 4]>,
    pub hero_secondary: Option<[f32; 4]>,
    pub hero_link: Option<[f32; 4]>,
}

fn contains(r: [f32; 4], x: f32, y: f32) -> bool {
    x >= r[0] && x < r[0] + r[2] && y >= r[1] && y < r[1] + r[3]
}

pub fn dip_to_px_rect(r: [f32; 4], dpi: i32) -> RECT {
    let f = dpi as f32 / 96.0;
    RECT {
        left: (r[0] * f).round() as i32,
        top: (r[1] * f).round() as i32,
        right: ((r[0] + r[2]) * f).round() as i32,
        bottom: ((r[1] + r[3]) * f).round() as i32,
    }
}

pub fn compute_layout(
    (client_w, client_h): (i32, i32),
    dpi: i32,
    collapsed: bool,
    visible_count: usize,
    only_unread: bool,
    current_state: Option<(bool, usize)>, // None = empty, Some((embedded, pending_free))
    scroll_y: f32,
) -> Layout {
    let dpi = dpi.max(96);
    let side_px = scale(side_width(collapsed), dpi);
    let w_dip = client_w as f32 * 96.0 / dpi as f32;
    let h_dip = client_h as f32 * 96.0 / dpi as f32;
    let rail_w = if collapsed { 64.0 } else { 192.0 };
    let rail = [12.0, 12.0, rail_w, (h_dip - 24.0).max(160.0)];
    let rail_radius = if collapsed { 32.0 } else { 24.0 };
    let top_h = if h_dip < 480.0 { 44.0 } else { 64.0 };
    let fold_btn = if collapsed {
        [
            rail[0] + (rail_w - 40.0) / 2.0,
            rail[1] + (top_h - 40.0) / 2.0,
            40.0,
            40.0,
        ]
    } else {
        [
            rail[0] + rail_w - 10.0 - 40.0,
            rail[1] + (top_h - 40.0) / 2.0,
            40.0,
            40.0,
        ]
    };
    let rail_title = [rail[0] + 20.0, rail[1], rail_w - 72.0, top_h];

    let compact_h = h_dip < 520.0;
    let bot_gap = if compact_h { 2.0 } else { 6.0 };
    let bot_pad_top = if compact_h { 4.0 } else { 10.0 };
    let bot_pad_end = if compact_h { 8.0 } else { 14.0 };
    let btn_h = 40.0;
    let div_h = 9.0;
    let bot_total = bot_pad_top + btn_h * 3.0 + bot_gap * 3.0 + div_h + bot_pad_end;
    let bot_top = (rail[1] + rail[3] - bot_total).max(rail[1] + top_h + 56.0);

    let bot_btn = |y: f32| -> [f32; 4] {
        if collapsed {
            [rail[0] + (rail_w - 40.0) / 2.0, y, 40.0, btn_h]
        } else {
            [rail[0] + 8.0, y, rail_w - 16.0, btn_h]
        }
    };
    let filter_y = bot_top + bot_pad_top;
    let next_y = filter_y + btn_h + bot_gap;
    let divider_y = next_y + btn_h + bot_gap + 4.0;
    let settings_y = divider_y + 5.0 + bot_gap;

    let account_clip = [
        rail[0],
        rail[1] + top_h,
        rail_w,
        (bot_top - (rail[1] + top_h)).max(0.0),
    ];
    let row_h = item_height(collapsed) as f32;
    let row_gap = if h_dip < 620.0 { 4.0 } else { 8.0 };

    let mut content_h = 0.0f32;
    if visible_count == 0 && only_unread {
        content_h += 72.0;
    } else if visible_count > 0 {
        content_h +=
            visible_count as f32 * row_h + (visible_count.saturating_sub(1)) as f32 * row_gap;
    }
    let add_gap = if content_h > 0.0 { 8.0 } else { 0.0 };
    let add_y_unscrolled = content_h + add_gap;
    let total_content = add_y_unscrolled + row_h + 8.0;
    let max_scroll = (total_content - account_clip[3]).max(0.0);
    let scroll = scroll_y.clamp(0.0, max_scroll);

    let mut account_rows = Vec::with_capacity(visible_count);
    for i in 0..visible_count {
        let y = account_clip[1] + i as f32 * (row_h + row_gap) - scroll;
        account_rows.push([rail[0], y, rail_w, row_h]);
    }
    let no_unread_btn = if visible_count == 0 && only_unread {
        Some([
            rail[0] + 6.0,
            account_clip[1] + 8.0 - scroll,
            rail_w - 12.0,
            56.0,
        ])
    } else {
        None
    };
    let add_btn = [
        rail[0],
        account_clip[1] + add_y_unscrolled - scroll,
        rail_w,
        row_h,
    ];

    let show_vacant = !current_state.is_some_and(|(embedded, _)| embedded);
    let win_y = 14.0;
    let win_close = [
        (w_dip - 16.0 - 40.0).max(side_width(collapsed) as f32),
        win_y,
        40.0,
        36.0,
    ];
    let win_max = [win_close[0] - 42.0, win_y, 40.0, 36.0];
    let win_min = [win_max[0] - 42.0, win_y, 40.0, 36.0];

    let side_dip = side_width(collapsed) as f32;
    let cx = side_dip + (w_dip - side_dip).max(0.0) / 2.0;
    let cy = h_dip / 2.0;
    let (hero_primary, hero_secondary, hero_link) = if !show_vacant {
        (None, None, None)
    } else if let Some((_, pending_free)) = current_state {
        let primary = Some([cx - 85.0, cy + 28.0, 170.0, 38.0]);
        let secondary = if pending_free > 1 {
            Some([cx - 85.0, cy + 76.0, 170.0, 38.0])
        } else {
            None
        };
        let link_y = if secondary.is_some() {
            cy + 124.0
        } else {
            cy + 76.0
        };
        (primary, secondary, Some([cx - 72.0, link_y, 144.0, 30.0]))
    } else {
        (
            Some([cx - 85.0, cy + 28.0, 170.0, 38.0]),
            Some([cx - 85.0, cy + 76.0, 170.0, 38.0]),
            None,
        )
    };

    Layout {
        dpi,
        w_dip,
        h_dip,
        side_px,
        #[cfg(feature = "desktop-tests")]
        embed: RECT {
            left: side_px,
            top: 0,
            right: client_w,
            bottom: client_h,
        },
        rail,
        rail_radius,
        fold_btn,
        rail_title,
        account_clip,
        account_rows,
        no_unread_btn,
        add_btn,
        filter_btn: bot_btn(filter_y),
        next_btn: bot_btn(next_y),
        divider_y,
        settings_btn: bot_btn(settings_y),
        max_scroll,
        show_vacant,
        win_min,
        win_max,
        win_close,
        hero_primary,
        hero_secondary,
        hero_link,
    }
}

impl Layout {
    pub fn paint_bounds(&self, client: RECT, dirty_right: i32) -> RECT {
        // BindDC otherwise allocates and clears a full-window surface for every
        // sidebar frame. Keep the origin fixed so DIP coordinates stay valid.
        if !self.show_vacant && self.side_px > 0 && dirty_right <= self.side_px {
            RECT {
                right: client.right.min(self.side_px),
                ..client
            }
        } else {
            client
        }
    }

    pub fn hit_test_dip(&self, x: f32, y: f32) -> Hit {
        if self.show_vacant {
            if contains(self.win_close, x, y) {
                return Hit::WinClose;
            }
            if contains(self.win_max, x, y) {
                return Hit::WinMax;
            }
            if contains(self.win_min, x, y) {
                return Hit::WinMin;
            }
            if self.hero_primary.is_some_and(|r| contains(r, x, y)) {
                return Hit::HeroPrimary;
            }
            if self.hero_secondary.is_some_and(|r| contains(r, x, y)) {
                return Hit::HeroSecondary;
            }
            if self.hero_link.is_some_and(|r| contains(r, x, y)) {
                return Hit::HeroLink;
            }
        }
        if contains(self.fold_btn, x, y) {
            return Hit::Fold;
        }
        if contains(self.filter_btn, x, y) {
            return Hit::Filter;
        }
        if contains(self.next_btn, x, y) {
            return Hit::NextUnread;
        }
        if contains(self.settings_btn, x, y) {
            return Hit::Settings;
        }
        if contains(self.account_clip, x, y) {
            for (i, &r) in self.account_rows.iter().enumerate() {
                if contains(r, x, y) {
                    return Hit::Account(i);
                }
            }
            if self.no_unread_btn.is_some_and(|r| contains(r, x, y)) {
                return Hit::NoUnreadReset;
            }
            if contains(self.add_btn, x, y) {
                return Hit::Add;
            }
            return Hit::Caption;
        }
        if x < self.side_px as f32 * 96.0 / self.dpi as f32 {
            return Hit::Caption;
        }
        if self.show_vacant && y < 68.0 {
            return Hit::Caption;
        }
        Hit::None
    }

    pub fn hit_rect(&self, hit: Hit) -> Option<[f32; 4]> {
        match hit {
            Hit::Fold => Some(self.fold_btn),
            Hit::Account(i) => self.account_rows.get(i).copied(),
            Hit::NoUnreadReset => self.no_unread_btn,
            Hit::Add => Some(self.add_btn),
            Hit::Filter => Some(self.filter_btn),
            Hit::NextUnread => Some(self.next_btn),
            Hit::Settings => Some(self.settings_btn),
            Hit::WinMin => self.show_vacant.then_some(self.win_min),
            Hit::WinMax => self.show_vacant.then_some(self.win_max),
            Hit::WinClose => self.show_vacant.then_some(self.win_close),
            Hit::HeroPrimary => self.hero_primary,
            Hit::HeroSecondary => self.hero_secondary,
            Hit::HeroLink => self.hero_link,
            Hit::None | Hit::Caption => None,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub frame: u32,
    pub rail: u32,
    pub ground: u32,
    pub paper: u32,
    pub muted: u32,
    pub rail_hover: u32,
    pub hover: u32,
    pub ink: u32,
    pub minor: u32,
    pub rail_icon: u32,
    pub accent: u32,
    pub on_accent: u32,
    pub indicator: u32,
    pub focus: u32,
    pub badge: u32,
    pub divider: u32,
    pub danger: u32,
    pub close_hover: u32,
    pub dark: bool,
    pub high_contrast: bool,
}

unsafe fn is_high_contrast() -> bool {
    #[repr(C)]
    struct HighContrastW {
        cb_size: u32,
        dw_flags: u32,
        lpsz_default_scheme: *mut u16,
    }
    let mut hc = HighContrastW {
        cb_size: size_of::<HighContrastW>() as u32,
        dw_flags: 0,
        lpsz_default_scheme: null_mut(),
    };
    SystemParametersInfoW(
        0x0042, // SPI_GETHIGHCONTRAST
        hc.cb_size,
        (&mut hc as *mut HighContrastW).cast(),
        0,
    ) != 0
        && (hc.dw_flags & 1) != 0
}

unsafe fn sys_rgb(index: i32) -> u32 {
    let c = GetSysColor(index);
    ((c & 0xff) << 16) | (c & 0xff00) | ((c >> 16) & 0xff)
}

pub fn palette(dark: bool) -> Palette {
    if unsafe { is_high_contrast() } {
        let win = unsafe { sys_rgb(COLOR_WINDOW) };
        let text = unsafe { sys_rgb(COLOR_WINDOWTEXT) };
        let hi = unsafe { sys_rgb(COLOR_HIGHLIGHT) };
        let hi_text = unsafe { sys_rgb(COLOR_HIGHLIGHTTEXT) };

        return Palette {
            frame: win,
            rail: win,
            ground: win,
            paper: win,
            muted: win,
            rail_hover: hi,
            hover: win,
            ink: text,
            minor: text,
            rail_icon: text,
            accent: hi,
            on_accent: hi_text,
            indicator: hi,
            focus: text,
            badge: hi,
            divider: text,
            danger: text,
            close_hover: hi,
            dark,
            high_contrast: true,
        };
    }
    if dark {
        Palette {
            frame: 0x101010,
            rail: 0x292929,
            ground: 0x141414,
            paper: 0x242424,
            muted: 0x2A2A2A,
            rail_hover: 0x3B3B3B,
            hover: 0x343434,
            ink: 0xF2F2F2,
            minor: 0xBDBDBD,
            rail_icon: 0xD0D0D0,
            accent: 0xAABFFF,
            on_accent: 0x171717,
            indicator: 0xAABFFF,
            focus: 0xAABFFF,
            badge: 0xCA244C,
            divider: 0x383838,
            danger: 0xFF9BAD,
            close_hover: 0xC52640,
            dark: true,
            high_contrast: false,
        }
    } else {
        Palette {
            frame: 0xE2EBFA,
            rail: 0xFFFFFF,
            ground: 0xF0F4FB,
            paper: 0xFFFFFF,
            muted: 0xE9EFF9,
            rail_hover: 0xE5EDFF,
            hover: 0xE4EDFF,
            ink: 0x1C2B4E,
            minor: 0x586987,
            rail_icon: 0x455477,
            accent: 0x315ECA,
            on_accent: 0xFFFFFF,
            indicator: 0x3566D7,
            focus: 0x344FBB,
            badge: 0xC62948,
            divider: 0xDCE3F0,
            danger: 0xC62948,
            close_hover: 0xC52640,
            dark: false,
            high_contrast: false,
        }
    }
}

pub unsafe fn apply_rounded_window(w: HWND, dark: bool, _p: Palette) {
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
    let dark_v = dark as i32;
    DwmSetWindowAttribute(w, 20, (&dark_v as *const i32).cast(), 4);
    let corner = 2i32; // DWMWCP_ROUND
    DwmSetWindowAttribute(w, 33, (&corner as *const i32).cast(), 4);
    let border = 0xFFFF_FFFEu32; // DWMWA_COLOR_NONE，禁止深色模式白边
    DwmSetWindowAttribute(w, 34, (&border as *const u32).cast(), 4);
}

fn color_a(value: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((value >> 16) & 255) as f32 / 255.0,
        g: ((value >> 8) & 255) as f32 / 255.0,
        b: (value & 255) as f32 / 255.0,
        a,
    }
}

pub(crate) fn color(value: u32) -> D2D1_COLOR_F {
    color_a(value, 1.0)
}

#[derive(Clone, Default)]
pub struct HostView {
    pub dark: bool,
    pub collapsed: bool,
    pub only_unread: bool,
    pub maximized: bool,
    pub visible_items: Vec<ItemView>,
    pub active_id: Option<u64>,
    pub active_item: Option<ItemView>,
    pub pending_free: usize,
    pub hover: Hit,
    pub pressed: Hit,
    pub focus: Hit,
    pub keyboard_focus: bool,
    pub drag: Option<(u64, usize)>,
    pub tile_scales: HashMap<u64, f32>,
    pub text_alpha: f32,
    pub reduced_motion: bool,
    pub update_available: bool,
}

impl HostView {
    pub fn tile_scale(&self, id: u64) -> f32 {
        // Hover/press set the animation target, never the first painted frame.
        if self.reduced_motion {
            1.0
        } else {
            self.tile_scales.get(&id).copied().unwrap_or(1.0)
        }
    }
}

// 字体索引常量
pub(crate) const F_SUB: usize = 0; // 12.5 常规 左对齐
pub(crate) const F_ACC: usize = 1; // 15.0 半粗 左对齐
const F_ACC_BOLD: usize = 2; // 15.0 粗体 左对齐
pub(crate) const F_MENU: usize = 3; // 14.0 半粗 左对齐
pub(crate) const F_BTN: usize = 4; // 14.0 半粗 居中
const F_HERO: usize = 5; // 21.0 粗体 居中
pub(crate) const F_SUB_C: usize = 6; // 13.5 常规 居中
const F_TITLE: usize = 7; // 16.0 半粗 左对齐
const F_AVATAR: usize = 8; // 14.5 半粗 居中
const F_BADGE: usize = 9; // 11.5 粗体 居中
pub(crate) const F_HEAD: usize = 10; // 18.0 半粗 左对齐
const F_TINY_C: usize = 11; // 11.0 半粗 居中

type AvatarStamp = (std::time::SystemTime, u64);

struct LocalBitmap {
    dim: u32,
    stamp: Option<AvatarStamp>,
    check_at: Instant,
    bitmap: Option<ID2D1Bitmap>,
    pending: Option<std::sync::mpsc::Receiver<AvatarLoad>>,
}

enum AvatarLoad {
    Unchanged,
    Loaded(AvatarStamp, Vec<u8>),
    Invalid,
}

fn load_if_changed(path: &str, dim: u32, previous: Option<AvatarStamp>) -> AvatarLoad {
    let Some(stamp) = std::fs::metadata(path).ok().and_then(|meta| {
        (meta.is_file() && meta.len() <= 32 * 1024 * 1024)
            .then(|| (meta.modified().ok(), meta.len()))
            .and_then(|(t, len)| Some((t?, len)))
    }) else {
        return AvatarLoad::Invalid;
    };
    if previous == Some(stamp) {
        return AvatarLoad::Unchanged;
    }
    match unsafe { load_circular_avatar_bgra(path, dim) } {
        Some(data) => AvatarLoad::Loaded(stamp, data),
        None => AvatarLoad::Invalid,
    }
}

impl LocalBitmap {
    fn refresh(&mut self, host: HWND, path: &str) {
        if self.pending.is_some() || self.check_at > Instant::now() {
            return;
        }
        self.check_at = Instant::now() + Duration::from_secs(2);
        type Job = Box<dyn FnOnce() + Send>;
        static LOADER: std::sync::OnceLock<std::sync::mpsc::SyncSender<Job>> =
            std::sync::OnceLock::new();
        let queue = LOADER.get_or_init(|| {
            let (tx, rx) = std::sync::mpsc::sync_channel::<Job>(32);
            std::thread::spawn(move || {
                for job in rx {
                    job();
                }
            });
            tx
        });
        let (tx, rx) = std::sync::mpsc::channel();
        let (dim, stamp, path, host) = (self.dim, self.stamp, path.to_owned(), host as usize);
        if queue
            .try_send(Box::new(move || {
                let result = load_if_changed(&path, dim, stamp);
                if tx.send(result).is_ok() {
                    unsafe {
                        InvalidateRect(host as HWND, null(), 0);
                    }
                }
            }))
            .is_ok()
        {
            self.pending = Some(rx);
        }
    }
}

pub struct Canvas {
    factory: ID2D1Factory,
    write: IDWriteFactory,
    dc: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
    dashed: Option<ID2D1StrokeStyle>,
    fonts: Vec<IDWriteTextFormat>,
    avatars: HashMap<String, LocalBitmap>,
    mem_avatars: HashMap<(usize, u32), (std::sync::Weak<client::Avatar>, ID2D1Bitmap)>,
    scaled_app_icons: std::cell::RefCell<HashMap<u32, ID2D1Bitmap>>,
    vectors: Option<PlatformVectors>,
    gradients: Option<PlatformGradients>,
    current_dpi: std::cell::Cell<u32>,
}

impl Canvas {
    unsafe fn app_icon_bitmap_for(&self, dip_size: f32) -> Option<ID2D1Bitmap> {
        let dpi = self.current_dpi.get().max(96) as f32;
        let phys = ((dip_size * dpi / 96.0).round() as u32).clamp(16, 256);
        if let Some(bmp) = self.scaled_app_icons.borrow().get(&phys) {
            return Some(bmp.clone());
        }
        let (sw, sh, raw) = cached_app_icon()?;
        let (bw, bh, owned);
        let pixels: &[u8] = if phys < *sw {
            owned = downsample_premul(raw, *sw, *sh, phys, phys);
            bw = phys;
            bh = phys;
            &owned
        } else {
            bw = *sw;
            bh = *sh;
            raw
        };
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let bmp = self
            .dc
            .CreateBitmap(
                D2D_SIZE_U {
                    width: bw,
                    height: bh,
                },
                Some(pixels.as_ptr().cast()),
                bw * 4,
                &props,
            )
            .ok()?;
        let mut cache = self.scaled_app_icons.borrow_mut();
        if cache.len() >= 16 {
            cache.clear();
        }
        cache.insert(phys, bmp.clone());
        Some(bmp)
    }

    unsafe fn create_target(
        factory: &ID2D1Factory,
    ) -> Result<(ID2D1DCRenderTarget, ID2D1SolidColorBrush)> {
        let target = D2D1_RENDER_TARGET_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            ..Default::default()
        };
        let dc = factory.CreateDCRenderTarget(&target)?;
        let brush = dc.CreateSolidColorBrush(&color(0), None)?;
        Ok((dc, brush))
    }

    pub unsafe fn new() -> Result<Self> {
        let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let (dc, brush) = Self::create_target(&factory)?;
        let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let stroke_props = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            dashCap: D2D1_CAP_STYLE_ROUND,
            dashStyle: D2D1_DASH_STYLE_CUSTOM,
            ..Default::default()
        };
        let dashed = factory
            .CreateStrokeStyle(&stroke_props, Some(&[3.0f32, 3.0f32]))
            .ok();

        let specs = [
            (12.5, DWRITE_FONT_WEIGHT_NORMAL, false, true), // F_SUB
            (15.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, false, true), // F_ACC
            (15.0, DWRITE_FONT_WEIGHT_BOLD, false, true),   // F_ACC_BOLD
            (14.0, DWRITE_FONT_WEIGHT_MEDIUM, false, true), // F_MENU
            (14.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, true, false), // F_BTN
            (21.0, DWRITE_FONT_WEIGHT_BOLD, true, false),   // F_HERO
            (13.5, DWRITE_FONT_WEIGHT_NORMAL, true, false), // F_SUB_C
            (16.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, false, true), // F_TITLE
            (14.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, true, false), // F_AVATAR
            (11.5, DWRITE_FONT_WEIGHT_BOLD, true, false),   // F_BADGE
            (18.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, false, true), // F_HEAD
            (11.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, true, false), // F_TINY_C
        ];
        let mut fonts = Vec::with_capacity(specs.len());
        for (size, weight, center, ellipsis) in specs {
            let font = write.CreateTextFormat(
                ws!("Microsoft YaHei UI"),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                ws!("zh-CN"),
            )?;
            font.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            font.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            if center {
                font.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            }
            if ellipsis {
                if let Ok(sign) = write.CreateEllipsisTrimmingSign(&font) {
                    let trim = DWRITE_TRIMMING {
                        granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                        delimiter: 0,
                        delimiterCount: 0,
                    };
                    let _ = font.SetTrimming(&trim, &sign);
                }
            }
            fonts.push(font);
        }
        let vectors = build_platform_vectors(&factory);
        let gradients = build_platform_gradients(&dc);
        Ok(Self {
            factory,
            write,
            dc,
            brush,
            dashed,
            fonts,
            avatars: HashMap::new(),
            mem_avatars: HashMap::new(),
            scaled_app_icons: std::cell::RefCell::new(HashMap::new()),
            vectors,
            gradients,
            current_dpi: std::cell::Cell::new(96),
        })
    }

    pub(crate) unsafe fn begin(&self, dc: HDC, r: RECT, dpi: u32) -> bool {
        use windows::Win32::{Foundation::RECT as R, Graphics::Gdi::HDC as D};
        if r.right <= r.left || r.bottom <= r.top {
            return false;
        }
        if self
            .dc
            .BindDC(
                D(dc),
                &R {
                    left: r.left,
                    top: r.top,
                    right: r.right,
                    bottom: r.bottom,
                },
            )
            .is_err()
        {
            return false;
        }
        let dpi_u = dpi.max(96);
        self.current_dpi.set(dpi_u);
        let dpi = dpi_u as f32;
        self.dc.SetDpi(dpi, dpi);
        self.dc.BeginDraw();
        true
    }

    pub(crate) unsafe fn finish(&mut self, w: HWND) {
        if let Err(err) = self.dc.EndDraw(None, None) {
            if err.code() == D2DERR_RECREATE_TARGET {
                if let Ok((dc, brush)) = Self::create_target(&self.factory) {
                    self.gradients = build_platform_gradients(&dc);
                    self.dc = dc;
                    self.brush = brush;
                    self.avatars.clear();
                    self.mem_avatars.clear();
                    self.scaled_app_icons.borrow_mut().clear();
                    InvalidateRect(w, null(), 0);
                }
            }
        }
    }

    unsafe fn avatar_bitmap(
        &mut self,
        host: HWND,
        path: &str,
        dip_size: f32,
    ) -> Option<ID2D1Bitmap> {
        let dpi = self.current_dpi.get().max(96) as f32;
        let dim = ((dip_size * dpi / 96.0).round() as u32).clamp(32, 128);
        if self.avatars.get(path).is_none_or(|v| v.dim != dim) {
            if self.avatars.len() >= 32 {
                if let Some(key) = self.avatars.keys().next().cloned() {
                    self.avatars.remove(&key);
                }
            }
            self.avatars.insert(
                path.to_owned(),
                LocalBitmap {
                    dim,
                    check_at: Instant::now(),
                    stamp: None,
                    bitmap: None,
                    pending: None,
                },
            );
        }
        let entry = self.avatars.get_mut(path)?;
        if let Some(rx) = &entry.pending {
            use std::sync::mpsc::TryRecvError;
            let loaded = match rx.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => return entry.bitmap.clone(),
                Err(TryRecvError::Disconnected) => AvatarLoad::Invalid,
            };
            entry.pending = None;
            match loaded {
                AvatarLoad::Loaded(stamp, bytes) => {
                    let props = D2D1_BITMAP_PROPERTIES {
                        pixelFormat: D2D1_PIXEL_FORMAT {
                            format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                        },
                        dpiX: 96.0,
                        dpiY: 96.0,
                    };
                    entry.bitmap = self
                        .dc
                        .CreateBitmap(
                            D2D_SIZE_U {
                                width: dim,
                                height: dim,
                            },
                            Some(bytes.as_ptr().cast()),
                            dim * 4,
                            &props,
                        )
                        .ok();
                    entry.stamp = entry.bitmap.as_ref().map(|_| stamp);
                }
                AvatarLoad::Invalid => {
                    entry.stamp = None;
                    entry.bitmap = None;
                }
                AvatarLoad::Unchanged => {}
            }
        }
        entry.refresh(host, path);
        entry.bitmap.clone()
    }

    unsafe fn mem_avatar_bitmap(
        &mut self,
        avatar: &std::sync::Arc<client::Avatar>,
        dip_size: f32,
    ) -> Option<ID2D1Bitmap> {
        let dpi = self.current_dpi.get().max(96) as f32;
        let bw = ((dip_size * dpi / 96.0).round() as u32).clamp(32, 160);
        // 弱引用保留分配地址，旧图释放后新头像无法复用仍在缓存中的地址。
        let key = (std::sync::Arc::as_ptr(avatar) as usize, bw);
        if let Some((_, bmp)) = self.mem_avatars.get(&key) {
            return Some(bmp.clone());
        }
        let pixels = avatar.circle(bw as usize);
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let bmp = self
            .dc
            .CreateBitmap(
                D2D_SIZE_U {
                    width: bw,
                    height: bw,
                },
                Some(pixels.as_ptr().cast()),
                bw * 4,
                &props,
            )
            .ok()?;
        self.mem_avatars
            .retain(|_, (src, _)| src.strong_count() != 0);
        if self.mem_avatars.len() >= 32 {
            if let Some(stale) = self.mem_avatars.keys().next().copied() {
                self.mem_avatars.remove(&stale);
            }
        }
        self.mem_avatars
            .insert(key, (std::sync::Arc::downgrade(avatar), bmp.clone()));
        Some(bmp)
    }

    unsafe fn text_a(&self, s: &str, box_: [f32; 4], font: usize, rgb: u32, alpha: f32) {
        let [x, y, w, h] = box_;
        if w <= 0.0 || h <= 0.0 || alpha <= 0.01 {
            return;
        }
        self.brush.SetColor(&color_a(rgb, alpha));
        self.dc.DrawText(
            &s.encode_utf16().collect::<Vec<_>>(),
            &self.fonts[font],
            &D2D_RECT_F {
                left: x,
                top: y,
                right: x + w,
                bottom: y + h,
            },
            &self.brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }

    pub(crate) unsafe fn clear(&self, rgb: u32) {
        self.dc.Clear(Some(&color(rgb)));
    }

    pub(crate) unsafe fn measure_text(&self, s: &str, font: usize) -> f32 {
        let utf16: Vec<u16> = s.encode_utf16().collect();
        if let Ok(layout) = self
            .write
            .CreateTextLayout(&utf16, &self.fonts[font], 1000.0, 100.0)
        {
            let mut m = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut m).is_ok() {
                return m.widthIncludingTrailingWhitespace;
            }
        }
        (s.chars().count() as f32) * 13.0
    }

    unsafe fn fill_a(&self, box_: [f32; 4], radius: f32, rgb: u32, alpha: f32) {
        let [x, y, w, h] = box_;
        let rad = radius.min(w / 2.0).min(h / 2.0).max(0.0);
        self.brush.SetColor(&color_a(rgb, alpha));
        self.dc.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: x,
                    top: y,
                    right: x + w,
                    bottom: y + h,
                },
                radiusX: rad,
                radiusY: rad,
            },
            &self.brush,
        );
    }

    pub(crate) unsafe fn fill(&self, box_: [f32; 4], radius: f32, rgb: u32) {
        self.fill_a(box_, radius, rgb, 1.0);
    }

    unsafe fn stroke_a(&self, box_: [f32; 4], radius: f32, width: f32, rgb: u32, alpha: f32) {
        let [x, y, w, h] = box_;
        let rad = radius.min(w / 2.0).min(h / 2.0).max(0.0);
        self.brush.SetColor(&color_a(rgb, alpha));
        self.dc.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: x,
                    top: y,
                    right: x + w,
                    bottom: y + h,
                },
                radiusX: rad,
                radiusY: rad,
            },
            &self.brush,
            width,
            None,
        );
    }

    pub(crate) unsafe fn stroke(&self, box_: [f32; 4], radius: f32, width: f32, rgb: u32) {
        self.stroke_a(box_, radius, width, rgb, 1.0);
    }

    pub(crate) unsafe fn line(&self, x1: f32, y1: f32, x2: f32, y2: f32, width: f32, rgb: u32) {
        self.brush.SetColor(&color(rgb));
        let mut p0 = D2D1_ELLIPSE::default().point;
        p0.X = x1;
        p0.Y = y1;
        let mut p1 = D2D1_ELLIPSE::default().point;
        p1.X = x2;
        p1.Y = y2;
        self.dc.DrawLine(p0, p1, &self.brush, width, None);
    }

    pub(crate) unsafe fn dot(&self, cx: f32, cy: f32, radius: f32, rgb: u32) {
        self.fill(
            [cx - radius, cy - radius, radius * 2.0, radius * 2.0],
            radius,
            rgb,
        );
    }

    pub(crate) unsafe fn text(&self, s: &str, box_: [f32; 4], font: usize, rgb: u32) {
        let [x, y, w, h] = box_;
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        self.brush.SetColor(&color(rgb));
        self.dc.DrawText(
            &s.encode_utf16().collect::<Vec<_>>(),
            &self.fonts[font],
            &D2D_RECT_F {
                left: x,
                top: y,
                right: x + w,
                bottom: y + h,
            },
            &self.brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }

    unsafe fn draw_fold_icon(&self, cx: f32, cy: f32, collapsed: bool, rgb: u32) {
        // 对应 orbit.html 的 pane / closepane 图标
        self.stroke([cx - 8.5, cy - 7.5, 17.0, 15.0], 2.2, 1.6, rgb);
        self.line(cx - 3.5, cy - 7.5, cx - 3.5, cy + 7.5, 1.5, rgb);
        if collapsed {
            self.line(cx + 0.8, cy - 2.6, cx + 3.8, cy, 1.6, rgb);
            self.line(cx + 3.8, cy, cx + 0.8, cy + 2.6, 1.6, rgb);
        } else {
            self.line(cx + 3.8, cy - 2.6, cx + 0.8, cy, 1.6, rgb);
            self.line(cx + 0.8, cy, cx + 3.8, cy + 2.6, 1.6, rgb);
        }
    }

    unsafe fn draw_plus_icon(&self, cx: f32, cy: f32, r: f32, rgb: u32) {
        self.line(cx - r, cy, cx + r, cy, 1.7, rgb);
        self.line(cx, cy - r, cx, cy + r, 1.7, rgb);
    }

    unsafe fn draw_inbox_icon(&self, cx: f32, cy: f32, rgb: u32, stroke_w: f32) {
        self.stroke([cx - 8.5, cy - 6.5, 17.0, 13.0], 2.0, stroke_w, rgb);
        self.line(cx - 7.5, cy - 5.2, cx, cy + 0.8, stroke_w, rgb);
        self.line(cx, cy + 0.8, cx + 7.5, cy - 5.2, stroke_w, rgb);
    }

    unsafe fn draw_next_icon(&self, cx: f32, cy: f32, rgb: u32) {
        self.line(cx - 5.5, cy - 5.5, cx, cy - 0.5, 1.7, rgb);
        self.line(cx, cy - 0.5, cx + 5.5, cy - 5.5, 1.7, rgb);
        self.line(cx - 5.5, cy + 1.0, cx, cy + 6.0, 1.7, rgb);
        self.line(cx, cy + 6.0, cx + 5.5, cy + 1.0, 1.7, rgb);
    }

    unsafe fn draw_settings_icon(&self, cx: f32, cy: f32, rgb: u32) {
        self.stroke([cx - 3.2, cy - 3.2, 6.4, 6.4], 3.2, 1.6, rgb);
        self.stroke([cx - 7.0, cy - 7.0, 14.0, 14.0], 7.0, 1.5, rgb);
        for deg in [0.0f32, 60.0, 120.0, 180.0, 240.0, 300.0] {
            let rad = deg.to_radians();
            let (dx, dy) = (rad.cos(), rad.sin());
            self.line(
                cx + dx * 6.5,
                cy + dy * 6.5,
                cx + dx * 9.0,
                cy + dy * 9.0,
                1.8,
                rgb,
            );
        }
    }

    pub(crate) unsafe fn draw_wechat_badge(&self, x: f32, y: f32, size: f32) {
        if let Some(vec) = &self.vectors {
            let mut prev = Default::default();
            self.dc.GetTransform(&mut prev);
            let mut xf = prev;
            let s = size / 50.0;
            xf.M11 = s;
            xf.M12 = 0.0;
            xf.M21 = 0.0;
            xf.M22 = s;
            xf.M31 = x;
            xf.M32 = y;
            self.dc.SetTransform(&xf);
            if let Some(grad) = &self.gradients {
                self.dc.FillGeometry(&vec.wx_green, &grad.wx_green, None);
                self.dc.FillGeometry(&vec.wx_white, &grad.wx_white, None);
            } else {
                self.brush.SetColor(&color(0x26DA6F));
                self.dc.FillGeometry(&vec.wx_green, &self.brush, None);
                self.brush.SetColor(&color(0xEAEAEA));
                self.dc.FillGeometry(&vec.wx_white, &self.brush, None);
            }
            self.brush.SetColor(&color(0x919191));
            self.dc.FillGeometry(&vec.wx_eyes_gray, &self.brush, None);
            self.brush.SetColor(&color(0x168743));
            self.dc.FillGeometry(&vec.wx_eyes_green, &self.brush, None);
            self.dc.SetTransform(&prev);
            return;
        }
        self.fill([x, y, size, size], size * 0.34, 0x07C160);
        let s = size / 17.0;
        self.fill(
            [x + 2.8 * s, y + 3.6 * s, 8.2 * s, 6.6 * s],
            3.3 * s,
            0xFFFFFF,
        );
        self.fill(
            [x + 6.8 * s, y + 7.2 * s, 7.4 * s, 5.8 * s],
            2.9 * s,
            0xE6FFF0,
        );
    }

    unsafe fn draw_app_emblem(&self, cx: f32, cy: f32, p: Palette) {
        if let Some(bmp) = self.app_icon_bitmap_for(60.0) {
            let half = 30.0;
            self.dc.DrawBitmap(
                &bmp,
                Some(&D2D_RECT_F {
                    left: cx - half,
                    top: cy - half,
                    right: cx + half,
                    bottom: cy + half,
                }),
                1.0,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
            return;
        }
        let back = if p.dark { 0x4A78E0 } else { 0x5B8AF0 };
        let front = if p.dark { 0x7BA4FF } else { 0x315ECA };
        self.fill([cx - 24.0, cy - 22.0, 34.0, 30.0], 8.0, back);
        self.fill([cx - 10.0, cy - 10.0, 34.0, 30.0], 8.0, front);
        self.fill([cx - 2.0, cy - 1.0, 18.0, 3.0], 1.5, 0xFFFFFF);
        self.fill([cx - 2.0, cy + 6.0, 11.0, 3.0], 1.5, 0xFFFFFF);
    }

    unsafe fn draw_win_buttons(&self, l: &Layout, v: &HostView, p: Palette) {
        if !l.show_vacant {
            return;
        }
        for (hit, rect, kind) in [
            (Hit::WinMin, l.win_min, 0),
            (Hit::WinMax, l.win_max, 1),
            (Hit::WinClose, l.win_close, 2),
        ] {
            let hovered = v.hover == hit;
            let pressed = v.pressed == hit;
            let mut fg = p.ink;
            if kind == 2 && (hovered || pressed) {
                self.fill(rect, 18.0, p.close_hover);
                fg = 0xFFFFFF;
            } else if hovered || pressed {
                self.fill(rect, 18.0, p.muted);
            }
            let cx = rect[0] + rect[2] / 2.0;
            let cy = rect[1] + rect[3] / 2.0;
            match kind {
                0 => self.line(cx - 5.5, cy, cx + 5.5, cy, 1.5, fg),
                1 => {
                    if v.maximized {
                        self.stroke([cx - 5.0, cy - 3.0, 8.0, 8.0], 1.2, 1.4, fg);
                        self.line(cx - 2.5, cy - 5.5, cx + 5.5, cy - 5.5, 1.4, fg);
                        self.line(cx + 5.5, cy - 5.5, cx + 5.5, cy + 2.5, 1.4, fg);
                    } else {
                        self.stroke([cx - 5.0, cy - 5.0, 10.0, 10.0], 1.4, 1.5, fg);
                    }
                }
                _ => {
                    self.line(cx - 5.0, cy - 5.0, cx + 5.0, cy + 5.0, 1.6, fg);
                    self.line(cx + 5.0, cy - 5.0, cx - 5.0, cy + 5.0, 1.6, fg);
                }
            }
            if v.keyboard_focus && v.focus == hit {
                self.stroke(rect, 18.0, 2.0, p.focus);
            }
        }
    }

    pub(crate) unsafe fn clip_rows(&self, top: f32, bottom: f32, right: f32) {
        self.dc.PushAxisAlignedClip(
            &D2D_RECT_F {
                left: 0.,
                top,
                right,
                bottom,
            },
            D2D1_ANTIALIAS_MODE_ALIASED,
        );
    }
    pub(crate) unsafe fn unclip_rows(&self) {
        self.dc.PopAxisAlignedClip();
    }

    pub unsafe fn paint_host(
        &mut self,
        host: HWND,
        dc: HDC,
        v: &HostView,
        l: &Layout,
        dirty_right: i32,
    ) {
        let r = l.paint_bounds(rect(host), dirty_right);
        let dpi = l.dpi as u32;
        if !self.begin(dc, r, dpi) {
            return;
        }
        let p = palette(v.dark);
        self.dc.Clear(Some(&color(p.frame)));

        // 右侧承载区（空态或独立/失败态）从 (side_dip, 0) 铺满，左侧带 20 DIP 圆角衔接外框
        let side_dip = side_width(v.collapsed) as f32;
        if l.show_vacant {
            let gw = (l.w_dip - side_dip).max(0.0);
            if gw > 0.0 {
                self.fill([side_dip, 0.0, gw + 24.0, l.h_dip], 20.0, p.ground);
            }
            self.draw_win_buttons(l, v, p);
            let cx = side_dip + gw / 2.0;
            let cy = l.h_dip / 2.0;
            if let Some(item) = &v.active_item {
                self.draw_wechat_badge(cx - 22.0, cy - 96.0, 44.0);
                self.text(
                    &item.name,
                    [side_dip + 24.0, cy - 40.0, (gw - 48.0).max(0.0), 30.0],
                    F_HERO,
                    p.ink,
                );
                if let Some(err) = item.failed {
                    self.text(
                        err,
                        [side_dip + 24.0, cy - 6.0, (gw - 48.0).max(0.0), 26.0],
                        F_SUB_C,
                        p.danger,
                    );
                } else {
                    let msg = format!(
                        "{} 正在独立运行。接入后，可以在侧栏切换到这个窗口。",
                        item.kind.label()
                    );
                    self.text(
                        &msg,
                        [side_dip + 24.0, cy - 6.0, (gw - 48.0).max(0.0), 26.0],
                        F_SUB_C,
                        p.minor,
                    );
                }
                if let Some(btn) = l.hero_primary {
                    let bg = if v.hover == Hit::HeroPrimary {
                        p.indicator
                    } else {
                        p.accent
                    };
                    self.fill(btn, 19.0, bg);
                    self.text(
                        if item.failed.is_some() {
                            "重新接入"
                        } else {
                            "接入窗口"
                        },
                        btn,
                        F_BTN,
                        p.on_accent,
                    );
                    if v.keyboard_focus && v.focus == Hit::HeroPrimary {
                        self.stroke(
                            [btn[0] - 2.0, btn[1] - 2.0, btn[2] + 4.0, btn[3] + 4.0],
                            21.0,
                            2.0,
                            p.focus,
                        );
                    }
                }
                if let Some(btn) = l.hero_secondary {
                    let bg = if v.hover == Hit::HeroSecondary {
                        p.hover
                    } else {
                        p.muted
                    };
                    self.fill(btn, 19.0, bg);
                    let label = format!("一键接入全部 ({})", v.pending_free);
                    self.text(&label, btn, F_BTN, p.ink);
                    if v.keyboard_focus && v.focus == Hit::HeroSecondary {
                        self.stroke(
                            [btn[0] - 2.0, btn[1] - 2.0, btn[2] + 4.0, btn[3] + 4.0],
                            21.0,
                            2.0,
                            p.focus,
                        );
                    }
                }
                if let Some(btn) = l.hero_link {
                    if v.hover == Hit::HeroLink {
                        self.fill(btn, 15.0, p.hover);
                    }
                    self.text("定位独立窗口", btn, F_BTN, p.accent);
                    if v.keyboard_focus && v.focus == Hit::HeroLink {
                        self.stroke(btn, 15.0, 2.0, p.focus);
                    }
                }
            } else {
                self.draw_app_emblem(cx, cy - 82.0, p);
                self.text(
                    "添加第一个微信账号",
                    [side_dip + 24.0, cy - 40.0, (gw - 48.0).max(0.0), 30.0],
                    F_HERO,
                    p.ink,
                );
                self.text(
                    "登录微信后，在这里集中管理多个窗口。",
                    [side_dip + 24.0, cy - 6.0, (gw - 48.0).max(0.0), 26.0],
                    F_SUB_C,
                    p.minor,
                );
                if let Some(btn) = l.hero_primary {
                    let bg = if v.hover == Hit::HeroPrimary {
                        p.indicator
                    } else {
                        p.accent
                    };
                    self.fill(btn, 19.0, bg);
                    self.text("添加账号", btn, F_BTN, p.on_accent);
                    if v.keyboard_focus && v.focus == Hit::HeroPrimary {
                        self.stroke(
                            [btn[0] - 2.0, btn[1] - 2.0, btn[2] + 4.0, btn[3] + 4.0],
                            21.0,
                            2.0,
                            p.focus,
                        );
                    }
                }
                if let Some(btn) = l.hero_secondary {
                    let bg = if v.hover == Hit::HeroSecondary {
                        p.hover
                    } else {
                        p.muted
                    };
                    self.fill(btn, 19.0, bg);
                    self.text("重新查找窗口", btn, F_BTN, p.ink);
                    if v.keyboard_focus && v.focus == Hit::HeroSecondary {
                        self.stroke(
                            [btn[0] - 2.0, btn[1] - 2.0, btn[2] + 4.0, btn[3] + 4.0],
                            21.0,
                            2.0,
                            p.focus,
                        );
                    }
                }
            }
        }

        // 悬浮栏柔和投影（浅色 0 8 16 #3B5D8B19，深色 0 10 20 #00000066；绝不画白色描边）
        if !p.high_contrast {
            let shadow_rgb = if p.dark { 0x000000 } else { 0x3B5D8B };
            let layers: &[(f32, f32, f32)] = if p.dark {
                &[(3.0, 5.0, 0.14), (6.0, 8.0, 0.10), (9.0, 10.0, 0.06)]
            } else {
                &[(2.0, 3.0, 0.05), (4.0, 6.0, 0.035), (7.0, 9.0, 0.02)]
            };
            for &(spread, dy, alpha) in layers {
                self.fill_a(
                    [
                        l.rail[0] - spread * 0.4,
                        l.rail[1] + dy - spread * 0.2,
                        l.rail[2] + spread * 0.8,
                        l.rail[3] + spread * 0.5,
                    ],
                    l.rail_radius + spread * 0.3,
                    shadow_rgb,
                    alpha,
                );
            }
        }

        // 悬浮栏主体（无白色描边/内高光）
        self.fill(l.rail, l.rail_radius, p.rail);
        if p.high_contrast {
            self.stroke(l.rail, l.rail_radius, 1.5, p.divider);
        }

        // 顶部折叠按钮与展开标题
        let ta = if v.reduced_motion {
            1.0
        } else {
            v.text_alpha.clamp(0.0, 1.0)
        };
        if !v.collapsed {
            self.text_a("我的账号", l.rail_title, F_TITLE, p.ink, ta);
        }
        if v.hover == Hit::Fold || v.pressed == Hit::Fold {
            self.fill(l.fold_btn, 20.0, p.hover);
        }
        self.draw_fold_icon(
            l.fold_btn[0] + l.fold_btn[2] / 2.0,
            l.fold_btn[1] + l.fold_btn[3] / 2.0,
            v.collapsed,
            p.rail_icon,
        );
        if v.keyboard_focus && v.focus == Hit::Fold {
            self.stroke(
                [
                    l.fold_btn[0] + 1.5,
                    l.fold_btn[1] + 1.5,
                    l.fold_btn[2] - 3.0,
                    l.fold_btn[3] - 3.0,
                ],
                18.5,
                2.0,
                p.focus,
            );
        }

        // 账号滚动区裁剪绘制
        self.dc.PushAxisAlignedClip(
            &D2D_RECT_F {
                left: l.account_clip[0],
                top: l.account_clip[1],
                right: l.account_clip[0] + l.account_clip[2],
                bottom: l.account_clip[1] + l.account_clip[3],
            },
            D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        );

        for (idx, item) in v.visible_items.iter().enumerate() {
            let Some(&row) = l.account_rows.get(idx) else {
                continue;
            };
            if row[1] + row[3] < l.account_clip[1] || row[1] > l.account_clip[1] + l.account_clip[3]
            {
                continue;
            }
            let is_active = v.active_id == Some(item.id);
            let is_hover = v.hover == Hit::Account(idx);
            let is_dragging = v.drag.is_some_and(|(id, _)| id == item.id);
            let drop_target = v
                .drag
                .is_some_and(|(id, target)| id != item.id && target == idx);

            let highlight =
                p.high_contrast && (is_active || is_hover || drop_target) && !v.collapsed;
            if !v.collapsed && (is_active || is_hover || drop_target) {
                self.fill(row, 0.0, p.rail_hover);
            }
            if drop_target {
                self.fill([row[0] + 8.0, row[1], row[2] - 16.0, 2.5], 1.2, p.indicator);
            }

            let tile_base = 40.0f32;
            let tile_s = tile_base * v.tile_scale(item.id);
            let tile_cx = if v.collapsed {
                row[0] + row[2] / 2.0
            } else {
                row[0] + 16.0 + tile_base / 2.0
            };
            let tile_cy = row[1] + row[3] / 2.0;
            let tile = [
                tile_cx - tile_s / 2.0,
                tile_cy - tile_s / 2.0,
                tile_s,
                tile_s,
            ];

            if is_active {
                let ring = [tile[0] - 1.5, tile[1] - 1.5, tile[2] + 3.0, tile[3] + 3.0];
                self.stroke(ring, (tile_s + 3.0) / 2.0, 3.0, p.indicator);
            }

            let tile_alpha = if is_dragging {
                0.48
            } else if !item.embedded {
                0.68
            } else {
                1.0
            };
            let mut drew_pic = false;
            let pic_bmp = match item.badge_mode {
                desktop::BadgeMode::Account => item
                    .account_avatar
                    .as_ref()
                    .and_then(|bytes| self.mem_avatar_bitmap(bytes, tile_base)),
                desktop::BadgeMode::Local => item
                    .avatar_path
                    .as_deref()
                    .and_then(|path| self.avatar_bitmap(host, path, tile_base)),
                desktop::BadgeMode::Initial => None,
            };
            if let Some(bmp) = pic_bmp {
                self.dc.DrawBitmap(
                    &bmp,
                    Some(&D2D_RECT_F {
                        left: tile[0],
                        top: tile[1],
                        right: tile[0] + tile[2],
                        bottom: tile[1] + tile[3],
                    }),
                    tile_alpha,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
                drew_pic = true;
            }
            if !drew_pic {
                self.fill_a(tile, tile_s / 2.0, item.tint, tile_alpha);
                self.text_a(&item.badge_text, tile, F_AVATAR, 0xFFFFFF, tile_alpha);
            }

            // 独立窗口显示 ↗；已接入账号只显示明确的消息数字。
            if !item.embedded {
                let mark = [tile[0] + tile[2] - 14.0, tile[1] - 5.0, 18.0, 18.0];
                self.fill(mark, 9.0, p.muted);
                self.text("↗", mark, F_TINY_C, p.ink);
            } else if item.unread {
                let label = if item.count > 99 {
                    "99+".to_owned()
                } else {
                    item.count.to_string()
                };
                let bw = if label.len() >= 3 {
                    28.0
                } else if label.len() == 2 {
                    22.0
                } else {
                    18.0
                };
                let bx = (tile[0] + tile[2] - bw + 6.0).min(row[0] + row[2] - bw - 2.0);
                let by = (tile[1] - 5.0).max(row[1] + 1.0);
                self.fill([bx, by, bw, 18.0], 9.0, p.badge);
                if p.high_contrast {
                    self.stroke([bx, by, bw, 18.0], 9., 1.5, p.on_accent);
                }
                self.text(
                    &label,
                    [bx, by, bw, 18.0],
                    F_BADGE,
                    if p.high_contrast {
                        p.on_accent
                    } else {
                        0xFFFFFF
                    },
                );
            }

            if !v.collapsed {
                let tx = row[0] + 16.0 + 40.0 + 11.0;
                let tw = (row[0] + row[2] - tx - 12.0).max(0.0);
                self.text_a(
                    &item.name,
                    [tx, row[1] + 9.0, tw, 22.0],
                    if is_active { F_ACC_BOLD } else { F_ACC },
                    if highlight { p.on_accent } else { p.ink },
                    ta,
                );
                self.text_a(
                    &item.status,
                    [tx, row[1] + 32.0, tw, 18.0],
                    F_SUB,
                    if highlight {
                        p.on_accent
                    } else if item.failed.is_some() {
                        p.danger
                    } else {
                        p.minor
                    },
                    ta,
                );
            }

            if v.keyboard_focus && v.focus == Hit::Account(idx) {
                self.stroke(
                    [row[0] + 3.0, row[1] + 2.0, row[2] - 6.0, row[3] - 4.0],
                    14.0,
                    2.0,
                    if highlight { p.on_accent } else { p.focus },
                );
            }
        }

        if let Some(btn) = l.no_unread_btn {
            if v.hover == Hit::NoUnreadReset {
                self.fill(btn, 14.0, p.hover);
            }
            self.text("✓ 无未读", btn, F_SUB_C, p.rail_icon);
            if v.keyboard_focus && v.focus == Hit::NoUnreadReset {
                self.stroke(btn, 14.0, 2.0, p.focus);
            }
        }

        // 添加账号按钮（虚线圆 + 符号，可滚达）
        let add_r = l.add_btn;
        if add_r[1] + add_r[3] >= l.account_clip[1]
            && add_r[1] <= l.account_clip[1] + l.account_clip[3]
        {
            if !v.collapsed && v.hover == Hit::Add {
                self.fill(add_r, 0.0, p.hover);
            }
            let cx = if v.collapsed {
                add_r[0] + add_r[2] / 2.0
            } else {
                add_r[0] + 16.0 + 20.0
            };
            let cy = add_r[1] + add_r[3] / 2.0;
            if v.collapsed && v.hover == Hit::Add {
                self.fill([cx - 20.0, cy - 20.0, 40.0, 40.0], 20.0, p.hover);
            }
            self.brush.SetColor(&color_a(p.rail_icon, 0.5));
            let mut center = D2D1_ELLIPSE::default().point;
            center.X = cx;
            center.Y = cy;
            self.dc.DrawEllipse(
                &D2D1_ELLIPSE {
                    point: center,
                    radiusX: 19.2,
                    radiusY: 19.2,
                },
                &self.brush,
                1.5,
                self.dashed.as_ref(),
            );
            self.draw_plus_icon(cx, cy, 6.5, p.rail_icon);
            if !v.collapsed {
                self.text_a(
                    "添加账号",
                    [add_r[0] + 67.0, add_r[1], add_r[2] - 78.0, add_r[3]],
                    F_MENU,
                    p.rail_icon,
                    ta,
                );
            }
            if v.keyboard_focus && v.focus == Hit::Add {
                self.stroke(
                    [
                        add_r[0] + 3.0,
                        add_r[1] + 2.0,
                        add_r[2] - 6.0,
                        add_r[3] - 4.0,
                    ],
                    14.0,
                    2.0,
                    p.focus,
                );
            }
        }

        self.dc.PopAxisAlignedClip();

        // 底部固定操作区：只看未读、下一个未读、分隔线、设置
        for (hit, btn, active_on, label) in [
            (
                Hit::Filter,
                l.filter_btn,
                v.only_unread,
                if v.only_unread {
                    "显示全部"
                } else {
                    "只看未读"
                },
            ),
            (Hit::NextUnread, l.next_btn, false, "下一个未读"),
            (Hit::Settings, l.settings_btn, false, "设置"),
        ] {
            let hovered = v.hover == hit;
            if active_on || hovered {
                self.fill(btn, 20.0, p.rail_hover);
            }
            if active_on {
                self.stroke(
                    [btn[0] + 0.75, btn[1] + 0.75, btn[2] - 1.5, btn[3] - 1.5],
                    19.25,
                    1.5,
                    p.indicator,
                );
            }
            let icon_rgb = if p.high_contrast && (hovered || active_on) {
                p.on_accent
            } else if active_on {
                p.indicator
            } else {
                p.rail_icon
            };
            let icx = if v.collapsed {
                btn[0] + btn[2] / 2.0
            } else {
                btn[0] + 26.0
            };
            let icy = btn[1] + btn[3] / 2.0;
            match hit {
                Hit::Filter => {
                    self.draw_inbox_icon(icx, icy, icon_rgb, if active_on { 2.2 } else { 1.65 })
                }
                Hit::NextUnread => self.draw_next_icon(icx, icy, icon_rgb),
                Hit::Settings => self.draw_settings_icon(icx, icy, icon_rgb),
                _ => {}
            }
            if !v.collapsed {
                self.text_a(
                    label,
                    [btn[0] + 49.0, btn[1], btn[2] - 58.0, btn[3]],
                    F_MENU,
                    icon_rgb,
                    ta,
                );
            }
            if hit == Hit::Settings && v.update_available {
                let (dx, dy) = if v.collapsed {
                    (btn[0] + btn[2] - 9.0, btn[1] + 9.0)
                } else {
                    (btn[0] + btn[2] - 12.0, btn[1] + 10.0)
                };
                let ring = if hovered { p.rail_hover } else { p.rail };
                self.dot(dx, dy, 4.8, ring);
                self.dot(dx, dy, 3.4, p.badge);
            }
            if v.keyboard_focus && v.focus == hit {
                self.stroke(
                    [btn[0] + 1.5, btn[1] + 1.5, btn[2] - 3.0, btn[3] - 3.0],
                    18.5,
                    2.0,
                    p.focus,
                );
            }
        }
        self.fill(
            [l.rail[0] + 14.0, l.divider_y, l.rail[2] - 28.0, 1.0],
            0.0,
            p.divider,
        );

        self.finish(host);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PopoverIcon {
    None,
    Switch,
    Edit,
    Pin,
    Locate,
    Detach,
    Dock,
    Restore,
    Unread,
    ThemeSystem,
    ThemeLight,
    ThemeDark,
    Exit,
}

impl Canvas {
    pub(crate) unsafe fn draw_menu_icon(&self, icon: PopoverIcon, cx: f32, cy: f32, rgb: u32) {
        match icon {
            PopoverIcon::None => {}
            PopoverIcon::Switch => self.draw_fold_icon(cx, cy, true, rgb),
            PopoverIcon::Edit => {
                self.line(cx - 5.5, cy + 5.5, cx + 4.5, cy - 4.5, 1.5, rgb);
                self.line(cx - 5.5, cy + 5.5, cx - 2.0, cy + 5.5, 1.4, rgb);
                self.line(cx + 1.5, cy - 4.5, cx + 4.5, cy - 1.5, 1.4, rgb);
            }
            PopoverIcon::Pin => {
                self.line(cx - 5.5, cy + 5.5, cx + 1.0, cy - 1.0, 1.5, rgb);
                self.stroke([cx - 1.5, cy - 6.0, 7.5, 7.5], 2.0, 1.5, rgb);
            }
            PopoverIcon::Locate => {
                self.stroke([cx - 7.0, cy - 5.5, 14.0, 10.0], 1.8, 1.5, rgb);
                self.line(cx, cy + 4.5, cx, cy + 7.0, 1.5, rgb);
                self.line(cx - 3.5, cy + 7.0, cx + 3.5, cy + 7.0, 1.5, rgb);
            }
            PopoverIcon::Detach => {
                self.stroke([cx - 6.5, cy - 4.5, 11.0, 11.0], 2.0, 1.5, rgb);
                self.line(cx - 1.0, cy + 1.0, cx + 6.5, cy - 6.5, 1.5, rgb);
                self.line(cx + 2.0, cy - 6.5, cx + 6.5, cy - 6.5, 1.5, rgb);
                self.line(cx + 6.5, cy - 6.5, cx + 6.5, cy - 2.0, 1.5, rgb);
            }
            PopoverIcon::Dock => {
                self.stroke([cx - 6.5, cy - 4.5, 11.0, 11.0], 2.0, 1.5, rgb);
                self.line(cx + 6.5, cy - 6.5, cx - 1.0, cy + 1.0, 1.5, rgb);
                self.line(cx - 1.0, cy + 1.0, cx + 3.5, cy + 1.0, 1.5, rgb);
                self.line(cx - 1.0, cy + 1.0, cx - 1.0, cy - 3.5, 1.5, rgb);
            }
            PopoverIcon::Restore => {
                self.stroke([cx - 6.5, cy - 5.5, 13.0, 11.0], 2.0, 1.5, rgb);
                self.line(cx - 6.5, cy - 2.0, cx + 6.5, cy - 2.0, 1.3, rgb);
            }
            PopoverIcon::Unread => self.draw_inbox_icon(cx, cy, rgb, 1.5),
            PopoverIcon::ThemeSystem => {
                self.stroke([cx - 7.0, cy - 5.5, 14.0, 10.0], 1.8, 1.5, rgb);
                self.line(cx - 3.0, cy + 6.5, cx + 3.0, cy + 6.5, 1.5, rgb);
            }
            PopoverIcon::ThemeLight => {
                self.stroke([cx - 3.5, cy - 3.5, 7.0, 7.0], 3.5, 1.5, rgb);
                for deg in [0.0f32, 45.0, 90.0, 135.0, 180.0, 225.0, 270.0, 315.0] {
                    let rad = deg.to_radians();
                    self.line(
                        cx + rad.cos() * 5.6,
                        cy + rad.sin() * 5.6,
                        cx + rad.cos() * 7.6,
                        cy + rad.sin() * 7.6,
                        1.3,
                        rgb,
                    );
                }
            }
            PopoverIcon::ThemeDark => {
                // Arc with its upper-right quadrant cut away (crescent).
                for i in 0..24 {
                    let y = -6. + (i as f32 + 0.5) * 0.5;
                    let edge = (36. - y * y).sqrt();
                    let cut = 36. - (y + 2.5) * (y + 2.5);
                    let x = if cut > 0. {
                        (3. - cut.sqrt()).min(edge)
                    } else {
                        edge
                    };
                    if x > -edge {
                        self.fill([cx - edge, cy + y, x + edge, 0.65], 0., rgb);
                    }
                }
            }
            PopoverIcon::Exit => {
                self.line(cx - 5.0, cy - 5.0, cx + 5.0, cy + 5.0, 1.6, rgb);
                self.line(cx + 5.0, cy - 5.0, cx - 5.0, cy + 5.0, 1.6, rgb);
            }
        }
    }
}

pub enum PopoverRow {
    Header(&'static str),
    Identity {
        title: String,
        subtitle: String,
    },
    Divider,
    Action {
        id: usize,
        label: &'static str,
        icon: PopoverIcon,
        checked: bool,
        toggle: Option<bool>,
        danger: bool,
    },
}

impl PopoverRow {
    fn height(&self) -> f32 {
        match self {
            Self::Header(_) => 26.0,
            Self::Identity { .. } => 56.0,
            Self::Divider => 9.0,
            Self::Action { .. } => 36.0,
        }
    }
    fn action_id(&self) -> Option<usize> {
        match self {
            Self::Action { id, .. } => Some(*id),
            _ => None,
        }
    }
}

struct PopoverState {
    title: String,
    width: f32,
    rows: Vec<PopoverRow>,
    dark: bool,
    hover: Option<usize>,
    result: Option<usize>,
    done: bool,
    canvas: Canvas,
}

fn popover_hit(rows: &[PopoverRow], dip_y: f32) -> Option<usize> {
    let mut y = 6.0;
    for (i, row) in rows.iter().enumerate() {
        let h = row.height();
        if dip_y >= y && dip_y < y + h {
            return row.action_id().map(|_| i);
        }
        y += h;
    }
    None
}

unsafe fn paint_popover(w: HWND, dc: HDC, st: &mut PopoverState, focus: i32) {
    let r = rect(w);
    let dpi = GetDpiForWindow(w).max(96);
    if !st.canvas.begin(dc, r, dpi) {
        return;
    }
    let scale_dip = 96.0 / dpi as f32;
    let (cw, ch) = (r.right as f32 * scale_dip, r.bottom as f32 * scale_dip);
    let p = palette(st.dark);
    st.canvas.dc.Clear(Some(&color(p.paper)));
    if p.high_contrast {
        st.canvas.stroke(
            [0.5, 0.5, (cw - 1.0).max(0.0), (ch - 1.0).max(0.0)],
            14.0,
            1.5,
            p.divider,
        );
    } else if !p.dark {
        st.canvas.stroke(
            [0.5, 0.5, (cw - 1.0).max(0.0), (ch - 1.0).max(0.0)],
            14.0,
            1.0,
            p.divider,
        );
    }
    let mut y = 6.0;
    for (i, row) in st.rows.iter().enumerate() {
        let h = row.height();
        match row {
            PopoverRow::Header(title) => {
                st.canvas
                    .text(title, [12.0, y + 2.0, cw - 24.0, h - 2.0], F_SUB, p.minor);
            }
            PopoverRow::Identity { title, subtitle } => {
                st.canvas
                    .text(title, [12.0, y + 7.0, cw - 24.0, 22.0], F_ACC, p.ink);
                st.canvas
                    .text(subtitle, [12.0, y + 29.0, cw - 24.0, 18.0], F_SUB, p.minor);
                st.canvas
                    .fill([12.0, y + h - 1.0, cw - 24.0, 1.0], 0.0, p.divider);
            }
            PopoverRow::Divider => {
                st.canvas
                    .fill([12.0, y + 4.0, cw - 24.0, 1.0], 0.0, p.divider);
            }
            PopoverRow::Action {
                label,
                icon,
                checked,
                toggle,
                danger,
                ..
            } => {
                let hovered = st.hover == Some(i);
                if hovered {
                    st.canvas.fill(
                        [6.0, y + 1.0, cw - 12.0, h - 2.0],
                        10.0,
                        if p.high_contrast {
                            p.rail_hover
                        } else {
                            p.hover
                        },
                    );
                }
                let text_rgb = if hovered && p.high_contrast {
                    p.on_accent
                } else if *danger {
                    p.danger
                } else if *checked {
                    p.accent
                } else {
                    p.ink
                };
                let text_x = if *icon != PopoverIcon::None {
                    st.canvas.draw_menu_icon(*icon, 20.5, y + h / 2.0, text_rgb);
                    41.0 // 左边 12 + 图标 17 + 间距 12
                } else {
                    14.0
                };
                let right_pad = if toggle.is_some() { 56.0 } else { 14.0 };
                st.canvas.text(
                    label,
                    [text_x, y, (cw - text_x - right_pad).max(0.0), h],
                    F_MENU,
                    text_rgb,
                );
                if let Some(on) = *toggle {
                    let (tw, th) = (36.0, 20.0);
                    let tx = cw - 14.0 - tw;
                    let ty = y + (h - th) / 2.0;
                    st.canvas.fill(
                        [tx, ty, tw, th],
                        th / 2.0,
                        if on { p.accent } else { p.minor },
                    );
                    let knob_x = if on { tx + tw - 10.0 } else { tx + 10.0 };
                    st.canvas.dot(
                        knob_x,
                        ty + th / 2.0,
                        7.0,
                        if on { p.on_accent } else { p.paper },
                    );
                } else if *checked {
                    st.canvas.dot(cw - 18.0, y + h / 2.0, 3.5, p.accent);
                }
            }
        }
        y += h;
    }
    focus_ring(st, &st.canvas, focus, p);
    st.canvas.finish(w);
}

impl Panel for PopoverState {
    const MENU: bool = true;
    fn title(&self) -> String {
        self.title.clone()
    }
    fn controls(&self) -> Vec<Control> {
        let mut y = 6.;
        let mut controls = Vec::new();
        for (i, row) in self.rows.iter().enumerate() {
            let h = row.height();
            if let PopoverRow::Action {
                label,
                checked,
                toggle,
                ..
            } = row
            {
                let state = match toggle {
                    Some(true) => "，开",
                    Some(false) => "，关",
                    None if *checked => "，已选中",
                    _ => "",
                };
                controls.push(Control::new(
                    i as i32 + 100,
                    [6., y + 1., self.width - 12., h - 2.],
                    format!("{label}{state}"),
                ));
            }
            y += h;
        }
        controls
    }
    fn hit(&self, x: f32, y: f32) -> i32 {
        if x < 0. || x >= self.width {
            return 0;
        }
        popover_hit(&self.rows, y).map_or(0, |i| i as i32 + 100)
    }
    unsafe fn paint(&mut self, w: HWND, dc: HDC, hover: i32, focus: i32) {
        self.hover = usize::try_from(if hover >= 100 { hover } else { focus } - 100).ok();
        paint_popover(w, dc, self, focus);
    }
    unsafe fn activate(body: &RefCell<Self>, w: HWND, code: i32) {
        if code == REFRESH {
            return;
        }
        let mut st = body.borrow_mut();
        st.result = usize::try_from(code - 100)
            .ok()
            .and_then(|i| st.rows.get(i)?.action_id());
        st.done = true;
        PostMessageW(w, WM_NULL, 0, 0);
    }
}

pub unsafe fn clamp_to_monitor(x: i32, y: i32, w: i32, h: i32, pt: POINT) -> (i32, i32) {
    let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if GetMonitorInfoW(mon, &mut info) == 0 {
        return (x, y);
    }
    let work = info.rcWork;
    let margin = 8;
    let cx = x.clamp(
        work.left + margin,
        (work.right - w - margin).max(work.left + margin),
    );
    let cy = y.clamp(
        work.top + margin,
        (work.bottom - h - margin).max(work.top + margin),
    );
    (cx, cy)
}

pub unsafe fn show_popover_sized(
    host: HWND,
    dark: bool,
    title: &str,
    rows: Vec<PopoverRow>,
    anchor: Option<RECT>,
    dip_width: i32,
    side_anchor: bool,
) -> Option<usize> {
    let Ok(canvas) = Canvas::new() else {
        return None;
    };
    let module = GetModuleHandleW(null());
    let cls = w!("WeDock.Popover");
    let wc = WNDCLASSW {
        hInstance: module,
        lpfnWndProc: Some(Dialog::<PopoverState>::proc),
        lpszClassName: cls,
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        ..Default::default()
    };
    RegisterClassW(&wc);
    let dpi = GetDpiForWindow(host).max(96) as i32;
    let mut actual_dip_w = dip_width as f32;
    for row in &rows {
        if let PopoverRow::Action {
            label,
            icon,
            toggle,
            ..
        } = row
        {
            let extra = if *icon != PopoverIcon::None {
                56.0
            } else {
                30.0
            } + if toggle.is_some() { 48.0 } else { 0.0 };
            actual_dip_w = actual_dip_w.max(canvas.measure_text(label, F_MENU) + extra);
        }
    }
    let total_dip_h: f32 = 12.0 + rows.iter().map(PopoverRow::height).sum::<f32>();
    let pw = scale(actual_dip_w.ceil() as i32, dpi);
    let ph = scale(total_dip_h.ceil() as i32, dpi);
    let (raw_x, raw_y, ref_pt) = if let Some(br) = anchor {
        let gap = scale(8, dpi);
        if side_anchor {
            (
                br.right + gap,
                br.top,
                POINT {
                    x: br.right,
                    y: br.top,
                },
            )
        } else {
            (
                br.left,
                br.top - ph - gap,
                POINT {
                    x: br.left,
                    y: br.top,
                },
            )
        }
    } else {
        let mut pt = POINT::default();
        GetCursorPos(&mut pt);
        (pt.x, pt.y - ph, pt)
    };
    let (x, y) = clamp_to_monitor(raw_x, raw_y, pw, ph, ref_pt);
    let state = Dialog::new(PopoverState {
        title: title.to_string(),
        width: actual_dip_w,
        rows,
        dark,
        hover: None,
        result: None,
        done: false,
        canvas,
    });
    let pop = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        cls,
        wide(title).as_ptr(),
        WS_POPUP | WS_CLIPCHILDREN,
        x,
        y,
        pw,
        ph,
        host,
        null_mut(),
        module,
        null(),
    );
    if pop.is_null() {
        return None;
    }
    state.bind(pop);
    apply_rounded_window(pop, dark, palette(dark));
    ShowWindow(pop, SW_SHOW);
    SetForegroundWindow(pop);
    SetFocus(pop);
    let mut msg = MSG::default();
    while state.running(|s| s.done) && IsWindow(pop) != 0 && crate::modal_message(&mut msg) {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    if IsWindow(pop) != 0 {
        SetWindowLongPtrW(pop, GWLP_USERDATA, 0);
        DestroyWindow(pop);
    }
    state.body.into_inner().result
}

pub unsafe fn show_popover(
    host: HWND,
    dark: bool,
    title: &str,
    rows: Vec<PopoverRow>,
    anchor: Option<RECT>,
) -> Option<usize> {
    show_popover_sized(host, dark, title, rows, anchor, 224, false)
}

// 无焦点身份提示卡（收起态悬停或键盘聚焦账号时在右侧显示完整名称与状态，绝不夺焦点）。
// Hold a strong reference across nested Win32 calls, including a possible NCDESTROY.
unsafe fn overlay_state<T>(w: HWND) -> Option<std::rc::Rc<RefCell<T>>> {
    let raw = GetWindowLongPtrW(w, GWLP_USERDATA) as *const RefCell<T>;
    if raw.is_null() {
        return None;
    }
    std::rc::Rc::increment_strong_count(raw);
    Some(std::rc::Rc::from_raw(raw))
}

unsafe fn remove_overlay<T>(w: HWND) {
    let raw = SetWindowLongPtrW(w, GWLP_USERDATA, 0) as *const RefCell<T>;
    if !raw.is_null() {
        drop(std::rc::Rc::from_raw(raw));
    }
}

struct HoverCardData {
    dark: bool,
    title: String,
    subtitle: String,
    canvas: Canvas,
}

unsafe fn paint_hover_card(w: HWND, dc: HDC, st: &mut HoverCardData) {
    let r = rect(w);
    let dpi = GetDpiForWindow(w).max(96);
    if st.canvas.begin(dc, r, dpi) {
        let s = 96.0 / dpi as f32;
        let (cw, ch) = (r.right as f32 * s, r.bottom as f32 * s);
        let p = palette(st.dark);
        st.canvas.dc.Clear(Some(&color(p.paper)));
        if !p.dark || p.high_contrast {
            st.canvas.stroke(
                [0.5, 0.5, (cw - 1.0).max(0.0), (ch - 1.0).max(0.0)],
                14.0,
                1.0,
                p.divider,
            );
        }
        st.canvas.text(
            &st.title,
            [14.0, 10.0, (cw - 28.0).max(0.0), 22.0],
            F_ACC,
            p.ink,
        );
        st.canvas.text(
            &st.subtitle,
            [14.0, 32.0, (cw - 28.0).max(0.0), 20.0],
            F_SUB,
            p.minor,
        );
        st.canvas.finish(w);
    }
}

unsafe extern "system" fn hover_card_proc(w: HWND, m: u32, wp: usize, lp: isize) -> isize {
    let Some(cell) = overlay_state::<HoverCardData>(w) else {
        return DefWindowProcW(w, m, wp, lp);
    };
    if m == WM_DPICHANGED {
        modal::dpi_changed(w, lp);
        return 0;
    }
    match m {
        WM_ERASEBKGND => return 1,
        WM_NCHITTEST => return HTTRANSPARENT as isize,
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(w, &mut ps);
            if let Ok(mut data) = cell.try_borrow_mut() {
                paint_hover_card(w, dc, &mut data);
            }
            EndPaint(w, &ps);
            return 0;
        }
        WM_PRINTCLIENT => {
            if let Ok(mut data) = cell.try_borrow_mut() {
                paint_hover_card(w, wp as HDC, &mut data);
            }
            return 0;
        }
        WM_NCDESTROY => {
            remove_overlay::<HoverCardData>(w);
            return 0;
        }
        _ => {}
    }
    DefWindowProcW(w, m, wp, lp)
}

pub struct HoverCard {
    hwnd: HWND,
    shown_key: Option<(u64, bool)>,
}

impl HoverCard {
    pub fn new() -> Self {
        Self {
            hwnd: null_mut(),
            shown_key: None,
        }
    }

    pub unsafe fn show(
        &mut self,
        host: HWND,
        dark: bool,
        account_id: u64,
        title: &str,
        subtitle: &str,
        anchor: RECT,
    ) {
        if self.hwnd.is_null() || IsWindow(self.hwnd) == 0 {
            let Ok(canvas) = Canvas::new() else { return };
            let module = GetModuleHandleW(null());
            let cls = w!("WeDock.HoverCard");
            let wc = WNDCLASSW {
                hInstance: module,
                lpfnWndProc: Some(hover_card_proc),
                lpszClassName: cls,
                ..Default::default()
            };
            RegisterClassW(&wc);
            let data = std::rc::Rc::new(RefCell::new(HoverCardData {
                dark,
                title: title.to_owned(),
                subtitle: subtitle.to_owned(),
                canvas,
            }));
            let w = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                cls,
                w!("账号提示"),
                WS_POPUP | WS_CLIPCHILDREN,
                0,
                0,
                1,
                1,
                host,
                null_mut(),
                module,
                null(),
            );
            if w.is_null() {
                return;
            }
            SetWindowLongPtrW(w, GWLP_USERDATA, std::rc::Rc::into_raw(data) as isize);
            apply_rounded_window(w, dark, palette(dark));
            self.hwnd = w;
        }
        let Some(cell) = overlay_state::<HoverCardData>(self.hwnd) else {
            return;
        };
        let Ok(mut st) = cell.try_borrow_mut() else {
            return;
        };
        let theme_changed = st.dark != dark;
        st.dark = dark;
        let same = self.shown_key == Some((account_id, dark))
            && st.title == title
            && st.subtitle == subtitle
            && IsWindowVisible(self.hwnd) != 0;
        if same {
            return;
        }
        st.title = title.to_owned();
        st.subtitle = subtitle.to_owned();
        let dpi = GetDpiForWindow(host).max(96) as i32;
        let tw = st.canvas.measure_text(title, F_ACC);
        let sw = st.canvas.measure_text(subtitle, F_SUB);
        drop(st);
        if theme_changed {
            apply_rounded_window(self.hwnd, dark, palette(dark));
        }
        let dip_w = (tw.max(sw) + 32.0).clamp(132.0, 260.0);
        let pw = scale(dip_w.ceil() as i32, dpi);
        let ph = scale(62, dpi);
        let gap = scale(10, dpi);
        let raw_x = anchor.right + gap;
        let raw_y = anchor.top + (anchor.bottom - anchor.top - ph) / 2;
        let (x, y) = clamp_to_monitor(
            raw_x,
            raw_y,
            pw,
            ph,
            POINT {
                x: anchor.right,
                y: anchor.top,
            },
        );
        SetWindowPos(
            self.hwnd,
            HWND_TOPMOST,
            x,
            y,
            pw,
            ph,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        InvalidateRect(self.hwnd, null(), 0);
        UpdateWindow(self.hwnd);
        self.shown_key = Some((account_id, dark));
    }

    pub unsafe fn hide(&mut self) {
        self.shown_key = None;
        if !self.hwnd.is_null() && IsWindow(self.hwnd) != 0 && IsWindowVisible(self.hwnd) != 0 {
            ShowWindow(self.hwnd, SW_HIDE);
        }
    }
}

impl Drop for HoverCard {
    fn drop(&mut self) {
        unsafe {
            if !self.hwnd.is_null() && IsWindow(self.hwnd) != 0 {
                DestroyWindow(self.hwnd);
            }
        }
    }
}

// 独立无焦点底部提示条（即使右侧嵌入了微信 也能浮在上方可见，绝不夺焦点）。
struct ToastData {
    dark: bool,
    shown: bool,
    text: String,
    canvas: Canvas,
}

unsafe fn paint_toast(w: HWND, dc: HDC, st: &mut ToastData) {
    let r = rect(w);
    let dpi = GetDpiForWindow(w).max(96);
    if st.canvas.begin(dc, r, dpi) {
        let s = 96.0 / dpi as f32;
        let (cw, ch) = (r.right as f32 * s, r.bottom as f32 * s);
        let p = palette(st.dark);
        st.canvas.dc.Clear(Some(&color(p.ink)));
        st.canvas.text(
            &st.text,
            [16.0, 0.0, (cw - 32.0).max(0.0), ch],
            F_BTN,
            p.paper,
        );
        st.canvas.finish(w);
    }
}

unsafe extern "system" fn toast_proc(w: HWND, m: u32, wp: usize, lp: isize) -> isize {
    let Some(cell) = overlay_state::<ToastData>(w) else {
        return DefWindowProcW(w, m, wp, lp);
    };
    if m == WM_DPICHANGED {
        modal::dpi_changed(w, lp);
        return 0;
    }
    match m {
        WM_ERASEBKGND => return 1,
        WM_NCHITTEST => return HTTRANSPARENT as isize,
        WM_WINDOWPOSCHANGING => {
            if cell.try_borrow().is_ok_and(|st| !st.shown) {
                let pos = &mut *(lp as *mut WINDOWPOS);
                pos.flags = (pos.flags & !SWP_SHOWWINDOW) | SWP_HIDEWINDOW;
            }
            return 0;
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(w, &mut ps);
            if let Ok(mut data) = cell.try_borrow_mut() {
                paint_toast(w, dc, &mut data);
            }
            EndPaint(w, &ps);
            return 0;
        }
        WM_PRINTCLIENT => {
            if let Ok(mut data) = cell.try_borrow_mut() {
                paint_toast(w, wp as HDC, &mut data);
            }
            return 0;
        }
        WM_NCDESTROY => {
            remove_overlay::<ToastData>(w);
            return 0;
        }
        _ => {}
    }
    DefWindowProcW(w, m, wp, lp)
}

pub struct ToastWindow {
    hwnd: HWND,
}

impl ToastWindow {
    pub fn new() -> Self {
        Self { hwnd: null_mut() }
    }
    pub unsafe fn show(&mut self, host: HWND, dark: bool, text: &str) {
        if IsWindowVisible(host) == 0 || IsIconic(host) != 0 {
            self.hide();
            return;
        }
        if self.hwnd.is_null() || IsWindow(self.hwnd) == 0 {
            let Ok(canvas) = Canvas::new() else { return };
            let module = GetModuleHandleW(null());
            let cls = w!("WeDock.Toast");
            let wc = WNDCLASSW {
                hInstance: module,
                lpfnWndProc: Some(toast_proc),
                lpszClassName: cls,
                ..Default::default()
            };
            RegisterClassW(&wc);
            let data = std::rc::Rc::new(RefCell::new(ToastData {
                dark,
                shown: true,
                text: text.to_owned(),
                canvas,
            }));
            let w = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                cls,
                w!("提示"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                host,
                null_mut(),
                module,
                null(),
            );
            if w.is_null() {
                return;
            }
            SetWindowLongPtrW(w, GWLP_USERDATA, std::rc::Rc::into_raw(data) as isize);
            apply_rounded_window(w, dark, palette(dark));
            self.hwnd = w;
        }
        let Some(cell) = overlay_state::<ToastData>(self.hwnd) else {
            return;
        };
        let Ok(mut st) = cell.try_borrow_mut() else {
            return;
        };
        st.dark = dark;
        st.shown = true;
        st.text = text.to_owned();
        let tw = (st.canvas.measure_text(text, F_BTN) + 40.0).clamp(160.0, 520.0);
        drop(st);
        apply_rounded_window(self.hwnd, dark, palette(dark));
        let dpi = GetDpiForWindow(host).max(96) as i32;
        let pw = scale(tw.ceil() as i32, dpi);
        let ph = scale(40, dpi);
        let mut hr = RECT::default();
        GetWindowRect(host, &mut hr);
        let raw_x = (hr.left + hr.right - pw) / 2;
        let raw_y = hr.bottom - ph - scale(28, dpi);
        let (x, y) = clamp_to_monitor(
            raw_x,
            raw_y,
            pw,
            ph,
            POINT {
                x: (hr.left + hr.right) / 2,
                y: (hr.top + hr.bottom) / 2,
            },
        );
        SetWindowPos(
            self.hwnd,
            HWND_TOPMOST,
            x,
            y,
            pw,
            ph,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        InvalidateRect(self.hwnd, null(), 0);
    }
    pub unsafe fn is_visible(&self) -> bool {
        !self.hwnd.is_null() && IsWindow(self.hwnd) != 0 && IsWindowVisible(self.hwnd) != 0
    }
    pub unsafe fn hide(&mut self) {
        if self.hwnd.is_null() {
            return;
        }
        if IsWindow(self.hwnd) == 0 {
            self.hwnd = null_mut();
            return;
        }
        if let Some(cell) = overlay_state::<ToastData>(self.hwnd) {
            if let Ok(mut st) = cell.try_borrow_mut() {
                st.shown = false;
            }
        }
        if IsWindowVisible(self.hwnd) != 0 {
            ShowWindow(self.hwnd, SW_HIDE);
        } else {
            // 宿主最小化等场景会由内核给 owned popup 置位 WFHIDDENPOPUP 且清 WS_VISIBLE；
            // 此时 ShowWindow(SW_HIDE) 会早退不清除该标志，直接销毁句柄避免还原宿主后永久复活。
            DestroyWindow(self.hwnd);
            self.hwnd = null_mut();
        }
    }
}

impl Drop for ToastWindow {
    fn drop(&mut self) {
        unsafe {
            if !self.hwnd.is_null() && IsWindow(self.hwnd) != 0 {
                DestroyWindow(self.hwnd);
            }
        }
    }
}

pub struct EditResult {
    pub note: String,
    pub tone: usize,
    pub mode: desktop::BadgeMode,
    pub avatar_path: Option<String>,
}

const RENAME_EDIT_ID: i32 = 103;
const EM_SETSEL_MSG: u32 = 0x00B1;
struct EditState {
    dark: bool,
    original_note: String,
    value: String,
    tone: usize,
    mode: desktop::BadgeMode,
    has_account_avatar: bool,
    avatar_path: Option<String>,
    error: Option<&'static str>,
    accepted: bool,
    done: bool,
    edit: HWND,
    font: HFONT,
    input_brush: HBRUSH,
    hover: i32,
    edit_focused: bool,
    ime_composing: bool,
    canvas: Canvas,
}

impl Drop for EditState {
    fn drop(&mut self) {
        unsafe {
            if !self.font.is_null() {
                DeleteObject(self.font as _);
            }
            if !self.input_brush.is_null() {
                DeleteObject(self.input_brush as _);
            }
        }
    }
}

// hit codes:
// 1=close, 2=cancel, 3=save, 4=reset default, 5=radio account, 6=radio initial, 8=radio local, 7=pick avatar, 10..15=tones
fn edit_hit(dx: f32, dy: f32) -> i32 {
    if (352.0..=384.0).contains(&dx) && (18.0..=50.0).contains(&dy) {
        return 1;
    }
    if (180.0..=208.0).contains(&dy) {
        if (24.0..=122.0).contains(&dx) {
            return 5;
        }
        if (132.0..=230.0).contains(&dx) {
            return 6;
        }
        if (240.0..=360.0).contains(&dx) {
            return 8;
        }
    }
    if (246.0..=376.0).contains(&dx) && (220.0..=252.0).contains(&dy) {
        return 7;
    }
    for i in 0..TONES.len() {
        let cx = 37.0 + i as f32 * 36.0;
        let cy = 236.0;
        if (dx - cx).hypot(dy - cy) <= 14.0 {
            return 10 + i as i32;
        }
    }
    if (24.0..=132.0).contains(&dx) && (314.0..=352.0).contains(&dy) {
        return 4;
    }
    if (194.0..=278.0).contains(&dx) && (314.0..=352.0).contains(&dy) {
        return 2;
    }
    if (288.0..=376.0).contains(&dx) && (314.0..=352.0).contains(&dy) {
        return 3;
    }
    0
}

unsafe fn paint_edit(w: HWND, dc: HDC, st: &mut EditState, focus: i32) {
    let r = rect(w);
    let dpi = GetDpiForWindow(w).max(96);
    if !st.canvas.begin(dc, r, dpi) {
        return;
    }
    let scale_dip = 96.0 / dpi as f32;
    let (cw, ch) = (r.right as f32 * scale_dip, r.bottom as f32 * scale_dip);
    let p = palette(st.dark);
    st.canvas.dc.Clear(Some(&color(p.paper)));
    if !p.dark || p.high_contrast {
        st.canvas.stroke(
            [0.5, 0.5, (cw - 1.0).max(0.0), (ch - 1.0).max(0.0)],
            16.0,
            1.0,
            p.divider,
        );
    }
    st.canvas
        .text("修改备注与标识", [24.0, 20.0, 290.0, 28.0], F_HEAD, p.ink);
    if st.hover == 1 {
        st.canvas.fill([352.0, 18.0, 32.0, 32.0], 16.0, p.hover);
    }
    st.canvas
        .text("×", [352.0, 17.0, 32.0, 32.0], F_BTN, p.minor);

    st.canvas
        .text("账号备注", [24.0, 62.0, 200.0, 20.0], F_MENU, p.ink);
    st.canvas.fill([24.0, 88.0, cw - 48.0, 42.0], 12.0, p.muted);
    st.canvas.stroke(
        [24.5, 88.5, cw - 49.0, 41.0],
        12.0,
        if st.edit_focused { 1.8 } else { 1.0 },
        if st.error.is_some() {
            p.danger
        } else if st.edit_focused {
            p.focus
        } else {
            p.divider
        },
    );
    if let Some(err) = st.error {
        st.canvas
            .text(err, [24.0, 134.0, cw - 48.0, 18.0], F_SUB, p.danger);
    } else {
        st.canvas.text(
            "最多 16 个字符，留空显示账号编号",
            [24.0, 134.0, cw - 48.0, 18.0],
            F_SUB,
            p.minor,
        );
    }

    st.canvas
        .text("侧栏标识", [24.0, 156.0, 200.0, 20.0], F_MENU, p.ink);
    // 三选一单选组：使用头像（账号真实头像） / 备注首字 / 本地头像
    for (hit, x, label, checked) in [
        (5, 24.0, "使用头像", st.mode == desktop::BadgeMode::Account),
        (6, 132.0, "备注首字", st.mode == desktop::BadgeMode::Initial),
        (8, 240.0, "本地头像", st.mode == desktop::BadgeMode::Local),
    ] {
        let cy = 194.0;
        let cx = x + 9.0;
        st.canvas.stroke(
            [cx - 8.0, cy - 8.0, 16.0, 16.0],
            8.0,
            1.6,
            if checked { p.accent } else { p.minor },
        );
        if checked {
            st.canvas.dot(cx, cy, 4.5, p.accent);
        }
        let fg = if st.hover == hit { p.accent } else { p.ink };
        st.canvas
            .text(label, [x + 22.0, 182.0, 82.0, 24.0], F_MENU, fg);
    }

    // 左侧 6 色色盘 + 右侧「选择本地头像」按钮
    for (i, &rgb) in TONES.iter().enumerate() {
        let cx = 37.0 + i as f32 * 36.0;
        let cy = 236.0;
        if st.tone == i {
            st.canvas
                .stroke([cx - 14.5, cy - 14.5, 29.0, 29.0], 14.5, 2.0, rgb);
        }
        st.canvas.dot(cx, cy, 12.0, rgb);
    }
    st.canvas.fill(
        [246.0, 220.0, 130.0, 32.0],
        16.0,
        if st.hover == 7 { p.hover } else { p.muted },
    );
    let pic_lbl = if st.avatar_path.is_some() {
        "更换本地头像"
    } else {
        "选择本地头像"
    };
    st.canvas
        .text(pic_lbl, [246.0, 220.0, 130.0, 32.0], F_SUB_C, p.ink);

    // 当前模式状态说明
    let hint = match st.mode {
        desktop::BadgeMode::Account => {
            if st.has_account_avatar {
                "已读取该账号头像，直接显示在侧栏".to_owned()
            } else {
                "自动读取微信头像，暂不可用时显示名称首字或编号".to_owned()
            }
        }
        desktop::BadgeMode::Initial => "显示备注首字，未设置时显示编号".to_owned(),
        desktop::BadgeMode::Local => match &st.avatar_path {
            Some(path) => {
                let fname = std::path::Path::new(path)
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.clone());
                format!("已选本地图片：{fname}")
            }
            None => "尚未选择本地图片，请点击右侧「选择本地头像」".to_owned(),
        },
    };
    st.canvas
        .text(&hint, [24.0, 268.0, cw - 48.0, 20.0], F_SUB, p.minor);

    // 底部按钮行
    if st.hover == 4 {
        st.canvas.fill([24.0, 314.0, 108.0, 38.0], 19.0, p.hover);
    }
    st.canvas
        .text("恢复默认", [24.0, 314.0, 108.0, 38.0], F_BTN, p.accent);
    st.canvas.fill(
        [194.0, 314.0, 84.0, 38.0],
        19.0,
        if st.hover == 2 { p.hover } else { p.muted },
    );
    st.canvas
        .text("取消", [194.0, 314.0, 84.0, 38.0], F_BTN, p.ink);
    st.canvas.fill(
        [288.0, 314.0, 88.0, 38.0],
        19.0,
        if st.hover == 3 { p.indicator } else { p.accent },
    );
    st.canvas
        .text("保存", [288.0, 314.0, 88.0, 38.0], F_BTN, p.on_accent);
    focus_ring(st, &st.canvas, focus, p);
    st.canvas.finish(w);
}

unsafe fn reset_to_wechat(w: HWND, st: &mut EditState) {
    st.value.clear();
    st.mode = desktop::BadgeMode::Account;
    st.avatar_path = None;
    st.accepted = true;
    st.done = true;
    PostMessageW(w, WM_NULL, 0, 0);
}

unsafe fn commit_edit(w: HWND, body: &RefCell<EditState>) {
    let edit = body.borrow().edit;
    let mut buf = [0u16; 129];
    let n = GetWindowTextW(edit, buf.as_mut_ptr(), 129);
    let raw = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
    let mut st = body.borrow_mut();
    match validate_note(&st.original_note, &raw) {
        Ok(valid) => {
            st.value = valid;
            st.error = None;
            st.accepted = true;
            st.done = true;
            PostMessageW(w, WM_NULL, 0, 0);
        }
        Err(msg) => {
            st.error = Some(msg);
            drop(st);
            SetFocus(edit);
            InvalidateRect(w, null(), 0);
        }
    }
}

impl Panel for EditState {
    const CAPTION: f32 = 58.;
    const DEFAULT: i32 = INPUT;
    fn title(&self) -> String {
        format!("修改备注，{}", self.error.unwrap_or("留空显示账号编号"))
    }
    fn controls(&self) -> Vec<Control> {
        let mut controls = vec![
            Control::new(INPUT, [24., 88., 352., 44.], "账号备注"),
            Control::new(5, [24., 180., 98., 28.], "使用头像"),
            Control::new(6, [132., 180., 98., 28.], "备注首字"),
            Control::new(8, [240., 180., 120., 28.], "本地头像"),
        ];
        for (i, label) in ["绿色", "蓝色", "棕色", "紫色", "红色", "灰色"]
            .into_iter()
            .enumerate()
        {
            controls.push(Control::new(
                10 + i as i32,
                [23. + 36. * i as f32, 222., 28., 28.],
                label,
            ));
        }
        controls.extend([
            Control::new(7, [246., 220., 130., 32.], "选择本地头像"),
            Control::new(4, [24., 314., 108., 38.], "恢复默认"),
            Control::new(2, [194., 314., 84., 38.], "取消"),
            Control::new(3, [288., 314., 88., 38.], "保存"),
            Control::new(1, [352., 18., 32., 32.], "关闭"),
        ]);
        controls
    }
    fn hit(&self, x: f32, y: f32) -> i32 {
        edit_hit(x, y)
    }
    fn command(&self, code: u16) -> i32 {
        match i32::from(code) {
            IDOK => 3,
            IDCANCEL => 2,
            104 => 4,
            _ => 0,
        }
    }
    unsafe fn paint(&mut self, w: HWND, dc: HDC, hover: i32, focus: i32) {
        self.hover = hover;
        paint_edit(w, dc, self, focus);
    }
    unsafe fn extra(body: &RefCell<Self>, _: HWND, m: u32, wp: usize, _: isize) -> Option<isize> {
        if m != WM_CTLCOLOREDIT {
            return None;
        }
        let st = body.try_borrow().ok()?;
        let (dark, brush) = (st.dark, st.input_brush);
        drop(st);
        let p = palette(dark);
        SetTextColor(wp as HDC, colorref(p.ink));
        SetBkColor(wp as HDC, colorref(p.muted));
        Some(brush as isize)
    }
    unsafe fn dpi(body: &RefCell<Self>, dpi: i32) {
        let px = |n| scale(n, dpi);
        let edit = body.borrow().edit;
        let font = edit_font(dpi);
        if !font.is_null() {
            let old = std::mem::replace(&mut body.borrow_mut().font, font);
            SendMessageW(edit, WM_SETFONT, font as usize, 1);
            if !old.is_null() {
                DeleteObject(old as _);
            }
        }
        SetWindowPos(
            edit,
            null_mut(),
            px(36),
            px(99),
            px(328),
            px(22),
            SWP_NOACTIVATE | SWP_NOZORDER,
        );
    }
    unsafe fn activate(body: &RefCell<Self>, w: HWND, code: i32) {
        match code {
            1 | 2 => {
                body.borrow_mut().done = true;
                PostMessageW(w, WM_NULL, 0, 0);
            }
            3 => commit_edit(w, body),
            4 => reset_to_wechat(w, &mut body.borrow_mut()),
            5 => body.borrow_mut().mode = desktop::BadgeMode::Account,
            6 => body.borrow_mut().mode = desktop::BadgeMode::Initial,
            8 if body.borrow().avatar_path.is_some() => {
                body.borrow_mut().mode = desktop::BadgeMode::Local
            }
            7 | 8 => {
                // The OS picker pumps messages: no outstanding borrows until it returns.
                let Some(path) = desktop::pick_avatar_file(w) else {
                    return;
                };
                let valid = matches!(load_if_changed(&path, 48, None), AvatarLoad::Loaded(..));
                let mut st = body.borrow_mut();
                if !valid {
                    st.error = Some("无效头像：请用 ≤32 MiB、最长边 ≤8192 像素的图片");
                    return;
                }
                st.error = None;
                st.avatar_path = Some(path);
                st.mode = desktop::BadgeMode::Local;
            }
            10..=15 => {
                let mut st = body.borrow_mut();
                st.tone = (code - 10) as usize;
                st.mode = desktop::BadgeMode::Initial;
            }
            _ => (),
        }
    }
}

unsafe fn edit_font(dpi: i32) -> HFONT {
    CreateFontW(
        -scale(15, dpi),
        0,
        0,
        0,
        400,
        0,
        0,
        0,
        1,
        0,
        0,
        5,
        0,
        w!("Microsoft YaHei UI"),
    )
}

unsafe extern "system" fn edit_input_proc(
    w: HWND,
    m: u32,
    wp: usize,
    lp: isize,
    _: usize,
    _: usize,
) -> isize {
    let parent = GetParent(w);
    let Some(d) = Dialog::<EditState>::from_hwnd(parent) else {
        return DefSubclassProc(w, m, wp, lp);
    };
    match m {
        WM_IME_STARTCOMPOSITION | WM_IME_ENDCOMPOSITION => {
            if let Ok(mut st) = d.body.try_borrow_mut() {
                st.ime_composing = m == WM_IME_STARTCOMPOSITION;
            }
        }
        WM_SETFOCUS | WM_KILLFOCUS => {
            if m == WM_SETFOCUS {
                d.input_focus();
            }
            if let Ok(mut st) = d.body.try_borrow_mut() {
                st.edit_focused = m == WM_SETFOCUS;
            }
            InvalidateRect(parent, null(), 0);
        }
        WM_KEYDOWN | WM_CHAR if matches!(wp as u16, VK_TAB | VK_RETURN | VK_ESCAPE) => {
            let composing = d.body.try_borrow().map_or(true, |st| st.ime_composing);
            if !composing {
                if m == WM_KEYDOWN {
                    if wp as u16 == VK_TAB {
                        SendMessageW(parent, WM_KEYDOWN, wp, lp);
                    } else {
                        PostMessageW(
                            parent,
                            WM_COMMAND,
                            if wp as u16 == VK_RETURN {
                                IDOK
                            } else {
                                IDCANCEL
                            } as usize,
                            0,
                        );
                    }
                }
                return 0;
            }
        }
        _ => (),
    }
    DefSubclassProc(w, m, wp, lp)
}

pub unsafe fn show_edit_account(
    host: HWND,
    value: &str,
    tone: usize,
    mode: desktop::BadgeMode,
    has_account_avatar: bool,
    avatar_path: Option<&str>,
    dark: bool,
) -> Option<EditResult> {
    let Ok(canvas) = Canvas::new() else {
        return None;
    };
    let module = GetModuleHandleW(null());
    let cls = w!("WeDock.Rename");
    let wc = WNDCLASSW {
        hInstance: module,
        lpfnWndProc: Some(Dialog::<EditState>::proc),
        lpszClassName: cls,
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        ..Default::default()
    };
    RegisterClassW(&wc);
    let dpi = GetDpiForWindow(host).max(96) as i32;
    let px = |n| scale(n, dpi);
    let (dw, dh) = (px(400), px(376));
    let mut hr = RECT::default();
    GetWindowRect(host, &mut hr);
    let cx = (hr.left + hr.right - dw) / 2;
    let cy = (hr.top + hr.bottom - dh) / 2;
    let (x, y) = clamp_to_monitor(
        cx,
        cy,
        dw,
        dh,
        POINT {
            x: (hr.left + hr.right) / 2,
            y: (hr.top + hr.bottom) / 2,
        },
    );
    let p = palette(dark);
    let font = edit_font(dpi);
    let mut state = EditState {
        dark,
        original_note: value.to_owned(),
        value: value.to_owned(),
        tone: tone % TONES.len(),
        mode,
        has_account_avatar,
        avatar_path: avatar_path.map(str::to_owned),
        error: None,
        accepted: false,
        done: false,
        edit: null_mut(),
        font,
        input_brush: CreateSolidBrush(colorref(p.muted)),
        hover: 0,
        edit_focused: true,
        ime_composing: false,
        canvas,
    };
    let dlg = CreateWindowExW(
        0,
        cls,
        w!("修改备注"),
        WS_POPUP | WS_CLIPCHILDREN,
        x,
        y,
        dw,
        dh,
        host,
        null_mut(),
        module,
        null(),
    );
    if dlg.is_null() {
        return None;
    }
    let edit = CreateWindowExW(
        0,
        w!("EDIT"),
        wide(value).as_ptr(),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | ES_AUTOHSCROLL as u32,
        px(36),
        px(99),
        px(328),
        px(22),
        dlg,
        RENAME_EDIT_ID as _,
        module,
        null(),
    );
    state.edit = edit;
    SendMessageW(edit, WM_SETFONT, font as usize, 1);
    SendMessageW(edit, EM_SETLIMITTEXT, 128, 0);
    SendMessageW(edit, EM_SETSEL_MSG, 0, -1);
    SetWindowSubclass(edit, Some(edit_input_proc), 1, 0);
    let state = Dialog::new(state);
    state.bind(dlg);
    apply_rounded_window(dlg, dark, p);
    EnableWindow(host, 0);
    ShowWindow(dlg, SW_SHOW);
    SetForegroundWindow(dlg);
    SetFocus(edit);
    let mut msg = MSG::default();
    while state.running(|s| s.done) && IsWindow(dlg) != 0 && crate::modal_message(&mut msg) {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    EnableWindow(host, 1);
    if IsWindow(dlg) != 0 {
        SetWindowLongPtrW(dlg, GWLP_USERDATA, 0);
        DestroyWindow(dlg);
    }
    SetForegroundWindow(host);
    let mut state = state.body.into_inner();
    state.accepted.then(|| EditResult {
        note: std::mem::take(&mut state.value),
        tone: state.tone,
        mode: state.mode,
        avatar_path: state.avatar_path.take(),
    })
}

#[test]
fn note_validation_rules() {
    // When only changing an avatar, a custom note is not required.
    assert!(validate_note("", "新\n账号").is_err());
    assert!(validate_note("", "备注\0").is_err());
    assert_eq!(validate_note("", "   ").unwrap(), "");
    assert_eq!(validate_note("工作微信", "").unwrap(), "");
    assert_eq!(validate_note("", " 工作微信 ").unwrap(), "工作微信");
    // 恰好 16 UTF-16 单元允许
    assert_eq!(
        validate_note("", "一二三四五六七八九十一二三四五六").unwrap(),
        "一二三四五六七八九十一二三四五六"
    );
    // 新输入超 16 单元拒绝
    assert!(validate_note("旧名", "一二三四五六七八九十一二三四五六七").is_err());
    // 旧的长备注未改动时保留允许，不静默截断
    assert_eq!(note_initial("wedock"), "W");
    assert_eq!(note_initial("工作微信"), "工");
    assert_eq!(note_initial("  主号 "), "主");
    assert_eq!(note_initial("   "), "");
}

#[test]
fn detached_and_failed_accounts_keep_status_without_badges() {
    let mut c = crate::test_client(2);
    c.count = 3;
    for (failure, expected) in [(None, "微信 · 独立窗口"), (Some("test"), "微信 · 接入失败")]
    {
        c.failed = failure;
        let row = ItemView::from(&c);
        assert_eq!(row.status, expected);
        assert!(!row.unread);
        assert_eq!(row.count, 0);
    }
}

#[test]
fn badge_fallback_prefers_manual_note_then_nickname_then_number() {
    assert_eq!(badge_text("工作", Some("Alice"), 2), "工");
    assert_eq!(badge_text("", Some("alice"), 2), "A");
    assert_eq!(badge_text("", None, 2), "02");
    assert_eq!(badge_text(" ", Some(" "), 10), "10");
}

#[test]
fn local_avatar_size_and_corrupt_file() {
    let path = std::env::temp_dir().join(format!("wedock-{}-image.png", std::process::id()));
    let name = path.to_str().unwrap();
    std::fs::write(&path, ICON_APP_PNG).unwrap();
    unsafe {
        let data = load_circular_avatar_bgra(name, 64).unwrap();
        assert_eq!(data.len(), 64 * 64 * 4);
        assert_eq!(data[3], 0);
        assert!(data[(32 * 64 + 32) * 4 + 3] > 0);
        assert!(load_circular_avatar_bgra(name, 257).is_none());
        let AvatarLoad::Loaded(stamp, _) = load_if_changed(name, 64, None) else {
            panic!("PNG not loaded")
        };
        assert!(matches!(
            load_if_changed(name, 64, Some(stamp)),
            AvatarLoad::Unchanged
        ));
        std::fs::write(&path, b"broken").unwrap();
        assert!(matches!(
            load_if_changed(name, 64, Some(stamp)),
            AvatarLoad::Invalid
        ));
        assert!(load_circular_avatar_bgra(name, 64).is_none());
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn embedded_official_icons_decode_cleanly() {
    unsafe {
        let (w, h, bytes) = cached_app_icon().expect("app icon PNG failed to decode");
        assert!(*w >= 64 && *h >= 64, "app icon too small: {w}x{h}");
        assert_eq!(bytes.len(), (*w * *h * 4) as usize);
        let (pixels, _) = bytes.as_chunks::<4>();
        let has_transparent = pixels.iter().any(|px| px[3] == 0);
        let has_opaque = pixels.iter().any(|px| px[3] > 200);
        assert!(
            has_transparent && has_opaque,
            "app icon missing expected alpha channel"
        );

        let factory: ID2D1Factory =
            D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).unwrap();
        let vec = build_platform_vectors(&factory).expect("SVG vector build failed");
        for (name, g) in [
            ("wx_green", &vec.wx_green),
            ("wx_white", &vec.wx_white),
            ("wx_eyes_gray", &vec.wx_eyes_gray),
            ("wx_eyes_green", &vec.wx_eyes_green),
        ] {
            let b = g.GetBounds(None).unwrap();
            assert!(
                b.left >= 0.0
                    && b.top >= 0.0
                    && b.right <= 50.5
                    && b.bottom <= 50.5
                    && b.right > b.left
                    && b.bottom > b.top,
                "{name} invalid bounds: {b:?}"
            );
        }

        // 验证 Direct2D 以当前物理尺寸直接绘出头像。
        let mut canvas = Canvas::new().expect("Canvas::new failed");
        let dc = CreateCompatibleDC(null_mut());
        assert!(!dc.is_null());
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: 80,
                biHeight: -80,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut ptr = null_mut();
        let dib = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut ptr, null_mut(), 0);
        assert!(!dib.is_null() && !ptr.is_null());
        let old = SelectObject(dc, dib as _);
        let mut av = vec![0u8; 80 * 80 * 4];
        for px in av.as_chunks_mut::<4>().0 {
            px[0] = 20;
            px[1] = 220;
            px[2] = 40;
            px[3] = 255;
        }
        av[(30 * 80 + 30) * 4 + 1] = 80;
        let arc_av =
            std::sync::Arc::new(client::extract_avatar(&av, 80, 80, 0, 0, 80, 80).unwrap());
        assert!(canvas.begin(
            dc,
            RECT {
                left: 0,
                top: 0,
                right: 80,
                bottom: 80
            },
            96
        ));
        canvas.clear(0x101010);
        let bmp = canvas
            .mem_avatar_bitmap(&arc_av, 40.0)
            .expect("mem_avatar_bitmap returned None");
        canvas.dc.DrawBitmap(
            &bmp,
            Some(&D2D_RECT_F {
                left: 10.0,
                top: 10.0,
                right: 50.0,
                bottom: 50.0,
            }),
            1.0,
            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
            None,
        );
        canvas.dc.EndDraw(None, None).expect("EndDraw failed");
        GdiFlush();
        let center_px = *(ptr.cast::<u32>().add(30 * 80 + 30));
        let [b, g, r, _] = center_px.to_le_bytes();
        drop(arc_av);
        assert_eq!(
            canvas.mem_avatars.values().next().unwrap().0.strong_count(),
            0
        );
        let next = std::sync::Arc::new(client::extract_avatar(&av, 80, 80, 0, 0, 80, 80).unwrap());
        let fresh = canvas.mem_avatar_bitmap(&next, 40.0).unwrap();
        assert_ne!(fresh, bmp);
        assert_eq!(canvas.mem_avatars.len(), 1);
        SelectObject(dc, old);
        DeleteObject(dib as _);
        DeleteDC(dc);
        assert!(
            g > 200 && r < 80 && b < 80,
            "expected green avatar pixel, got RGB=({r},{g},{b})"
        );
    }
}
