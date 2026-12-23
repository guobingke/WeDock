use super::*;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use windows_sys::core::GUID;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
    RRF_RT_REG_SZ,
};
use windows_sys::Win32::UI::Shell::{Shell_NotifyIconGetRect, NOTIFYICONIDENTIFIER};

pub const PULSE: usize = 3;
pub const TRAY_INPUT: usize = 5;
pub const PULSE_STATE: u32 = WM_APP + 7;
pub const TRAY_FLASH_READY: u32 = WM_APP + 17;
const INTERVAL: u32 = 450;
const FLASH_POLL_INTERVAL: Duration = Duration::from_millis(220);

// 任务栏使用系统原生闪烁节奏，与托盘的提醒帧及数字角标相互独立。
#[derive(Default)]
struct TaskbarAttention {
    running: bool,
}

impl TaskbarAttention {
    fn transition(
        &mut self,
        host: HWND,
        pending: bool,
        visible: bool,
        foreground: bool,
    ) -> Option<FLASHWINFO> {
        let start = pending && visible && !foreground;
        if self.running == start {
            return None;
        }
        self.running = start;
        Some(FLASHWINFO {
            cbSize: size_of::<FLASHWINFO>() as u32,
            hwnd: host,
            dwFlags: if start {
                FLASHW_TRAY | FLASHW_TIMERNOFG
            } else {
                FLASHW_STOP
            },
            uCount: if start { u32::MAX } else { 0 },
            dwTimeout: 0,
        })
    }
}

pub struct Pulse {
    base: HICON,
    alert: HICON,
    running: bool,
    lit: bool,
    attention: TaskbarAttention,
}
impl Pulse {
    pub unsafe fn new() -> Self {
        let base = LoadIconW(GetModuleHandleW(null()), 101 as _);
        Self {
            base,
            // 红底白色叹号与应用图标交替；只在初始化时创建一次。
            alert: create_badge_icon("!", 32),
            running: false,
            lit: false,
            attention: TaskbarAttention::default(),
        }
    }
    pub fn icon(&self) -> HICON {
        if self.lit && !self.alert.is_null() {
            self.alert
        } else {
            self.base
        }
    }
    pub fn state_bits(&self) -> isize {
        (self.running as isize)
            | ((self.lit as isize) << 1)
            | ((self.attention.running as isize) << 2)
    }
    pub fn tick(&mut self) {
        self.lit = self.running && !self.lit;
    }
    pub unsafe fn sync_attention(&mut self, host: HWND, pending: bool) {
        if !pending && !self.attention.running {
            return;
        }
        // 最小化时仍有任务栏按钮；关闭到托盘时不显示窗口，也不创建按钮。
        let visible = pending && IsWindowVisible(host) != 0;
        // A minimized host can still own the foreground queue. Its chats
        // aren't visible, so keep requesting taskbar attention until restore.
        let foreground = visible && IsIconic(host) == 0 && {
            let active = GetForegroundWindow();
            active == host || (!active.is_null() && GetAncestor(active, GA_ROOTOWNER) == host)
        };
        if let Some(request) = self
            .attention
            .transition(host, pending, visible, foreground)
        {
            // 返回值描述调用前的窗口激活状态，不是成功标志。切勿据此重启计时器。
            FlashWindowEx(&request);
        }
    }
    pub unsafe fn sync(&mut self, w: HWND, pending: bool) {
        if pending == self.running {
            return;
        }
        self.running = pending;
        if pending {
            SetTimer(w, PULSE, INTERVAL, None);
        } else {
            KillTimer(w, PULSE);
        }
        self.tick();
    }
}
impl Drop for Pulse {
    fn drop(&mut self) {
        if !self.alert.is_null() {
            unsafe {
                DestroyIcon(self.alert);
            }
        }
    }
}

// 任务栏数字角标与托盘提醒帧共用红底白色矢量图形。
pub fn badge_label(count: u32) -> Option<String> {
    if count == 0 {
        None
    } else if count > 9 {
        Some("9+".into())
    } else {
        Some(count.to_string())
    }
}

fn arc_points(cx: f32, cy: f32, rx: f32, ry: f32, from: f32, to: f32) -> Vec<(f32, f32)> {
    let steps = ((to - from).abs() / 15.0).ceil().max(4.0) as usize;
    (0..=steps)
        .map(|i| {
            let deg = from + (to - from) * (i as f32) / (steps as f32);
            let rad = deg.to_radians();
            (cx + rx * rad.cos(), cy + ry * rad.sin())
        })
        .collect()
}

fn glyph_strokes(ch: char) -> Vec<Vec<(f32, f32)>> {
    match ch {
        '!' => vec![
            vec![(0.3, 0.12), (0.3, 0.54)],
            vec![(0.3, 0.85), (0.3, 0.85)],
        ],
        '0' => vec![arc_points(0.3, 0.5, 0.22, 0.4, 0.0, 360.0)],
        '1' => vec![vec![(0.14, 0.22), (0.34, 0.1), (0.34, 0.9)]],
        '2' => {
            let mut pts = arc_points(0.3, 0.32, 0.22, 0.22, 200.0, 400.0);
            pts.push((0.08, 0.9));
            pts.push((0.52, 0.9));
            vec![pts]
        }
        '3' => vec![
            arc_points(0.28, 0.29, 0.2, 0.19, 210.0, 450.0),
            arc_points(0.28, 0.69, 0.23, 0.21, 270.0, 510.0),
        ],
        '4' => vec![vec![(0.42, 0.9), (0.42, 0.1), (0.06, 0.66), (0.56, 0.66)]],
        '5' => {
            let mut pts = vec![(0.5, 0.1), (0.14, 0.1), (0.12, 0.46)];
            pts.extend(arc_points(0.3, 0.64, 0.22, 0.26, 235.0, 515.0));
            vec![pts]
        }
        '6' => vec![
            arc_points(0.3, 0.66, 0.22, 0.24, 0.0, 360.0),
            arc_points(0.5, 0.62, 0.42, 0.52, 180.0, 260.0),
        ],
        '7' => vec![vec![(0.06, 0.1), (0.54, 0.1), (0.22, 0.9)]],
        '8' => vec![
            arc_points(0.3, 0.29, 0.19, 0.19, 0.0, 360.0),
            arc_points(0.3, 0.69, 0.23, 0.21, 0.0, 360.0),
        ],
        '9' => vec![
            arc_points(0.3, 0.34, 0.22, 0.24, 0.0, 360.0),
            arc_points(0.1, 0.38, 0.42, 0.52, 0.0, 80.0),
        ],
        '+' => vec![
            vec![(0.3, 0.27), (0.3, 0.73)],
            vec![(0.07, 0.5), (0.53, 0.5)],
        ],
        _ => vec![],
    }
}

fn dist_to_segment(px: f32, py: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let len_sq = dx * dx + dy * dy;
    let t = if len_sq == 0.0 {
        0.0
    } else {
        (((px - a.0) * dx + (py - a.1) * dy) / len_sq).clamp(0.0, 1.0)
    };
    (px - (a.0 + t * dx)).hypot(py - (a.1 + t * dy))
}

// 渲染预乘 BGRA u32 像素（0xAARRGGBB），与 Win32 32bpp 透明图标内存布局完全一致。
pub fn render_badge_pixels(label: &str, size: i32) -> Vec<u32> {
    let s = size.max(16) as f32;
    let chars: Vec<char> = label.chars().collect();
    let glyph_h = s * match chars.as_slice() {
        ['!'] => 0.76,
        [_] => 0.56,
        _ => 0.46,
    };
    let glyph_w = glyph_h * 0.6;
    let gap = glyph_h * 0.04;
    let total_w = chars.len() as f32 * glyph_w + chars.len().saturating_sub(1) as f32 * gap;
    let left = (s - total_w) / 2.0;
    let top = (s - glyph_h) / 2.0;
    let half_stroke = glyph_h * 0.17 / 2.0;
    let mut segs: Vec<((f32, f32), (f32, f32))> = Vec::new();
    for (idx, ch) in chars.into_iter().enumerate() {
        let x0 = left + idx as f32 * (glyph_w + gap);
        for stroke in glyph_strokes(ch) {
            let pts: Vec<(f32, f32)> = stroke
                .into_iter()
                .map(|(x, y)| (x0 + x * glyph_h, top + y * glyph_h))
                .collect();
            for pair in pts.windows(2) {
                segs.push((pair[0], pair[1]));
            }
        }
    }
    let dim = size.max(16) as usize;
    let mut pixels = vec![0u32; dim * dim];
    let center = s / 2.0;
    let radius = s / 2.0 - 0.25;
    for y in 0..dim {
        for x in 0..dim {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let disc = (radius - (px - center).hypot(py - center) + 0.5).clamp(0.0, 1.0);
            if disc == 0.0 {
                continue;
            }
            let mut nearest = f32::INFINITY;
            for &(a, b) in &segs {
                nearest = nearest.min(dist_to_segment(px, py, a, b));
            }
            let ink = (half_stroke - nearest + 0.5).clamp(0.0, 1.0);
            // #FF3B30 -> #FFFFFF 按 ink 混合，再与圆盘抗锯齿 alpha 预乘。
            let r = 255.0 * disc;
            let g = (59.0 + (255.0 - 59.0) * ink) * disc;
            let b = (48.0 + (255.0 - 48.0) * ink) * disc;
            let a = (disc * 255.0).round() as u32;
            let ru = r.round() as u32;
            let gu = g.round() as u32;
            let bu = b.round() as u32;
            pixels[y * dim + x] = (a << 24) | (ru << 16) | (gu << 8) | bu;
        }
    }
    pixels
}

unsafe fn create_badge_icon(label: &str, size: i32) -> HICON {
    let dim = size.max(16);
    let dc = CreateCompatibleDC(null_mut());
    if dc.is_null() {
        return null_mut();
    }
    let dib = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as _,
            biWidth: dim,
            biHeight: -dim,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut ptr = null_mut();
    let color = CreateDIBSection(dc, &dib, DIB_RGB_COLORS, &mut ptr, null_mut(), 0);
    let mask_stride = (dim as usize).div_ceil(16) * 2;
    let mask_bits = vec![0u8; mask_stride * dim as usize];
    let mask = CreateBitmap(dim, dim, 1, 1, mask_bits.as_ptr().cast());
    let mut result = null_mut();
    if !color.is_null() && !mask.is_null() && !ptr.is_null() {
        let src = render_badge_pixels(label, dim);
        std::slice::from_raw_parts_mut(ptr.cast::<u32>(), (dim * dim) as usize)
            .copy_from_slice(&src);
        let info = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        result = CreateIconIndirect(&info);
    }
    if !color.is_null() {
        DeleteObject(color);
    }
    if !mask.is_null() {
        DeleteObject(mask);
    }
    DeleteDC(dc);
    result
}

pub struct TaskbarBadge {
    list: Option<windows::Win32::UI::Shell::ITaskbarList3>,
    cache: HashMap<(String, i32), HICON>,
    shown: u32,
    shown_size: i32,
}

impl TaskbarBadge {
    pub unsafe fn new() -> Self {
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        Self {
            list: None,
            cache: HashMap::new(),
            shown: 0,
            shown_size: 0,
        }
    }
    unsafe fn connect() -> Option<windows::Win32::UI::Shell::ITaskbarList3> {
        use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
        use windows::Win32::UI::Shell::{ITaskbarList3, TaskbarList};
        CoCreateInstance::<_, ITaskbarList3>(&TaskbarList, None, CLSCTX_INPROC_SERVER)
            .ok()
            .filter(|tb| tb.HrInit().is_ok())
    }

    pub unsafe fn sync(&mut self, host: HWND, total_unread: u32) {
        let dpi = GetDpiForWindow(host).clamp(96, 480);
        let size = GetSystemMetricsForDpi(SM_CXSMICON, dpi).max(16);
        if self.shown == total_unread && self.shown_size == size {
            return;
        }
        self.apply(host, total_unread, size);
    }

    pub unsafe fn reapply(&mut self, host: HWND, total_unread: u32) {
        let dpi = GetDpiForWindow(host).clamp(96, 480);
        let size = GetSystemMetricsForDpi(SM_CXSMICON, dpi).max(16);
        self.apply(host, total_unread, size);
    }

    unsafe fn apply(&mut self, host: HWND, total_unread: u32, size: i32) {
        // Explorer 重建或按钮未就绪时可能失败，仅缓存成功的提交。
        self.shown_size = 0;
        if self.list.is_none() {
            self.list = Self::connect();
        }
        let Some(tb) = &self.list else {
            return;
        };
        let whwnd = windows::Win32::Foundation::HWND(host);
        let icon = if let Some(label) = badge_label(total_unread) {
            let key = (label.clone(), size);
            let icon = *self
                .cache
                .entry(key.clone())
                .or_insert_with(|| create_badge_icon(&label, size));
            if icon.is_null() {
                self.cache.remove(&key);
                return;
            }
            icon
        } else {
            null_mut()
        };
        let desc = wide(&format!("{total_unread} 条未读消息"));
        if tb
            .SetOverlayIcon(
                whwnd,
                windows::Win32::UI::WindowsAndMessaging::HICON(icon),
                if icon.is_null() {
                    windows::core::PCWSTR::null()
                } else {
                    windows::core::PCWSTR(desc.as_ptr())
                },
            )
            .is_ok()
        {
            self.shown = total_unread;
            self.shown_size = size;
        } else {
            self.list = None;
        }
    }
}

impl Drop for TaskbarBadge {
    fn drop(&mut self) {
        for icon in self.cache.values().copied() {
            if !icon.is_null() {
                unsafe {
                    DestroyIcon(icon);
                }
            }
        }
    }
}

unsafe fn class(w: HWND) -> String {
    let mut name = [0u16; 128];
    let len = GetClassNameW(w, name.as_mut_ptr(), name.len() as i32);
    String::from_utf16_lossy(&name[..len as usize])
}

pub unsafe fn tray_owner(clients: &[Client], w: HWND) -> Option<usize> {
    let name = class(w);
    if !name.ends_with("TrayIconMessageWindowClass") {
        return None;
    }
    let thread = GetWindowThreadProcessId(w, null_mut());
    let mut matches = clients
        .iter()
        .enumerate()
        .filter(|(_, c)| GetWindowThreadProcessId(c.hwnd, null_mut()) == thread && c.valid());
    // 同线程还有独立窗口时，不能将公共托盘信号分配给已接入的账号。
    let (i, c) = matches.next()?;
    (c.embedded.is_some() && matches.next().is_none()).then_some(i)
}

// 解析形如 "{F915B2DC-3F33-4112-8006-438F93D7A316}" 的 Windows GUID 字符串。
pub fn parse_guid(text: &str) -> Option<GUID> {
    let s = text.trim().trim_start_matches('{').trim_end_matches('}');
    let mut parts = s.split('-');
    let p1 = parts.next()?;
    let p2 = parts.next()?;
    let p3 = parts.next()?;
    let p4 = parts.next()?;
    let p5 = parts.next()?;
    if parts.next().is_some()
        || p1.len() != 8
        || p2.len() != 4
        || p3.len() != 4
        || p4.len() != 4
        || p5.len() != 12
        || !s.is_ascii()
    {
        return None;
    }
    let data1 = u32::from_str_radix(p1, 16).ok()?;
    let data2 = u16::from_str_radix(p2, 16).ok()?;
    let data3 = u16::from_str_radix(p3, 16).ok()?;
    let tail = format!("{p4}{p5}");
    let mut data4 = [0u8; 8];
    for i in 0..8 {
        data4[i] = u8::from_str_radix(&tail[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(GUID {
        data1,
        data2,
        data3,
        data4,
    })
}

unsafe fn reg_string(parent: HKEY, subkey: *const u16, value: *const u16) -> Option<String> {
    let mut buf = [0u16; 512];
    let mut bytes = size_of_val(&buf) as u32;
    if RegGetValueW(
        parent,
        subkey,
        value,
        RRF_RT_REG_SZ,
        null_mut(),
        buf.as_mut_ptr().cast(),
        &mut bytes,
    ) != 0
    {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

// 仅在微信没有可用的 Qt 托盘窗口时，才从系统设置读取 IconGuid。
unsafe fn tray_ids() -> Vec<GUID> {
    let mut root: HKEY = null_mut();
    if RegOpenKeyExW(
        HKEY_CURRENT_USER,
        w!("Control Panel\\NotifyIconSettings"),
        0,
        KEY_READ,
        &mut root,
    ) != 0
    {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut index = 0u32;
    loop {
        let mut name = [0u16; 128];
        let mut name_len = name.len() as u32;
        if RegEnumKeyExW(
            root,
            index,
            name.as_mut_ptr(),
            &mut name_len,
            null_mut(),
            null_mut(),
            null_mut(),
            null_mut(),
        ) != 0
        {
            break;
        }
        index += 1;
        let Some(exe) = reg_string(root, name.as_ptr(), w!("ExecutablePath")) else {
            continue;
        };
        if !Kind::WeChat.matches_path(Path::new(&exe)) {
            continue;
        }
        if let Some(guid) =
            reg_string(root, name.as_ptr(), w!("IconGuid")).and_then(|s| parse_guid(&s))
        {
            if !out.iter().any(|g: &GUID| {
                g.data1 == guid.data1
                    && g.data2 == guid.data2
                    && g.data3 == guid.data3
                    && g.data4 == guid.data4
            }) {
                out.push(guid);
            }
        }
    }
    RegCloseKey(root);
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct TrayClient {
    all_attached: bool,
    number: usize,
    hwnd: usize,
    pid: u32,
}

impl TrayClient {
    unsafe fn alive(self) -> bool {
        let mut pid = 0;
        GetWindowThreadProcessId(self.hwnd as HWND, &mut pid) != 0 && pid == self.pid
    }
}

// 查询微信主窗口所在线程或进程的 Qt 托盘图标矩形（uID 路径）。
unsafe fn tray_rect_for_window(w: HWND) -> Option<RECT> {
    let mut pid = 0u32;
    let thread = GetWindowThreadProcessId(w, &mut pid);
    if thread == 0 {
        return None;
    }
    if let Some(r) = tray_rect_for_thread(thread) {
        return Some(r);
    }
    unsafe extern "system" fn visit_proc(hwnd: HWND, data: LPARAM) -> i32 {
        let (target_pid, result) = &mut *(data as *mut (u32, Option<RECT>));
        let mut wpid = 0;
        GetWindowThreadProcessId(hwnd, &mut wpid);
        if wpid != *target_pid || !class(hwnd).ends_with("TrayIconMessageWindowClass") {
            return 1;
        }
        for uid in [0u32, 1] {
            let id = NOTIFYICONIDENTIFIER {
                cbSize: size_of::<NOTIFYICONIDENTIFIER>() as _,
                hWnd: hwnd,
                uID: uid,
                ..Default::default()
            };
            let mut rect = RECT::default();
            if Shell_NotifyIconGetRect(&id, &mut rect) == 0
                && rect.right > rect.left
                && rect.bottom > rect.top
            {
                *result = Some(rect);
                return 0;
            }
        }
        1
    }
    let mut found = (pid, None);
    EnumWindows(
        Some(visit_proc),
        &mut found as *mut (u32, Option<RECT>) as _,
    );
    found.1
}

unsafe fn tray_rect_for_thread(thread: u32) -> Option<RECT> {
    unsafe extern "system" fn visit(w: HWND, data: LPARAM) -> i32 {
        if !class(w).ends_with("TrayIconMessageWindowClass") {
            return 1;
        }
        let result = &mut *(data as *mut Option<RECT>);
        for uid in [0u32, 1] {
            let id = NOTIFYICONIDENTIFIER {
                cbSize: size_of::<NOTIFYICONIDENTIFIER>() as _,
                hWnd: w,
                uID: uid,
                ..Default::default()
            };
            let mut rect = RECT::default();
            if Shell_NotifyIconGetRect(&id, &mut rect) == 0
                && rect.right > rect.left
                && rect.bottom > rect.top
            {
                *result = Some(rect);
                return 0;
            }
        }
        1
    }
    let mut found = None;
    EnumThreadWindows(thread, Some(visit), &mut found as *mut Option<RECT> as _);
    found
}

fn same_rect(a: RECT, b: RECT) -> bool {
    a.left == b.left && a.top == b.top && a.right == b.right && a.bottom == b.bottom
}

// 多个窗口可能共用通知区入口或同一图标。无法归属的矩形全都丢弃，
// 既不用于闪烁采样，也不缓存为点击目标。常见的独立图标无需额外分配。
fn retain_unique_rects(rects: &mut Vec<(usize, RECT)>) {
    let mut i = 0;
    while let Some(&(_, candidate)) = rects.get(i) {
        if rects[i + 1..].iter().any(|&(_, r)| same_rect(r, candidate)) {
            rects.retain(|&(_, r)| !same_rect(r, candidate));
        } else {
            i += 1;
        }
    }
}

// GUID 顺序与侧栏顺序无关。仅在剩余窗口与托盘位置一一对应时兜底。
fn unique_guid(unmatched: &[usize], rects: &[RECT]) -> Option<(usize, RECT)> {
    match (unmatched, rects) {
        ([number], [rect]) => Some((*number, *rect)),
        _ => None,
    }
}

unsafe fn wechat_tray_rects_snap(
    clients: &[TrayClient],
    cached_ids: &mut Option<(Instant, Vec<GUID>)>,
) -> Vec<(usize, RECT)> {
    let mut assigned = Vec::new();
    let mut unmatched = Vec::new();
    for &c in clients.iter().filter(|c| c.alive()) {
        if let Some(rect) = tray_rect_for_window(c.hwnd as HWND) {
            assigned.push((c.number, rect));
        } else {
            unmatched.push(c.number);
        }
    }
    if unmatched.len() != 1 || !clients.iter().all(|c| c.all_attached) {
        return assigned;
    }
    if cached_ids
        .as_ref()
        .is_some_and(|(at, _)| at.elapsed() >= Duration::from_secs(3))
    {
        *cached_ids = None;
    }
    let (_, guids) = cached_ids.get_or_insert_with(|| (Instant::now(), tray_ids()));
    let mut guid_rects = Vec::new();
    for &guid in guids.iter() {
        let id = NOTIFYICONIDENTIFIER {
            cbSize: size_of::<NOTIFYICONIDENTIFIER>() as _,
            hWnd: null_mut(),
            uID: 0,
            guidItem: guid,
        };
        let mut rect = RECT::default();
        if Shell_NotifyIconGetRect(&id, &mut rect) == 0
            && rect.right > rect.left
            && rect.bottom > rect.top
            && (rect.right - rect.left) <= 96
            && (rect.bottom - rect.top) <= 96
            && !assigned.iter().any(|&(_, r)| same_rect(r, rect))
        {
            guid_rects.push(rect);
        }
    }
    if let Some(pair) = unique_guid(&unmatched, &guid_rects) {
        assigned.push(pair);
    }
    assigned
}

#[cfg(test)]
unsafe fn icon_at(w: HWND, point: POINT) -> Option<RECT> {
    tray_rect_for_window(w).filter(|rect| PtInRect(rect, point) != 0)
}

unsafe fn is_taskbar_surface(point: POINT) -> bool {
    let shell = GetAncestor(WindowFromPoint(point), GA_ROOT);
    matches!(
        class(shell).as_str(),
        "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
    )
}

// Windows 11 在折叠区关闭时，会把隐藏图标的位置统一报成通知区入口。
fn overflow_slot(icon: RECT, tray: RECT, rtl: bool) -> bool {
    if rtl {
        (tray.right - icon.right).abs() <= 2
    } else {
        (icon.left - tray.left).abs() <= 2
    }
}

unsafe fn is_overflow_button(rect: RECT) -> bool {
    let point = POINT {
        x: (rect.left + rect.right) / 2,
        y: (rect.top + rect.bottom) / 2,
    };
    let window = WindowFromPoint(point);
    let root = GetAncestor(window, GA_ROOT);
    if !matches!(
        class(root).as_str(),
        "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
    ) {
        return false;
    }
    let tray = FindWindowExW(root, null_mut(), w!("TrayNotifyWnd"), null());
    if tray.is_null() {
        return false;
    }
    let mut bounds = RECT::default();
    GetWindowRect(tray, &mut bounds) != 0
        && overflow_slot(
            rect,
            bounds,
            GetWindowLongW(tray, GWL_EXSTYLE) as u32 & WS_EX_LAYOUTRTL != 0,
        )
}

fn wechat_ink(pixels: &[u32]) -> usize {
    pixels
        .iter()
        .filter(|p| {
            let [b, g, r, _] = p.to_le_bytes();
            g > 130 && g.saturating_sub(r) > 30 && g.saturating_sub(b) > 30
        })
        .count()
}

unsafe fn tray_pixels(rect: RECT) -> Option<usize> {
    let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
    if w <= 0 || h <= 0 || w > 96 || h > 96 {
        return None;
    }
    let center = POINT {
        x: (rect.left + rect.right) / 2,
        y: (rect.top + rect.bottom) / 2,
    };
    if !is_taskbar_surface(center) || is_overflow_button(rect) {
        return None;
    }
    let screen = GetDC(null_mut());
    if screen.is_null() {
        return None;
    }
    let mem = CreateCompatibleDC(screen);
    if mem.is_null() {
        ReleaseDC(null_mut(), screen);
        return None;
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as _,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut ptr = null_mut();
    let bmp = CreateDIBSection(mem, &info, DIB_RGB_COLORS, &mut ptr, null_mut(), 0);
    let mut result = None;
    if !bmp.is_null() {
        let old = SelectObject(mem, bmp);
        if BitBlt(mem, 0, 0, w, h, screen, rect.left, rect.top, SRCCOPY) != 0 {
            GdiFlush();
            let pixels = std::slice::from_raw_parts(ptr.cast::<u32>(), (w * h) as usize);
            result = Some(wechat_ink(pixels));
        }
        SelectObject(mem, old);
        DeleteObject(bmp);
    }
    DeleteDC(mem);
    ReleaseDC(null_mut(), screen);
    result
}

#[derive(Default)]
struct FlashState {
    number: usize,
    peak_ink: usize,
    last_visible: Option<Instant>,
    last_blank: Option<Instant>,
    ack_until: Option<Instant>,
    flashing: bool,
}

impl FlashState {
    // 闪烁需要同时见过图标与空白；较早的证据先过期。
    fn expires_at(&self) -> Option<Instant> {
        Some(self.last_visible?.min(self.last_blank?) + Duration::from_millis(3200))
    }

    fn feed(&mut self, ink: usize, now: Instant) -> Option<bool> {
        if ink >= 16 {
            self.peak_ink = self.peak_ink.max(ink);
        }
        let is_visible = ink >= (self.peak_ink / 2).max(16);
        let is_blank = (self.peak_ink >= 20
            && ink * 4 <= self.peak_ink
            && self.peak_ink.saturating_sub(ink) >= 20)
            || (self.peak_ink < 20 && ink <= 2);
        if is_visible {
            self.last_visible = Some(now);
        }
        if self.ack_until.is_some_and(|until| now < until) {
            return None;
        }
        if is_blank {
            self.last_blank = Some(now);
        }
        let active = self.expires_at().is_some_and(|until| now <= until);
        if self.flashing != active {
            self.flashing = active;
            Some(active)
        } else {
            None
        }
    }
    fn acknowledge(&mut self, now: Instant) {
        self.flashing = false;
        self.last_blank = None;
        self.ack_until = Some(now + Duration::from_millis(1200));
    }
}

#[derive(Default)]
struct TrayFlashShared {
    clients: Vec<TrayClient>,
    states: Vec<FlashState>,
    rects: Vec<(usize, RECT)>,
    updates: Vec<(usize, bool)>,
    empty_polls: u8,
    refresh_ids: bool,
    stop: bool,
}

impl TrayFlashShared {
    fn expire_signals(&mut self, now: Instant) {
        for state in &mut self.states {
            if state.flashing && state.expires_at().is_none_or(|until| now > until) {
                state.flashing = false;
                self.updates.push((state.number, false));
            }
        }
    }

    fn next_poll(&self, now: Instant) -> Duration {
        // 图标消失后保持空轮询退避，但不让退避延长尚在闪烁的旧信号。
        self.states
            .iter()
            .filter(|s| s.flashing)
            .filter_map(FlashState::expires_at)
            .min()
            .map_or(self.poll_interval(), |until| {
                self.poll_interval().min(
                    until
                        .saturating_duration_since(now)
                        .max(Duration::from_millis(1)),
                )
            })
    }

    fn refresh(&mut self) {
        self.refresh_ids = true;
        self.empty_polls = 0;
    }

    // 按有效矩形而非像素样本退避，光标悬停或图标闪灭时保持正常采样。
    fn update_rects(&mut self, rects: Vec<(usize, RECT)>) -> bool {
        let changed = self.rects.is_empty() != rects.is_empty();
        self.empty_polls = if rects.is_empty() {
            self.empty_polls.saturating_add(1)
        } else {
            0
        };
        self.rects = rects;
        changed
    }

    fn poll_interval(&self) -> Duration {
        // 第一次未命中仍按 220 ms 重试，后续倍增，最长 1760 ms。
        FLASH_POLL_INTERVAL * (1 << self.empty_polls.saturating_sub(1).min(3))
    }

    fn sync_clients(&mut self, clients: Vec<TrayClient>) -> bool {
        if self.clients == clients {
            return false;
        }
        // 编号可以复用。新窗口不得继承旧窗口的闪烁状态、点击区域或未处理的消息。
        let unchanged = |number| {
            self.clients
                .iter()
                .any(|old| old.number == number && clients.contains(old))
        };
        self.states.retain(|s| unchanged(s.number));
        self.rects.retain(|&(n, _)| unchanged(n));
        self.updates.retain(|&(n, _)| unchanged(n));
        self.clients = clients;
        self.refresh();
        true
    }
}

pub struct TrayFlash {
    owner: usize,
    shared: Arc<(Mutex<TrayFlashShared>, Condvar)>,
}

impl Default for TrayFlash {
    fn default() -> Self {
        Self {
            owner: 0,
            shared: Arc::new((Mutex::new(TrayFlashShared::default()), Condvar::new())),
        }
    }
}

impl Drop for TrayFlash {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.shared;
        if let Ok(mut st) = lock.lock() {
            st.stop = true;
            cvar.notify_one();
        }
    }
}

impl TrayFlash {
    pub fn start(host: HWND) -> Self {
        let owner = host as usize;
        let shared = Arc::new((Mutex::new(TrayFlashShared::default()), Condvar::new()));
        let bg = Arc::clone(&shared);
        std::thread::spawn(move || unsafe {
            let mut cached_ids = None;
            let (lock, cvar) = &*bg;
            loop {
                let (clients, need_refresh) = {
                    let Ok(mut st) = lock.lock() else {
                        break;
                    };
                    while !st.stop && st.clients.is_empty() {
                        st = match cvar.wait(st) {
                            Ok(g) => g,
                            Err(_) => return,
                        };
                    }
                    if st.stop {
                        break;
                    }
                    let refresh = std::mem::take(&mut st.refresh_ids);
                    (st.clients.clone(), refresh)
                };

                if need_refresh {
                    cached_ids = None;
                }
                let sampled = if !badge::PAUSED.load(Ordering::Relaxed) {
                    let mut rects = wechat_tray_rects_snap(&clients, &mut cached_ids);
                    retain_unique_rects(&mut rects);
                    let mut cursor = POINT::default();
                    let has_cursor = !rects.is_empty() && GetCursorPos(&mut cursor) != 0;
                    let mut samples = Vec::with_capacity(rects.len());
                    for &(number, rect) in &rects {
                        // 鼠标停在图标上时系统提示或悬停底色可能遮挡，跳过本帧采样避免误判。
                        if has_cursor && PtInRect(&rect, cursor) != 0 {
                            continue;
                        }
                        if let Some(ink) = tray_pixels(rect) {
                            samples.push((number, ink));
                        }
                    }

                    Some((rects, samples))
                } else {
                    None
                };
                let now = Instant::now();
                let notify = {
                    let Ok(mut guard) = lock.lock() else {
                        break;
                    };
                    let st = &mut *guard;
                    if st.stop {
                        break;
                    }
                    if st.clients != clients || st.refresh_ids {
                        continue;
                    }
                    let before = st.updates.len();
                    let mut targets_changed = false;
                    if let Some((rects, samples)) = sampled {
                        for (number, ink) in samples {
                            let entry = if let Some(pos) =
                                st.states.iter().position(|s| s.number == number)
                            {
                                &mut st.states[pos]
                            } else {
                                st.states.push(FlashState {
                                    number,
                                    ..Default::default()
                                });
                                st.states.last_mut().unwrap()
                            };
                            if let Some(active) = entry.feed(ink, now) {
                                st.updates.push((number, active));
                            }
                        }
                        targets_changed = st.update_rects(rects);
                    }
                    // 先接收本轮有效的像素，避免边界上先熄灭再重亮。
                    st.expire_signals(now);
                    targets_changed || st.updates.len() > before
                };
                if notify {
                    PostMessageW(owner as HWND, TRAY_FLASH_READY, 0, 0);
                }

                let Ok(st) = lock.lock() else {
                    break;
                };
                if st.stop {
                    break;
                }
                if st.refresh_ids {
                    continue;
                }
                let interval = st.next_poll(Instant::now());
                let _ = cvar.wait_timeout(st, interval);
            }
        });
        Self { owner, shared }
    }

    pub fn has_targets(&self) -> bool {
        self.shared.0.lock().is_ok_and(|st| !st.rects.is_empty())
    }

    fn notify_last_target_removed(&self, had_targets: bool, st: &TrayFlashShared) {
        if had_targets && st.rects.is_empty() && self.owner != 0 {
            unsafe { PostMessageW(self.owner as HWND, TRAY_FLASH_READY, 0, 0) };
        }
    }

    pub fn acknowledge(&mut self, number: usize) {
        let now = Instant::now();
        if let Ok(mut st) = self.shared.0.lock() {
            if let Some(entry) = st.states.iter_mut().find(|s| s.number == number) {
                entry.acknowledge(now);
            }
            st.updates.retain(|&(n, _)| n != number);
        }
    }

    pub fn forget(&mut self, number: usize) {
        if let Ok(mut st) = self.shared.0.lock() {
            let had_targets = !st.rects.is_empty();
            st.states.retain(|s| s.number != number);
            st.rects.retain(|&(n, _)| n != number);
            st.updates.retain(|&(n, _)| n != number);
            self.notify_last_target_removed(had_targets, &st);
        }
    }

    pub fn refresh_ids(&mut self) {
        let (lock, cvar) = &*self.shared;
        if let Ok(mut st) = lock.lock() {
            st.refresh();
            cvar.notify_one();
        }
    }

    pub fn sync_clients(&mut self, clients: &[Client]) {
        let all_attached = clients.iter().all(|c| c.embedded.is_some());
        let snap: Vec<TrayClient> = clients
            .iter()
            .filter(|c| c.embedded.is_some())
            .map(|c| TrayClient {
                all_attached,
                number: c.number,
                hwnd: c.hwnd as usize,
                pid: c.pid,
            })
            .collect();
        let (lock, cvar) = &*self.shared;
        if let Ok(mut st) = lock.lock() {
            let had_targets = !st.rects.is_empty();
            if st.sync_clients(snap) {
                self.notify_last_target_removed(had_targets, &st);
                cvar.notify_one();
            }
        }
    }

    pub fn take_updates(&mut self) -> Vec<(usize, bool)> {
        if let Ok(mut st) = self.shared.0.lock() {
            std::mem::take(&mut st.updates)
        } else {
            Vec::new()
        }
    }

    fn hit_test(&self, point: POINT) -> Option<(usize, RECT)> {
        let st = self.shared.0.lock().ok()?;
        let mut hits = st
            .rects
            .iter()
            .filter(|(_, rect)| unsafe { PtInRect(rect, point) != 0 });
        let hit = *hits.next()?;
        hits.next().is_none().then_some(hit)
    }
}

#[derive(Default)]
pub struct NativeClick {
    down: bool,
    target: Option<(usize, RECT)>,
}
impl NativeClick {
    pub fn forget(&mut self, number: usize) {
        if self.target.is_some_and(|(n, _)| n == number) {
            self.target = None;
        }
    }
    // 只在按下时命中后台维护的唯一矩形后才查询 Shell，空闲时无需查询光标或窗口。
    pub unsafe fn poll(&mut self, clients: &[Client], tray: &TrayFlash) -> Option<usize> {
        let down = primary_mouse_down();
        if self.down == down {
            return None;
        }
        self.down = down;
        if !down && self.target.is_none() {
            return None;
        }
        let mut point = POINT::default();
        if GetCursorPos(&mut point) == 0 {
            self.target = None;
            return None;
        }
        if down {
            self.target = None;
            let hit = tray.hit_test(point)?;
            let shell = GetAncestor(WindowFromPoint(point), GA_ROOT);
            if matches!(
                class(shell).as_str(),
                "Shell_TrayWnd"
                    | "Shell_SecondaryTrayWnd"
                    | "NotifyIconOverflowWindow"
                    | "TopLevelWindowForOverflowXamlIsland"
            ) && !is_overflow_button(hit.1)
            {
                self.target = Some(hit);
            }
            return None;
        }
        let (number, rect) = self.target.take()?;
        if PtInRect(&rect, point) == 0 || is_overflow_button(rect) {
            return None;
        }
        clients
            .iter()
            .position(|c| c.number == number && c.embedded.is_some() && c.valid())
    }
}

#[test]
fn hidden_icons_share_the_overflow_button() {
    let tray = RECT {
        left: 2134,
        top: 1392,
        right: 2560,
        bottom: 1440,
    };
    let arrow = RECT {
        right: 2166,
        ..tray
    };
    let icon = RECT {
        left: 2230,
        right: 2262,
        ..tray
    };
    assert!(overflow_slot(arrow, tray, false));
    assert!(!overflow_slot(icon, tray, false));
    assert!(overflow_slot(RECT { left: 2528, ..tray }, tray, true));
    assert!(!overflow_slot(icon, tray, true));
}

#[test]
fn alert_frame_is_a_legible_red_exclamation_at_tray_sizes() {
    for side in [16usize, 20, 24, 32, 48] {
        let pixels = render_badge_pixels("!", side as i32);
        let red = pixels.iter().filter(|&&p| p == 0xffff3b30).count();
        assert!(red >= side * side / 2, "insufficient red at {side}px");
        let mut bands = 0;
        let mut previous = false;
        for row in pixels.chunks_exact(side) {
            let [b, g, r, a] = row[side / 2].to_le_bytes();
            let white = a == 255 && r > 200 && g > 200 && b > 200;
            if white && !previous {
                bands += 1;
            }
            previous = white;
        }
        assert_eq!(bands, 2, "missing stem or dot at {side}px");
    }
}

#[test]
fn tray_pulse_alternates_base_and_visible_alert_icons() {
    unsafe {
        let mut pulse = Pulse::new();
        pulse.base = LoadIconW(null_mut(), IDI_APPLICATION);
        let base = pulse.icon();
        pulse.running = true;
        pulse.tick();
        let alert = pulse.icon();
        assert!(!alert.is_null() && alert != base);
        assert_eq!(pulse.state_bits(), 3);
        let dc = CreateCompatibleDC(null_mut());
        let dib = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as _,
                biWidth: 32,
                biHeight: -32,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut ptr = null_mut();
        let surf = CreateDIBSection(dc, &dib, DIB_RGB_COLORS, &mut ptr, null_mut(), 0);
        let old = SelectObject(dc, surf);
        let pixels = std::slice::from_raw_parts_mut(ptr.cast::<u32>(), 32 * 32);
        pixels.fill(0xff10aa50);
        assert_ne!(DrawIconEx(dc, 0, 0, alert, 32, 32, 0, null_mut(), 3), 0);
        GdiFlush();
        let red = pixels.iter().filter(|&&p| p & 0xffffff == 0xff3b30).count();
        let white = pixels.iter().filter(|&&p| p & 0xffffff == 0xffffff).count();
        SelectObject(dc, old);
        DeleteObject(surf);
        DeleteDC(dc);
        assert!(red > 512 && white > 24);
        pulse.tick();
        assert_eq!(pulse.icon(), base);
        assert_eq!(pulse.state_bits(), 1);
        pulse.tick();
        assert_eq!(pulse.icon(), alert);
        pulse.running = false;
        pulse.tick();
        assert_eq!(pulse.icon(), base);
        assert_eq!(pulse.state_bits(), 0);
    }
}

#[test]
fn duplicate_tray_rectangles_are_not_sampled_for_any_account() {
    let shared = RECT {
        left: 10,
        right: 30,
        top: 0,
        bottom: 20,
    };
    let unique = RECT {
        left: 30,
        right: 50,
        ..shared
    };
    let mut rects = vec![(2, shared), (4, unique), (6, shared), (8, shared)];
    retain_unique_rects(&mut rects);
    assert_eq!(rects.len(), 1);
    assert_eq!(rects[0].0, 4);
    rects.push((5, unique));
    retain_unique_rects(&mut rects);
    assert!(rects.is_empty());
}

#[test]
fn badge_icon_rendering_and_overlay_api() {
    assert_eq!(badge_label(0), None);
    assert_eq!(badge_label(1).as_deref(), Some("1"));
    assert_eq!(badge_label(9).as_deref(), Some("9"));
    assert_eq!(badge_label(10).as_deref(), Some("9+"));
    assert_eq!(badge_label(99).as_deref(), Some("9+"));
    unsafe {
        for label in ["1", "5", "9+"] {
            let icon = create_badge_icon(label, 32);
            assert!(!icon.is_null());
            let dc = CreateCompatibleDC(null_mut());
            let dib = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as _,
                    biWidth: 32,
                    biHeight: -32,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut ptr = null_mut();
            let surf = CreateDIBSection(dc, &dib, DIB_RGB_COLORS, &mut ptr, null_mut(), 0);
            let old = SelectObject(dc, surf);
            let pixels = std::slice::from_raw_parts_mut(ptr.cast::<u32>(), 32 * 32);
            pixels.fill(0xff102030);
            assert_ne!(DrawIconEx(dc, 0, 0, icon, 32, 32, 0, null_mut(), 3), 0);
            // 四个角保持透明底色，中间存在红色圆盘与白色数字像素。
            assert_eq!(pixels[0] & 0xffffff, 0x102030);
            assert_eq!(pixels[31] & 0xffffff, 0x102030);
            let mut red = 0usize;
            let mut white = 0usize;
            for &p in pixels.iter() {
                let [b, g, r, _] = p.to_le_bytes();
                if r > 220 && g < 90 && b < 80 {
                    red += 1;
                }
                if r > 235 && g > 235 && b > 235 {
                    white += 1;
                }
            }
            assert!(red > 300, "badge '{label}' missing red disc ({red})");
            assert!(white > 30, "badge '{label}' missing white glyph ({white})");
            SelectObject(dc, old);
            DeleteObject(surf);
            DeleteDC(dc);
            DestroyIcon(icon);
        }
        // 验证 ITaskbarList3 COM 初始化与安全设置/清除。
        let w = CreateWindowExW(
            0,
            w!("STATIC"),
            null(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        assert!(!w.is_null());
        let mut tb = TaskbarBadge::new();
        tb.sync(w, 3);
        assert_eq!(tb.shown, 3, "Windows did not accept the overlay");
        tb.sync(w, 12);
        assert_eq!(tb.shown, 12);
        tb.sync(w, 0);
        assert_eq!(tb.shown, 0);
        DestroyWindow(w);
    }
}

#[test]
fn guid_parser_handles_notify_icon_settings_format() {
    let g = parse_guid("{F915B2DC-3F33-4112-8006-438F93D7A316}").unwrap();
    assert_eq!(g.data1, 0xF915_B2DC);
    assert_eq!(g.data2, 0x3F33);
    assert_eq!(g.data3, 0x4112);
    assert_eq!(g.data4, [0x80, 0x06, 0x43, 0x8F, 0x93, 0xD7, 0xA3, 0x16]);
    assert!(parse_guid("not-a-guid").is_none());
    assert!(parse_guid("F915B2DC-3F33-4112-中6-438F93D7A316").is_none());
    assert!(parse_guid("F915B2DC-3F33-4112-8006-中F93D7A316").is_none());
}

#[test]
fn taskbar_attention_follows_focus_without_restarting_on_each_tick() {
    let host = std::ptr::dangling_mut();
    let mut attention = TaskbarAttention::default();
    assert!(attention.transition(host, false, true, false).is_none());
    assert!(attention.transition(host, true, true, true).is_none());
    let start = attention.transition(host, true, true, false).unwrap();
    assert_eq!(start.hwnd, host);
    assert_eq!(start.cbSize, size_of::<FLASHWINFO>() as u32);
    assert_eq!(start.dwFlags, FLASHW_TRAY | FLASHW_TIMERNOFG);
    assert_eq!(start.dwFlags & FLASHW_CAPTION, 0);
    assert_eq!(start.dwTimeout, 0);
    assert!(start.uCount > 0);
    for _ in 0..100 {
        assert!(attention.transition(host, true, true, false).is_none());
    }
    let stop = attention.transition(host, true, true, true).unwrap();
    assert_eq!(stop.dwFlags, FLASHW_STOP);
    assert_eq!(stop.uCount, 0);
    assert!(attention.transition(host, true, true, true).is_none());
    assert!(attention.transition(host, true, true, false).is_some());
    let cleared = attention.transition(host, false, true, false).unwrap();
    assert_eq!(cleared.dwFlags, FLASHW_STOP);
    assert!(attention.transition(host, false, true, false).is_none());
}

#[test]
fn taskbar_attention_stops_while_hidden_and_resumes_if_still_pending() {
    let host = std::ptr::dangling_mut();
    let mut attention = TaskbarAttention::default();
    assert!(attention.transition(host, true, false, false).is_none());
    assert!(attention.transition(host, true, true, false).is_some());
    let hidden = attention.transition(host, true, false, false).unwrap();
    assert_eq!(hidden.dwFlags, FLASHW_STOP);
    assert!(attention.transition(host, true, false, false).is_none());
    assert!(attention.transition(host, true, true, false).is_some());
}

#[test]
fn tray_empty_rects_back_off_until_a_match_or_refresh() {
    let mut st = TrayFlashShared::default();
    assert_eq!(st.poll_interval(), FLASH_POLL_INTERVAL);
    for ms in [220, 440, 880, 1760, 1760] {
        st.update_rects(vec![]);
        assert_eq!(st.poll_interval(), Duration::from_millis(ms));
    }
    st.update_rects(vec![(1, RECT::default())]);
    assert_eq!(st.poll_interval(), FLASH_POLL_INTERVAL);
    for _ in 0..300 {
        st.update_rects(vec![]);
    }
    assert_eq!(st.poll_interval(), Duration::from_millis(1760));
    st.refresh();
    assert!(st.refresh_ids);
    assert_eq!(st.poll_interval(), FLASH_POLL_INTERVAL);
    st.update_rects(vec![]);
    st.update_rects(vec![]);
    assert!(st.sync_clients(vec![TrayClient {
        all_attached: true,
        number: 1,
        hwnd: 10,
        pid: 100,
    }]));
    assert_eq!(st.poll_interval(), FLASH_POLL_INTERVAL);
}

#[test]
fn guid_fallback_does_not_guess_from_sidebar_order() {
    let rect = RECT::default();
    assert_eq!(unique_guid(&[2], &[rect]).unwrap().0, 2);
    assert!(unique_guid(&[1, 2], &[rect]).is_none());
    assert!(unique_guid(&[2, 1], &[rect, rect]).is_none());
    assert!(unique_guid(&[1], &[rect, rect]).is_none());
}

#[test]
fn tray_input_tracks_only_transitions_between_empty_and_visible() {
    let tray = TrayFlash::default();
    let update = |numbers: &[usize]| {
        let rects = numbers.iter().map(|&n| (n, RECT::default())).collect();
        tray.shared.0.lock().unwrap().update_rects(rects)
    };
    assert!(!tray.has_targets());
    assert!(!update(&[]));
    assert!(update(&[1]));
    assert!(tray.has_targets());
    assert!(!update(&[1, 2]));
    assert!(!update(&[2]));
    assert!(update(&[]));
    assert!(!tray.has_targets());
}

#[test]
fn tray_click_requires_a_unique_cached_icon() {
    let tray = TrayFlash::default();
    let rect = RECT {
        left: 40,
        top: 100,
        right: 60,
        bottom: 120,
    };
    let point = POINT { x: 50, y: 110 };
    assert!(tray.hit_test(point).is_none());
    tray.shared.0.lock().unwrap().rects.push((3, rect));
    assert_eq!(tray.hit_test(point).unwrap().0, 3);
    assert!(tray.hit_test(POINT { x: 60, y: 110 }).is_none());
    tray.shared.0.lock().unwrap().rects.push((7, rect));
    assert!(tray.hit_test(point).is_none());
}

#[test]
fn unchanged_snapshots_do_not_wake_the_worker_or_reset_flash_state() {
    let mut state = TrayFlashShared::default();
    let client = TrayClient {
        all_attached: true,
        number: 2,
        hwnd: 10,
        pid: 100,
    };
    assert!(state.sync_clients(vec![client]));
    state.states.push(FlashState {
        number: 2,
        ..Default::default()
    });
    state.rects.push((2, RECT::default()));
    state.updates.push((2, true));
    assert!(!state.sync_clients(vec![client]));
    assert_eq!(state.updates, [(2, true)]);
    let other = TrayClient { pid: 101, ..client };
    assert!(state.sync_clients(vec![other]));
    assert!(state.states.is_empty() && state.rects.is_empty() && state.updates.is_empty());
    assert!(state.sync_clients(vec![]));
    assert!(!state.sync_clients(vec![]));
}

#[test]
fn wechat_tray_contrast_and_blink() {
    for bg in [0x222324, 0xf4f3f5] {
        let mut pixels = vec![bg; 400];
        let blank = wechat_ink(&pixels);
        assert_eq!(blank, 0);
        for row in 3..17 {
            pixels[row * 20 + 4..row * 20 + 16].fill(0x07c160);
        }
        let icon = wechat_ink(&pixels);
        assert_eq!(icon, 168);
        let mut state = FlashState::default();
        let t = Instant::now();
        assert_eq!(state.feed(icon, t), None);
        assert_eq!(state.feed(icon, t + Duration::from_secs(1)), None);
        assert_eq!(
            state.feed(blank, t + Duration::from_millis(1250)),
            Some(true)
        );
        assert_eq!(state.feed(icon, t + Duration::from_millis(1500)), None);
        assert_eq!(state.feed(icon, t + Duration::from_secs(5)), Some(false));
    }
}

#[test]
fn tray_flash_without_new_pixels_expires_once_per_client() {
    let now = Instant::now();
    let mut shared = TrayFlashShared::default();
    for (number, offset) in [(4, 0), (7, 500)] {
        let mut state = FlashState {
            number,
            ..Default::default()
        };
        let t = now + Duration::from_millis(offset);
        assert_eq!(state.feed(180, t), None);
        assert_eq!(state.feed(0, t + Duration::from_millis(200)), Some(true));
        shared.states.push(state);
    }
    // Both icons disappear; no further pixel samples are available.
    for _ in 0..5 {
        shared.update_rects(Vec::new());
    }
    assert_eq!(
        shared.next_poll(now + Duration::from_secs(3)),
        Duration::from_millis(200)
    );
    shared.expire_signals(now + Duration::from_millis(3200));
    assert!(shared.updates.is_empty());
    shared.expire_signals(now + Duration::from_millis(3201));
    assert_eq!(shared.updates, [(4, false)]);
    assert!(shared.states[1].flashing);
    shared.expire_signals(now + Duration::from_secs(4));
    shared.expire_signals(now + Duration::from_secs(6));
    assert_eq!(shared.updates, [(4, false), (7, false)]);
    assert_eq!(
        shared.next_poll(now + Duration::from_secs(6)),
        Duration::from_millis(1760)
    );
    let t = now + Duration::from_secs(7);
    assert_eq!(shared.states[0].feed(180, t), None);
    assert_eq!(
        shared.states[0].feed(0, t + Duration::from_millis(220)),
        Some(true)
    );
}

#[test]
fn tray_flash_clock_does_not_cancel_fresh_or_acknowledged_signals() {
    let t = Instant::now();
    let mut shared = TrayFlashShared::default();
    let mut state = FlashState {
        number: 3,
        ..Default::default()
    };
    assert_eq!(state.feed(170, t), None);
    assert_eq!(state.feed(0, t + Duration::from_millis(220)), Some(true));
    assert_eq!(state.feed(170, t + Duration::from_millis(3201)), None);
    shared.states.push(state);
    shared.expire_signals(t + Duration::from_millis(3201));
    assert!(shared.states[0].flashing);
    shared.states[0].acknowledge(t + Duration::from_millis(3400));
    shared.expire_signals(t + Duration::from_secs(9));
    assert!(shared.updates.is_empty());
}

#[test]
fn tray_flash_peak_and_retrigger() {
    let t0 = Instant::now();
    let mut s = FlashState::default();
    assert_eq!(s.feed(180, t0), None);
    assert_eq!(s.feed(175, t0 + Duration::from_millis(150)), None);
    assert_eq!(s.feed(12, t0 + Duration::from_millis(300)), Some(true));
    s.acknowledge(t0 + Duration::from_millis(400));
    assert_eq!(s.feed(10, t0 + Duration::from_millis(800)), None);
    let t2 = t0 + Duration::from_millis(1800);
    assert_eq!(s.feed(180, t2), None);
    assert_eq!(s.feed(8, t2 + Duration::from_millis(150)), Some(true));
    assert_eq!(s.feed(180, t2 + Duration::from_millis(3500)), Some(false));
}

#[test]
fn qt_tray_rectangle() {
    use windows_sys::Win32::UI::Shell::*;
    unsafe {
        let class = w!("WeDockTestTrayIconMessageWindowClass");
        let module = GetModuleHandleW(null());
        let wc = WNDCLASSW {
            lpfnWndProc: Some(DefWindowProcW),
            hInstance: module,
            lpszClassName: class,
            ..Default::default()
        };
        assert_ne!(RegisterClassW(&wc), 0);
        let owner = CreateWindowExW(
            0,
            class,
            null(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            null_mut(),
            null_mut(),
            module,
            null(),
        );
        assert!(!owner.is_null());
        let data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as _,
            hWnd: owner,
            uID: 0,
            uFlags: NIF_ICON,
            hIcon: LoadIconW(module, 101 as _),
            ..Default::default()
        };
        assert_ne!(Shell_NotifyIconW(NIM_ADD, &data), 0);
        let id = NOTIFYICONIDENTIFIER {
            cbSize: size_of::<NOTIFYICONIDENTIFIER>() as _,
            hWnd: owner,
            uID: 0,
            ..Default::default()
        };
        let mut rect = RECT::default();
        let status = Shell_NotifyIconGetRect(&id, &mut rect);
        let inside = icon_at(
            owner,
            POINT {
                x: (rect.left + rect.right) / 2,
                y: (rect.top + rect.bottom) / 2,
            },
        );
        let outside = icon_at(
            owner,
            POINT {
                x: rect.right + 2,
                y: rect.bottom + 2,
            },
        );
        Shell_NotifyIconW(NIM_DELETE, &data);
        DestroyWindow(owner);
        UnregisterClassW(class, module);
        assert!(outside.is_none());
        assert_eq!(inside.is_some(), status == 0);
        println!(
            "Qt tray rectangle visible={}, matched={}",
            status == 0,
            inside.is_some()
        );
    }
}
