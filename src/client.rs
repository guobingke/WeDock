use super::*;
pub(crate) mod emergency;
mod events;
pub(crate) use events::EventHooks;
mod nav;
pub(crate) use nav::TabCache;
mod rail;
use std::cell::Cell;
use std::ffi::OsString;
use std::mem::ManuallyDrop;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};

static NEXT_CLIENT_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);
static FOCUS_CANCEL_GEN: AtomicU64 = AtomicU64::new(0);
static PANE_DARK: AtomicBool = AtomicBool::new(false);
static PANE_MODAL_OPEN: AtomicBool = AtomicBool::new(false);
static PANE_CLIENT_DRAG: AtomicBool = AtomicBool::new(false);
#[derive(Clone, Copy)]
struct SynthClick {
    pane: usize,
    x: i32,
    y: i32,
    cancel_gen: u64,
    expire_ms: u64,
}

static SYNTH_CLICK: Mutex<Option<SynthClick>> = Mutex::new(None);
const SYNTH_CLICK_TTL_MS: u64 = 80;

unsafe fn primary_mouse_down() -> bool {
    let button = if GetSystemMetrics(SM_SWAPBUTTON) != 0 {
        VK_RBUTTON
    } else {
        VK_LBUTTON
    };
    GetAsyncKeyState(button as i32) < 0
}

fn record_synth_click_at(pane: usize, x: i32, y: i32, cancel_gen: u64, now_ms: u64) {
    if let Ok(mut slot) = SYNTH_CLICK.lock() {
        *slot = Some(SynthClick {
            pane,
            x,
            y,
            cancel_gen,
            expire_ms: now_ms.saturating_add(SYNTH_CLICK_TTL_MS),
        });
    }
}

fn clear_synth_click(pane: usize, x: i32, y: i32, cancel_gen: u64) {
    if let Ok(mut slot) = SYNTH_CLICK.lock() {
        if slot
            .is_some_and(|s| s.pane == pane && s.x == x && s.y == y && s.cancel_gen == cancel_gen)
        {
            *slot = None;
        }
    }
}

fn take_matching_synth_click_at(
    pane: usize,
    x: i32,
    y: i32,
    now_ms: u64,
    cur_cancel_gen: u64,
    physical_primary_down: bool,
) -> bool {
    let Ok(mut slot) = SYNTH_CLICK.lock() else {
        return false;
    };
    let Some(s) = *slot else {
        return false;
    };
    if now_ms > s.expire_ms || s.cancel_gen != cur_cancel_gen {
        *slot = None;
        return false;
    }
    if physical_primary_down {
        return false;
    }
    if s.pane == pane && (x - s.x).abs() <= 2 && (y - s.y).abs() <= 2 {
        *slot = None;
        return true;
    }
    false
}

pub fn set_pane_modal_open(open: bool) {
    PANE_MODAL_OPEN.store(open, Ordering::Relaxed);
}

pub fn set_pane_client_drag(dragging: bool) {
    PANE_CLIENT_DRAG.store(dragging, Ordering::Relaxed);
}

fn should_focus_on_pane_click(
    modal_open: bool,
    client_drag: bool,
    cur_equals_child: bool,
    cur_is_descendant: bool,
) -> bool {
    !modal_open && !client_drag && !cur_equals_child && !cur_is_descendant
}

pub fn cancel_focus_unread() -> u64 {
    FOCUS_CANCEL_GEN.fetch_add(1, Ordering::SeqCst) + 1
}

fn focus_gen_active(expected: u64) -> bool {
    FOCUS_CANCEL_GEN.load(Ordering::SeqCst) == expected
}

fn sleep_until_cancel(total_ms: u64, cancel_gen: u64) -> bool {
    let mut left = total_ms;
    while left > 0 {
        if !focus_gen_active(cancel_gen) {
            return false;
        }
        let step = left.min(20);
        std::thread::sleep(Duration::from_millis(step));
        left -= step;
    }
    focus_gen_active(cancel_gen)
}

pub fn set_pane_theme(dark: bool) {
    PANE_DARK.store(dark, Ordering::Relaxed);
}

unsafe extern "system" fn pane_proc(w: HWND, m: u32, wp: usize, lp: isize) -> isize {
    match m {
        WM_ERASEBKGND => {
            let dc = wp as HDC;
            let mut r = RECT::default();
            if !dc.is_null() && GetClientRect(w, &mut r) != 0 {
                let rgb = if PANE_DARK.load(Ordering::Relaxed) {
                    0x141414
                } else {
                    0xF0F4FB
                };
                let brush = CreateSolidBrush(ui::colorref(rgb));
                FillRect(dc, &r, brush);
                DeleteObject(brush as _);
            }
            1
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(w, &mut ps);
            let rgb = if PANE_DARK.load(Ordering::Relaxed) {
                0x141414
            } else {
                0xF0F4FB
            };
            let brush = CreateSolidBrush(ui::colorref(rgb));
            FillRect(dc, &ps.rcPaint, brush);
            DeleteObject(brush as _);
            EndPaint(w, &ps);
            0
        }
        WM_PARENTNOTIFY => {
            let ev = (wp & 0xffff) as u32;
            if matches!(ev, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN) {
                if ev == WM_LBUTTONDOWN {
                    let px = (lp & 0xffff) as i16 as i32;
                    let py = ((lp >> 16) & 0xffff) as i16 as i32;
                    let cur_gen = FOCUS_CANCEL_GEN.load(Ordering::SeqCst);
                    if take_matching_synth_click_at(
                        w as usize,
                        px,
                        py,
                        GetTickCount64(),
                        cur_gen,
                        primary_mouse_down(),
                    ) {
                        // 忽略 post_client_click 自己冒泡的 WM_PARENTNOTIFY，避免自杀取消 FocusUnread。
                        return DefWindowProcW(w, m, wp, lp);
                    }
                }
                let parent = GetParent(w);
                if !parent.is_null() {
                    if IsWindowVisible(w) != 0
                        && IsWindowVisible(parent) != 0
                        && IsIconic(parent) == 0
                        && IsWindowEnabled(parent) != 0
                        && GetWindowLongW(parent, GWL_EXSTYLE) as u32 & WS_EX_NOACTIVATE == 0
                    {
                        let child = GetWindow(w, GW_CHILD);
                        if !child.is_null()
                            && IsWindowVisible(child) != 0
                            && IsHungAppWindow(child) == 0
                        {
                            let cur = GetFocus();
                            let modal_open = PANE_MODAL_OPEN.load(Ordering::Relaxed);
                            let client_drag = PANE_CLIENT_DRAG.load(Ordering::Relaxed);
                            let cur_is_descendant = !cur.is_null() && IsChild(child, cur) != 0;
                            if should_focus_on_pane_click(
                                modal_open,
                                client_drag,
                                cur == child,
                                cur_is_descendant,
                            ) {
                                SetFocus(child);
                            }
                        }
                    }
                    let msg = if ev == WM_LBUTTONDOWN {
                        PANE_CLICK
                    } else {
                        PANE_INPUT
                    };
                    PostMessageW(parent, msg, w as usize, lp);
                }
            }
            DefWindowProcW(w, m, wp, lp)
        }
        _ => DefWindowProcW(w, m, wp, lp),
    }
}

unsafe fn ensure_pane_class() -> *const u16 {
    static REGISTERED: std::sync::Once = std::sync::Once::new();
    let cls = w!("WeDock.Pane");
    REGISTERED.call_once(|| {
        let wc = WNDCLASSW {
            hInstance: GetModuleHandleW(null()),
            lpfnWndProc: Some(pane_proc),
            lpszClassName: cls,
            ..Default::default()
        };
        RegisterClassW(&wc);
    });
    cls
}

pub fn next_client_id() -> u64 {
    NEXT_CLIENT_ID.fetch_add(1, Ordering::Relaxed)
}

pub fn next_generation() -> u64 {
    NEXT_GENERATION.fetch_add(1, Ordering::Relaxed)
}
use std::time::{Duration, Instant};
use windows_sys::Win32::System::Threading::*;

pub const ACCOUNT_READY: u32 = WM_APP + 9;
pub const NEXT_UNREAD_MISS: u32 = WM_APP + 15;
pub const PANE_CLICK: u32 = WM_APP + 16;
pub const PANE_INPUT: u32 = WM_APP + 18;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    WeChat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceSync {
    Unchanged,
    Restored,
    Deferred,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SurfaceMode {
    Attached,
    HardwareOnly,
    AnyRenderer,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum TabHealth {
    #[default]
    Normal,
    MissedOnce,
    Missing,
    VisualCount,
    VisualDotOnce,
}

impl TabHealth {
    pub fn needs_surface(self) -> bool {
        matches!(
            self,
            Self::Missing | Self::VisualCount | Self::VisualDotOnce
        )
    }
}

impl Kind {
    pub fn label(self) -> &'static str {
        "微信"
    }

    pub fn matches_path(self, path: &std::path::Path) -> bool {
        path.file_name().is_some_and(|n| {
            n.eq_ignore_ascii_case("Weixin.exe") || n.eq_ignore_ascii_case("WeChat.exe")
        })
    }
}

pub struct Client {
    #[allow(dead_code)]
    pub id: u64,
    pub generation: u64,
    pub kind: Kind,
    pub hwnd: HWND,
    pub pid: u32,
    pub start_time: u64,
    pub key: String,
    pub account: Option<String>,
    pub edited: bool,
    pub ambiguous: bool,
    pub account_probes: u8,
    pub number: usize,
    pub note: String,
    pub tone: Option<usize>,
    pub badge_mode: desktop::BadgeMode,
    pub avatar_path: Option<String>,
    pub account_avatar: Option<Arc<Avatar>>,
    pub avatar_probe_at: Option<Instant>,
    pub focus: HWND,
    pub badge_count: u32,
    pub tab_health: TabHealth,
    pub count: u32,
    // 按窗口记录本次尚未查看的提醒，拖拽改变顺序不会改变目标。
    pub pending: Option<Instant>,
    pub failed: Option<&'static str>,
    pub embedded: Option<Embedded>,
}

#[derive(Clone)]
pub struct Embedded {
    pub pane: HWND,
    pub surface: HWND,
    pub parked: bool,
    pub attached_at: u64,
    orig_parent: HWND,
    was_visible: bool,
    placement: WINDOWPLACEMENT,
    style: u32,
    exstyle: u32,
    last_screen_pos: Cell<Option<(i32, i32)>>,
}

fn parse_title(s: &str) -> Option<u32> {
    // 最常见的无未读标题无需为大小写转换和去空白另分配字符串。
    if s == "微信" || s.eq_ignore_ascii_case("wechat") || s.eq_ignore_ascii_case("weixin") {
        return Some(0);
    }
    let s = s.to_lowercase().replace(char::is_whitespace, "");
    let bases: &[&str] = &["微信", "wechat", "weixin"];
    for &base in bases {
        let Some(extra) = s.strip_prefix(base).or_else(|| s.strip_suffix(base)) else {
            continue;
        };
        if extra.is_empty() {
            return Some(0);
        }
        for (a, b) in [('(', ')'), ('[', ']'), ('（', '）'), ('【', '】')] {
            if let Some(n) = extra.strip_prefix(a).and_then(|n| n.strip_suffix(b)) {
                return badge::parse_counter(n);
            }
        }
    }
    None
}

// 直接从内核读取窗口标题缓冲（绝不跨进程发 WM_GETTEXT），不可用时再走带超时的非阻塞回退。
unsafe fn read_window_text_nonblocking(w: HWND, buf: &mut [u16]) -> usize {
    use windows_sys::Win32::System::LibraryLoader::GetProcAddress;
    type InternalGetWindowTextFn = unsafe extern "system" fn(HWND, *mut u16, i32) -> i32;
    static INTERNAL_GET_TEXT: std::sync::OnceLock<Option<InternalGetWindowTextFn>> =
        std::sync::OnceLock::new();
    let func = *INTERNAL_GET_TEXT.get_or_init(|| {
        let module = GetModuleHandleW(w!("user32.dll"));
        if module.is_null() {
            return None;
        }
        GetProcAddress(module, c"InternalGetWindowText".as_ptr().cast())
            .map(|p| std::mem::transmute::<_, InternalGetWindowTextFn>(p))
    });
    if let Some(f) = func {
        SetLastError(0);
        let len = f(w, buf.as_mut_ptr(), buf.len() as i32);
        if len > 0 {
            return (len as usize).min(buf.len());
        }
        if GetLastError() == 0 {
            return 0;
        }
    }
    let mut copied = 0usize;
    if SendMessageTimeoutW(
        w,
        WM_GETTEXT,
        buf.len(),
        buf.as_mut_ptr() as isize,
        SMTO_ABORTIFHUNG | SMTO_NOTIMEOUTIFNOTHUNG,
        15,
        &mut copied,
    ) != 0
    {
        return copied.min(buf.len());
    }
    0
}

unsafe fn window_count(w: HWND) -> Option<u32> {
    let mut buf = [0u16; 96];
    let len = read_window_text_nonblocking(w, &mut buf);
    parse_title(&String::from_utf16_lossy(&buf[..len]))
}

#[test]
fn titles_and_paths() {
    for (s, n) in [
        ("微信", 0),
        ("[18] 微信", 18),
        ("WeChat (3)", 3),
        ("微信（99+）", 100),
        ("微信（99）", 99),
        ("【6】Weixin", 6),
    ] {
        assert_eq!(parse_title(s), Some(n));
    }
    for s in [
        "微信登录",
        "WeChat Login",
        "文件传输助手",
        "微信读书",
        "微信(1) 来信",
    ] {
        assert!(parse_title(s).is_none());
    }
    assert!(Kind::WeChat.matches_path(std::path::Path::new(r"C:\Program Files\Tencent\Weixin.exe")));
    assert!(!Kind::WeChat.matches_path(std::path::Path::new(r"C:\FakeWeixin.exe")));
    assert!(Kind::WeChat.matches_path(std::path::Path::new(r"D:\WeChat\WeChat.exe")));
    assert!(!Kind::WeChat.matches_path(std::path::Path::new(r"D:\WeChat\WeChat.exe.bak")));
}

// 只查询程序路径和启动时间，不请求读取进程内存的权限。
pub(super) unsafe fn identity(kind: Kind, pid: u32) -> Option<(String, u64)> {
    let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
    if process.is_null() {
        return None;
    }
    let mut path = [0; 1024];
    let mut len = path.len() as u32;
    let mut start = FILETIME::default();
    let ok = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut len) != 0
        && GetProcessTimes(
            process,
            &mut start,
            &mut FILETIME::default(),
            &mut FILETIME::default(),
            &mut FILETIME::default(),
        ) != 0;
    CloseHandle(process);
    if !ok || !kind.matches_path(&PathBuf::from(OsString::from_wide(&path[..len as usize]))) {
        return None;
    }
    let ts = ((start.dwHighDateTime as u64) << 32) | start.dwLowDateTime as u64;
    let key = format!("{pid}-{ts:016x}");
    Some((key, ts))
}

unsafe fn window_kind(w: HWND) -> Option<Kind> {
    let style = GetWindowLongW(w, GWL_STYLE) as u32;
    if IsWindowVisible(w) == 0
        || !GetWindow(w, GW_OWNER).is_null()
        || style & WS_CHILD != 0
        || GetWindowLongW(w, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0
    {
        return None;
    }
    let mut class = [0; 128];
    let n = GetClassNameW(w, class.as_mut_ptr(), class.len() as i32);
    let class = String::from_utf16_lossy(&class[..n as usize]);
    let kind = if (class.starts_with("Qt") && class.ends_with("QWindowIcon"))
        || class == "WeChatMainWndForPC"
    {
        Kind::WeChat
    } else {
        return None;
    };
    let mut wp = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as _,
        ..Default::default()
    };
    if GetWindowPlacement(w, &mut wp) == 0 {
        return None;
    }
    let mut r = wp.rcNormalPosition;
    if IsZoomed(w) != 0 {
        GetWindowRect(w, &mut r);
    }
    let dpi = GetDpiForWindow(w).max(96) as i32;
    ((r.right - r.left) >= 540 * dpi / 96 && (r.bottom - r.top) >= 350 * dpi / 96).then_some(kind)
}

pub unsafe fn discover() -> Vec<Client> {
    unsafe extern "system" fn visit(w: HWND, data: LPARAM) -> i32 {
        if let Some(kind) = window_kind(w) {
            let mut pid = 0;
            GetWindowThreadProcessId(w, &mut pid);
            if let Some((key, start_time)) = identity(kind, pid) {
                // Qt 类名也用于其他程序，先验证可执行文件再检查标题。
                if window_count(w).is_none() {
                    return 1;
                }
                let found = &mut *(data as *mut Vec<Client>);
                found.push(Client {
                    id: next_client_id(),
                    generation: next_generation(),
                    kind,
                    hwnd: w,
                    pid,
                    start_time,
                    key,
                    account: None,
                    edited: false,
                    ambiguous: false,
                    account_probes: 0,
                    number: 0,
                    note: String::new(),
                    tone: None,
                    badge_mode: desktop::BadgeMode::Account,
                    avatar_path: None,
                    account_avatar: None,
                    avatar_probe_at: None,
                    focus: null_mut(),
                    count: 0,
                    badge_count: 0,
                    tab_health: TabHealth::Normal,
                    pending: None,
                    failed: None,
                    embedded: None,
                });
            }
        }
        1
    }
    let mut found = Vec::new();
    EnumWindows(Some(visit), &mut found as *mut Vec<Client> as _);
    found
}

unsafe fn set_style(w: HWND, index: i32, value: u32) -> bool {
    SetLastError(0);
    SetWindowLongW(w, index, value as i32) != 0 || GetLastError() == 0
}

pub unsafe fn nc_insets(w: HWND) -> RECT {
    let (mut wr, mut cr) = (RECT::default(), RECT::default());
    let mut origin = POINT::default();
    if GetWindowRect(w, &mut wr) == 0
        || GetClientRect(w, &mut cr) == 0
        || ClientToScreen(w, &mut origin) == 0
    {
        return RECT::default();
    }
    RECT {
        left: (origin.x - wr.left).clamp(0, 32),
        top: (origin.y - wr.top).clamp(0, 32),
        right: (wr.right - (origin.x + cr.right)).clamp(0, 32),
        bottom: (wr.bottom - (origin.y + cr.bottom)).clamp(0, 32),
    }
}

unsafe fn client_screen_rect(w: HWND) -> Option<RECT> {
    let mut cr = RECT::default();
    let mut origin = POINT::default();
    if GetClientRect(w, &mut cr) == 0 || ClientToScreen(w, &mut origin) == 0 {
        return None;
    }
    Some(RECT {
        left: origin.x,
        top: origin.y,
        right: origin.x + cr.right,
        bottom: origin.y + cr.bottom,
    })
}

impl Embedded {
    unsafe fn restore(&self, w: HWND) {
        if IsWindow(w) == 0 {
            return;
        }
        if GetParent(w) != self.orig_parent {
            SetParent(w, self.orig_parent);
        }
        let policy = 0i32; // DWMNCRP_USEWINDOWSTYLE
        windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(
            w,
            2,
            (&policy as *const i32).cast(),
            4,
        );
        set_style(w, GWL_STYLE, self.style);
        set_style(w, GWL_EXSTYLE, self.exstyle);
        SetWindowPos(
            w,
            null_mut(),
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
        if SetWindowPlacement(w, &self.placement) == 0 && self.was_visible {
            ShowWindow(w, SW_SHOW);
        } else if self.was_visible && IsWindowVisible(w) == 0 && IsIconic(w) == 0 {
            ShowWindow(w, SW_SHOWNA);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ControlAction {
    Minimize,
    Maximize,
    Close,
    Refit,
}

const ACCOUNT_PREFIX: &str = "wechat:account:";

fn account_nickname(account: Option<&str>) -> Option<&str> {
    let name = account?.strip_prefix(ACCOUNT_PREFIX)?.trim();
    (!name.is_empty() && !name.contains(char::is_control)).then_some(name)
}

fn display_name(note: &str, nickname: Option<&str>, number: usize) -> String {
    if !note.trim().is_empty() {
        note.to_owned()
    } else if let Some(name) = nickname {
        name.to_owned()
    } else {
        format!("微信 {number}")
    }
}

impl Client {
    pub fn nickname(&self) -> Option<&str> {
        account_nickname(self.account.as_deref())
    }

    pub fn name(&self) -> String {
        display_name(&self.note, self.nickname(), self.number)
    }
    pub unsafe fn title_count(&self) -> Option<u32> {
        window_count(self.hwnd)
    }
    pub fn unread_count(&self) -> u32 {
        if self.embedded.is_some() {
            self.count.max(self.badge_count)
        } else {
            0
        }
    }
    pub fn unread(&self) -> bool {
        self.unread_count() > 0
    }
    pub fn acknowledge(&mut self) {
        self.pending = None;
    }
    // Titles and navigation counters describe the same messages. Only a rise
    // in the combined count triggers attention; a flash alone is not a count.
    fn reconcile(&mut self, before: u32) -> (bool, bool) {
        let after = self.unread_count();
        if after > before {
            self.pending = Some(Instant::now());
        } else if after == 0 {
            self.acknowledge();
        }
        (after != before, after > before)
    }
    pub fn set_count(&mut self, count: u32) -> bool {
        let before = self.unread_count();
        self.count = count;
        self.reconcile(before).0
    }
    pub fn observe(&mut self, sample: badge::Observation) -> (bool, bool) {
        use badge::{Badge, Observation::*};
        let value = match sample {
            MissingTab => {
                self.tab_health = match self.tab_health {
                    TabHealth::Normal => TabHealth::MissedOnce,
                    TabHealth::MissedOnce => TabHealth::Missing,
                    state => state,
                };
                return (false, false);
            }
            // Some tabs only ever say “微信”. If pixels proved that the
            // label omits numbers, wait for a real frame or a numeric tab.
            Tab(Badge::None)
                if matches!(
                    self.tab_health,
                    TabHealth::VisualCount | TabHealth::VisualDotOnce
                ) =>
            {
                return (false, false);
            }
            // An empty label alone cannot distinguish a silent provider from
            // a genuinely empty inbox, even for a software renderer.
            Tab(Badge::None) => {
                self.tab_health = TabHealth::Missing;
                Badge::None
            }
            Tab(v) => {
                self.tab_health = TabHealth::Normal;
                v
            }
            Rail(v @ Badge::Count(_)) | Print(v @ Badge::Count(_)) => {
                self.tab_health = TabHealth::VisualCount;
                v
            }
            Rail(Badge::Dot) | Print(Badge::Dot)
                if self.badge_count != 0 && self.tab_health != TabHealth::VisualDotOnce =>
            {
                // One ambiguous OCR frame must not reset pending/attention.
                self.tab_health = TabHealth::VisualDotOnce;
                return (false, false);
            }
            Rail(v) | Print(v) => {
                self.tab_health = TabHealth::Missing;
                v
            }
        };
        let before = self.unread_count();
        self.badge_count = match value {
            Badge::Count(n) => n,
            Badge::None | Badge::Dot => 0,
        };
        self.reconcile(before)
    }
    #[cfg(feature = "desktop-tests")]
    pub fn set_badge(&mut self, value: badge::Badge) -> (bool, bool) {
        self.observe(badge::Observation::Print(value))
    }
    pub unsafe fn valid(&self) -> bool {
        let mut pid = 0;
        GetWindowThreadProcessId(self.hwnd, &mut pid) != 0
            && pid == self.pid
            && match &self.embedded {
                Some(e) => GetParent(self.hwnd) == e.pane,
                None => window_kind(self.hwnd) == Some(self.kind) && self.title_count().is_some(),
            }
    }
    pub unsafe fn attach(&mut self, host: HWND) -> Result<(), &'static str> {
        let w = self.hwnd;
        if self.embedded.is_some() {
            return Ok(());
        }
        if !self.valid()
            || identity(self.kind, self.pid).map(|(k, _)| k).as_ref() != Some(&self.key)
            || IsHungAppWindow(w) != 0
        {
            let msg = "接入失败，窗口暂时没有响应。请确认客户端可用后重试。";
            self.failed = Some(msg);
            return Err(msg);
        }
        let mut placement = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as _,
            ..Default::default()
        };
        if GetWindowPlacement(w, &mut placement) == 0 {
            let msg = "无法记录窗口位置，已保持独立窗口。";
            self.failed = Some(msg);
            return Err(msg);
        }
        let dpi = GetWindowDpiAwarenessContext(w);
        let pane = CreateWindowExW(
            0,
            ensure_pane_class(),
            null(),
            WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
            0,
            0,
            1,
            1,
            host,
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        if pane.is_null() {
            let msg = "无法创建窗口容器。";
            self.failed = Some(msg);
            return Err(msg);
        }
        if AreDpiAwarenessContextsEqual(GetWindowDpiAwarenessContext(pane), dpi) == 0 {
            DestroyWindow(pane);
            let msg = "窗口与容器的 DPI 模式不一致，已保留独立窗口。请检查应用兼容性设置。";
            self.failed = Some(msg);
            return Err(msg);
        }
        let orig_parent = GetParent(w);
        let was_visible = IsWindowVisible(w) != 0;
        let style = GetWindowLongW(w, GWL_STYLE) as u32 & !(WS_MINIMIZE | WS_MAXIMIZE);
        let exstyle = GetWindowLongW(w, GWL_EXSTYLE) as u32;
        let mut saved = Embedded {
            pane,
            surface: null_mut(),
            parked: false,
            attached_at: 0,
            orig_parent,
            was_visible,
            placement,
            style,
            exstyle,
            last_screen_pos: Cell::new(None),
        };
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as _,
            ..Default::default()
        };
        if GetGUIThreadInfo(GetWindowThreadProcessId(w, null_mut()), &mut gui) != 0
            && IsChild(w, gui.hwndFocus) != 0
        {
            self.focus = gui.hwndFocus;
        }
        if IsIconic(w) != 0 || IsZoomed(w) != 0 {
            ShowWindowAsync(w, SW_RESTORE);
        }
        // 保留 WS_MAXIMIZEBOX，使微信 Qt 支持双击标题栏最大化/还原联动。
        let child = (style
            & !(WS_POPUP
                | WS_CAPTION
                | WS_THICKFRAME
                | WS_SYSMENU
                | WS_MINIMIZEBOX
                | WS_BORDER
                | WS_DLGFRAME))
            | WS_CHILD
            | WS_VISIBLE
            | WS_MAXIMIZEBOX;
        if set_style(w, GWL_STYLE, child)
            && set_style(
                w,
                GWL_EXSTYLE,
                exstyle
                    & !(WS_EX_APPWINDOW
                        | WS_EX_WINDOWEDGE
                        | WS_EX_CLIENTEDGE
                        | WS_EX_DLGMODALFRAME
                        | WS_EX_STATICEDGE),
            )
        {
            emergency::remember(w, self.pid, &saved);
            SetParent(w, pane);
            if GetParent(w) == pane {
                let policy = 1i32; // DWMNCRP_DISABLED
                windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(
                    w,
                    2,
                    (&policy as *const i32).cast(),
                    4,
                );
                SetWindowPos(
                    w,
                    null_mut(),
                    0,
                    0,
                    0,
                    0,
                    SWP_FRAMECHANGED
                        | SWP_NOSIZE
                        | SWP_NOZORDER
                        | SWP_NOACTIVATE
                        | SWP_SHOWWINDOW
                        | SWP_ASYNCWINDOWPOS,
                );
                saved.attached_at = GetTickCount64();
                self.generation = next_generation();
                self.failed = None;
                self.embedded = Some(saved);
                return Ok(());
            }
        }
        saved.restore(w);
        emergency::forget(w);
        DestroyWindow(pane);
        let msg = "接入失败。请确认两个程序以相同权限运行，且窗口已从其他管理器弹出。";
        self.failed = Some(msg);
        Err(msg)
    }
    // A stale binding only needs local cleanup. Never hide or reparent a
    // live child whose message loop is already known to be blocked.
    pub unsafe fn can_detach(&self) -> bool {
        self.embedded.is_none() || !self.valid() || IsHungAppWindow(self.hwnd) == 0
    }

    pub unsafe fn detach(&mut self) -> bool {
        let Some(e) = &self.embedded else { return true };
        let pause = badge::pause_guard(badge::PAUSE_WAIT_TIMEOUT);
        if !pause.is_drained() || !self.can_detach() {
            return false;
        }
        if self.valid() {
            PostMessageW(self.hwnd, WM_CANCELMODE, 0, 0);
            ShowWindow(e.pane, SW_HIDE);
            SetParent(self.hwnd, null_mut());
            // 有外部窗口仍在容器内时，绝不能销毁容器或离屏 surface（避免误杀 owned 弹窗）。
            if GetParent(self.hwnd) == e.pane {
                if !e.parked {
                    ShowWindow(e.pane, SW_SHOWNA);
                }
                return false;
            }
            e.restore(self.hwnd);
            if IsWindowVisible(self.hwnd) != 0
                && IsIconic(self.hwnd) == 0
                && IsHungAppWindow(self.hwnd) == 0
            {
                if let Some(cr) = client_screen_rect(self.hwnd) {
                    PostMessageW(self.hwnd, WM_MOVE, 0, pack_screen_point(cr.left, cr.top));
                }
                RedrawWindow(
                    self.hwnd,
                    null(),
                    null_mut(),
                    RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN,
                );
            }
        }
        emergency::forget(self.hwnd);
        DestroyWindow(e.pane);
        if !e.surface.is_null() && IsWindow(e.surface) != 0 {
            DestroyWindow(e.surface);
        }
        self.generation = next_generation();
        self.failed = None;
        self.embedded = None;
        self.count = 0;
        self.badge_count = 0;
        self.tab_health = TabHealth::Normal;
        self.acknowledge();
        true
    }
    pub fn parked(&self) -> bool {
        self.embedded.as_ref().is_some_and(|e| e.parked)
    }
    // 硬件渲染子窗或最小化的子窗可能不响应 WM_PRINT。给它们独立的合成表面，
    // 只移动本进程的容器，客户端的直接父窗口不变。返回是否需要重新布局。
    pub unsafe fn sync_surface(&mut self, host: HWND, mode: SurfaceMode) -> SurfaceSync {
        if !self.valid() || IsHungAppWindow(self.hwnd) != 0 {
            return SurfaceSync::Unchanged;
        }
        let Some(e) = &mut self.embedded else {
            return SurfaceSync::Unchanged;
        };
        let has_child = |class| !FindWindowExW(self.hwnd, null_mut(), class, null()).is_null();
        let park = mode != SurfaceMode::Attached
            && (has_child(w!("MMUIRenderSubWindowHW"))
                || (mode == SurfaceMode::AnyRenderer && has_child(w!("MMUIRenderSubWindow"))));
        if !park {
            if !e.parked {
                return SurfaceSync::Unchanged;
            }
            let pause = badge::pause_guard(badge::PAUSE_WAIT_TIMEOUT);
            if !pause.is_drained() {
                return SurfaceSync::Deferred;
            }
            // 屏幕外容器的原点是 (0,0)，先隐藏再换父窗口，避免短暂盖住侧栏。
            ShowWindow(e.pane, SW_HIDE);
            SetParent(e.pane, host);
            if GetParent(e.pane) != host {
                ShowWindow(e.pane, SW_SHOWNA);
                return SurfaceSync::Unchanged;
            }
            // 持久化复用 per-client e.surface，仅隐藏而不销毁，仅在 detach 时销毁。
            if !e.surface.is_null() && IsWindow(e.surface) != 0 {
                ShowWindow(e.surface, SW_HIDE);
            }
            e.parked = false;
            e.last_screen_pos.set(None);
            return SurfaceSync::Restored;
        }
        let mut r = RECT::default();
        if GetClientRect(self.hwnd, &mut r) == 0 || r.right < 100 || r.bottom < 100 {
            return SurfaceSync::Unchanged;
        }
        let (width, height) = (r.right, r.bottom);
        let (x, y) = desktop::parking_origin(host, width, height);
        let dpi = GetWindowDpiAwarenessContext(e.pane);
        let valid_reuse = !e.surface.is_null()
            && IsWindow(e.surface) != 0
            && AreDpiAwarenessContextsEqual(GetWindowDpiAwarenessContext(e.surface), dpi) != 0;
        if valid_reuse && e.parked {
            // 显示器增减或位置变化后保持在虚拟桌面之外。
            let mut pos = RECT::default();
            if GetWindowRect(e.surface, &mut pos) != 0
                && (pos.left != x
                    || pos.top != y
                    || pos.right - pos.left != width
                    || pos.bottom - pos.top != height)
            {
                let pause = badge::pause_guard(badge::PAUSE_WAIT_TIMEOUT);
                if !pause.is_drained() {
                    return SurfaceSync::Deferred;
                }
                SetWindowPos(e.surface, HWND_BOTTOM, x, y, width, height, SWP_NOACTIVATE);
                SetWindowPos(
                    e.pane,
                    null_mut(),
                    0,
                    0,
                    width,
                    height,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
            }
            return SurfaceSync::Unchanged;
        }
        let pause = badge::pause_guard(badge::PAUSE_WAIT_TIMEOUT);
        if !pause.is_drained() {
            return SurfaceSync::Deferred;
        }
        if !e.surface.is_null() && !valid_reuse {
            if IsWindow(e.surface) != 0 {
                if GetParent(e.pane) == e.surface {
                    return SurfaceSync::Unchanged;
                }
                DestroyWindow(e.surface);
            }
            e.surface = null_mut();
        }
        let created_new = e.surface.is_null();
        let surface = if created_new {
            // 离屏表面与容器采用相同 DPI 上下文。
            let previous = SetThreadDpiAwarenessContext(dpi);
            if previous.is_null() {
                return SurfaceSync::Unchanged;
            }
            let created = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("STATIC"),
                null(),
                WS_POPUP | WS_CLIPCHILDREN,
                x,
                y,
                width,
                height,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            SetThreadDpiAwarenessContext(previous);
            if created.is_null() {
                return SurfaceSync::Unchanged;
            }
            if AreDpiAwarenessContextsEqual(GetWindowDpiAwarenessContext(created), dpi) == 0 {
                DestroyWindow(created);
                return SurfaceSync::Unchanged;
            }
            created
        } else {
            e.surface
        };
        SetParent(e.pane, surface);
        if GetParent(e.pane) != surface {
            if created_new {
                DestroyWindow(surface);
            }
            return SurfaceSync::Unchanged;
        }
        e.surface = surface;
        e.parked = true;
        e.last_screen_pos.set(None);
        SetWindowPos(
            e.pane,
            null_mut(),
            0,
            0,
            width,
            height,
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW,
        );
        SetWindowPos(
            surface,
            HWND_BOTTOM,
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        SurfaceSync::Unchanged
    }
    unsafe fn content_rect(&self) -> Option<RECT> {
        client_screen_rect(self.hwnd)
    }
    // 跨进程 SetParent 后宿主移动、侧栏伸缩或离屏迁回均不会向 WS_CHILD 补发 WM_MOVE，
    // 微信 Qt 会缓存旧坐标；按需异步补发真实客户区屏幕坐标。
    pub unsafe fn sync_screen_pos(&self) {
        let Some(e) = &self.embedded else { return };
        if self.parked() || !self.valid() || IsHungAppWindow(self.hwnd) != 0 {
            return;
        }
        let root = GetAncestor(self.hwnd, GA_ROOT);
        if root.is_null() || IsIconic(root) != 0 || IsWindowVisible(root) == 0 {
            return;
        }
        let Some(cr) = client_screen_rect(self.hwnd) else {
            return;
        };
        let pos = (cr.left, cr.top);
        if e.last_screen_pos.get() == Some(pos) {
            return;
        }
        e.last_screen_pos.set(Some(pos));
        PostMessageW(self.hwnd, WM_MOVE, 0, pack_screen_point(pos.0, pos.1));
    }
    // 异步缩放晚于 FIT_TIMER 重试预算时，sample() 兜底补发一次真实客户区屏幕坐标 WM_MOVE。
    pub unsafe fn sync_pending_screen_pos(&self) {
        let Some(e) = &self.embedded else { return };
        if self.parked()
            || e.last_screen_pos.get().is_some()
            || !self.valid()
            || IsHungAppWindow(self.hwnd) != 0
        {
            return;
        }
        let mut pane_r = RECT::default();
        if GetWindowRect(e.pane, &mut pane_r) != 0
            && pane_r.right > pane_r.left
            && pane_r.bottom > pane_r.top
            && self
                .content_rect()
                .is_some_and(|cr| EqualRect(&cr, &pane_r) != 0)
        {
            self.sync_screen_pos();
        }
    }
    // 返回 true 表示已对齐并完成同步（或无需重试）；false 表示刚投递异步缩放，需 FIT_TIMER 继续确认。
    pub unsafe fn fit_child(&self) -> bool {
        let Some(e) = &self.embedded else {
            return true;
        };
        let mut pane_r = RECT::default();
        if self.parked()
            || !self.valid()
            || GetWindowRect(e.pane, &mut pane_r) == 0
            // 新容器在首次布局前只有 1×1，不能用占位尺寸缩放客户端。
            || pane_r.right - pane_r.left <= 1
            || pane_r.bottom - pane_r.top <= 1
            || IsHungAppWindow(self.hwnd) != 0
        {
            return true;
        }
        if IsIconic(self.hwnd) != 0 || IsZoomed(self.hwnd) != 0 {
            ShowWindowAsync(self.hwnd, SW_RESTORE);
        }
        if GetWindowLongW(self.hwnd, GWL_STYLE) as u32 & WS_VISIBLE == 0 {
            ShowWindowAsync(self.hwnd, SW_SHOWNOACTIVATE);
        }
        if self
            .content_rect()
            .is_some_and(|cr| EqualRect(&cr, &pane_r) != 0)
        {
            self.sync_screen_pos();
            return true;
        }
        let (width, height) = (pane_r.right - pane_r.left, pane_r.bottom - pane_r.top);
        let ins = nc_insets(self.hwnd);
        e.last_screen_pos.set(None);
        // 永远使用纯异步 SWP_ASYNCWINDOWPOS 且不传 SWP_FRAMECHANGED，彻底杜绝跨进程 SetParent 缩放死锁。
        // 异步调用后不立即读取过期坐标，交由有限次 FIT_TIMER / sample() 兜底 / EqualRect 成立路径补发真实 WM_MOVE。
        SetWindowPos(
            self.hwnd,
            null_mut(),
            -ins.left,
            -ins.top,
            width + ins.left + ins.right,
            height + ins.top + ins.bottom,
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_ASYNCWINDOWPOS,
        );
        false
    }
    // 判断已嵌入子窗口是否相对父容器发生了纯平移（宽高不变），用于识别拖动客户端标题栏。
    pub unsafe fn move_offset(&self) -> Option<(i32, i32)> {
        let e = self.embedded.as_ref()?;
        if self.parked() || !self.valid() || IsHungAppWindow(self.hwnd) != 0 {
            return None;
        }
        let mut pane_r = RECT::default();
        if GetWindowRect(e.pane, &mut pane_r) == 0 {
            return None;
        }
        let cr = self.content_rect()?;
        let dw = (cr.right - cr.left) - (pane_r.right - pane_r.left);
        let dh = (cr.bottom - cr.top) - (pane_r.bottom - pane_r.top);
        let dx = cr.left - pane_r.left;
        let dy = cr.top - pane_r.top;
        if dw.abs() <= 2 && dh.abs() <= 2 && (dx != 0 || dy != 0) {
            Some((dx, dy))
        } else {
            None
        }
    }
    // 中止跨进程子窗口的内部拖动循环并将其异步归位回容器原点。
    pub unsafe fn cancel_drag_and_fit(&self) {
        if self.embedded.is_some() && self.valid() && IsHungAppWindow(self.hwnd) == 0 {
            PostMessageW(self.hwnd, WM_CANCELMODE, 0, 0);
            self.fit_child();
        }
    }
    pub unsafe fn inspect_control(&self, resizing: bool) -> Option<ControlAction> {
        let e = self.embedded.as_ref()?;
        if resizing || !self.valid() || IsHungAppWindow(self.hwnd) != 0 {
            return None;
        }
        if IsIconic(self.hwnd) != 0 {
            return Some(ControlAction::Minimize);
        }
        if IsZoomed(self.hwnd) != 0 {
            return Some(ControlAction::Maximize);
        }
        if GetWindowLongW(self.hwnd, GWL_STYLE) as u32 & WS_VISIBLE == 0 {
            return Some(ControlAction::Close);
        }
        // 用户按住鼠标左键拖动微信边缘时不抢尺寸，松手后再自动贴合容器。
        if primary_mouse_down() {
            return None;
        }
        let mut pane_r = RECT::default();
        if GetWindowRect(e.pane, &mut pane_r) != 0
            && (pane_r.right - pane_r.left) > 0
            && (pane_r.bottom - pane_r.top) > 0
            && self
                .content_rect()
                .is_some_and(|cr| EqualRect(&cr, &pane_r) == 0)
        {
            return Some(ControlAction::Refit);
        }
        None
    }
    pub unsafe fn place(
        &self,
        area: RECT,
        active: bool,
        visible: bool,
        resizing: bool,
        reorder: bool,
    ) {
        let Some(e) = &self.embedded else { return };
        if self.parked() || !self.valid() {
            return;
        }
        if resizing && !active {
            return;
        }
        let (width, height) = (area.right - area.left, area.bottom - area.top);
        if !visible {
            ShowWindow(e.pane, SW_HIDE);
            return;
        }
        // 缩放期间不改 Z-order 且不发跨进程 SetWindowPos，松手后再一次性异步贴合，彻底防止 AB-BA 死锁。
        let z_flags = if reorder && !resizing {
            SWP_NOACTIVATE | SWP_NOCOPYBITS
        } else {
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOCOPYBITS
        };
        let show_flag = if GetWindowLongW(e.pane, GWL_STYLE) as u32 & WS_VISIBLE == 0 {
            SWP_SHOWWINDOW
        } else {
            0
        };
        SetWindowPos(
            e.pane,
            if active { HWND_TOP } else { HWND_BOTTOM },
            area.left,
            area.top,
            width,
            height,
            z_flags | show_flag,
        );
        if !resizing {
            self.fit_child();
        }
    }
    pub unsafe fn focus_embedded(&self) -> bool {
        let Some(e) = &self.embedded else {
            return false;
        };
        if self.parked()
            || !self.valid()
            || IsHungAppWindow(self.hwnd) != 0
            || IsWindowVisible(e.pane) == 0
            || IsWindowVisible(self.hwnd) == 0
        {
            return false;
        }
        let cur = GetFocus();
        if cur == self.hwnd || (!cur.is_null() && IsChild(self.hwnd, cur) != 0) {
            return true;
        }
        let target = if IsChild(self.hwnd, self.focus) != 0 && IsWindowVisible(self.focus) != 0 {
            self.focus
        } else {
            self.hwnd
        };
        SetFocus(target);
        let after = GetFocus();
        after == target
            || after == self.hwnd
            || (!after.is_null() && IsChild(self.hwnd, after) != 0)
    }
    pub unsafe fn deactivate(&self) {
        if self.embedded.is_some() && self.valid() && IsHungAppWindow(self.hwnd) == 0 {
            // Win32 不会给 WS_CHILD 窗口发送 WM_ACTIVATE：异步通知微信主窗口失活，
            // 避免微信 Qt 误以为自身仍在活跃前台而吞掉新消息红点或停止闪烁原生托盘。
            PostMessageW(self.hwnd, WM_NCACTIVATE, 0, 0);
            PostMessageW(self.hwnd, WM_ACTIVATE, WA_INACTIVE as usize, 0);
        }
    }
    pub unsafe fn activate(&mut self) {
        if IsHungAppWindow(self.hwnd) != 0 || !self.valid() {
            return;
        }
        // Delayed layout/focus retries are not user acknowledgements.
        if IsIconic(self.hwnd) != 0 || (self.embedded.is_some() && IsZoomed(self.hwnd) != 0) {
            ShowWindowAsync(self.hwnd, SW_RESTORE);
        }
        if self.embedded.is_none() {
            SetForegroundWindow(self.hwnd);
            return;
        }
        if IsWindowVisible(self.hwnd) == 0 {
            ShowWindowAsync(self.hwnd, SW_SHOWNOACTIVATE);
        }
        self.focus_embedded();
        PostMessageW(self.hwnd, WM_NCACTIVATE, 1, 0);
        PostMessageW(self.hwnd, WM_ACTIVATE, WA_ACTIVE as usize, 0);
    }
}

pub enum UiaRequest {
    ProbeAccount {
        id: u64,
        generation: u64,
        avatar_at: Option<Instant>,
        allow_screen: bool,
        hwnd: usize,
        pid: u32,
        kind: Kind,
    },
    FocusUnread {
        hwnd: usize,
        pid: u32,
        generation: u64,
        cancel_gen: u64,
        kind: Kind,
        pane: usize,
        after_current: bool,
    },
}

pub struct AccountResult {
    pub id: u64,
    pub generation: u64,
    pub avatar_at: Option<Instant>,
    pub hwnd: usize,
    pub pid: u32,
    pub account: Option<String>,
    pub avatar: Option<Avatar>,
}

impl AccountResult {
    pub fn matches(&self, c: &Client) -> bool {
        c.id == self.id
            && self.generation == c.generation
            && c.hwnd as usize == self.hwnd
            && c.pid == self.pid
            && (self.avatar_at.is_none() || self.avatar_at == c.avatar_probe_at)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WeChatCellStatus {
    Muted,
    NormalUnread,
    NormalRead,
}

// 匹配独立未读标注（如 "1条未读"、"99+条未读"、"3 unread"），避免把摘要里的 "[3条]" 误当普通未读。
fn parse_unread_label(text: &str) -> bool {
    let s = text.trim();
    if s.is_empty() {
        return false;
    }
    if let Some(prefix) = s
        .strip_suffix("条未读")
        .or_else(|| s.strip_suffix("条新消息"))
    {
        let num = prefix.trim().strip_suffix('+').unwrap_or(prefix.trim());
        return !num.is_empty()
            && num.bytes().all(|b| b.is_ascii_digit())
            && num.bytes().any(|b| b != b'0');
    }
    let lower = s.to_ascii_lowercase();
    if let Some(prefix) = lower
        .strip_suffix("unread messages")
        .or_else(|| lower.strip_suffix("unread message"))
        .or_else(|| lower.strip_suffix("unread"))
    {
        let num = prefix.trim().strip_suffix('+').unwrap_or(prefix.trim());
        return !num.is_empty()
            && num.bytes().all(|b| b.is_ascii_digit())
            && num.bytes().any(|b| b != b'0');
    }
    false
}

fn wechat_cell_status(name: &str) -> WeChatCellStatus {
    let mut unread = false;
    for raw in name.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if line == "消息免打扰"
            || line == "免打扰"
            || line.eq_ignore_ascii_case("muted")
            || line.contains("消息免打扰")
        {
            return WeChatCellStatus::Muted;
        }
        if parse_unread_label(line) {
            unread = true;
        }
    }
    if unread {
        WeChatCellStatus::NormalUnread
    } else {
        WeChatCellStatus::NormalRead
    }
}

unsafe fn variant_bstr(text: &str) -> windows::Win32::System::Variant::VARIANT {
    use windows::Win32::System::Variant::{VARIANT, VARIANT_0_0, VARIANT_0_0_0, VT_BSTR};
    let mut v = VARIANT::default();
    v.Anonymous.Anonymous = ManuallyDrop::new(VARIANT_0_0 {
        vt: VT_BSTR,
        wReserved1: 0,
        wReserved2: 0,
        wReserved3: 0,
        Anonymous: VARIANT_0_0_0 {
            bstrVal: ManuallyDrop::new(windows::core::BSTR::from(text)),
        },
    });
    v
}

#[inline]
fn catmull_rom(p0: f32, p1: f32, p2: f32, p3: f32, t: f32) -> f32 {
    let t2 = t * t;
    let t3 = t2 * t;
    let v = 0.5
        * ((2.0 * p1)
            + (-p0 + p2) * t
            + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
            + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3);
    // 限制在邻域极值外扩极小范围内，保留清晰度同时避免高对比边缘振铃白边。
    let lo = p1.min(p2) - 4.0;
    let hi = p1.max(p2) + 4.0;
    v.clamp(lo, hi).clamp(0.0, 255.0)
}

// 仅保留头像内的原始像素，绘制时直接采样到当前 DPI 的物理尺寸。
#[derive(PartialEq)]
pub struct Avatar {
    side: usize,
    pixels: Vec<u8>,
}

pub(crate) fn extract_avatar(
    src: &[u8],
    src_w: usize,
    src_h: usize,
    ox: usize,
    oy: usize,
    rw: usize,
    rh: usize,
) -> Option<Avatar> {
    if rw < 12
        || rh < 12
        || ox.checked_add(rw)? > src_w
        || oy.checked_add(rh)? > src_h
        || src.len() < src_w.checked_mul(src_h)?.checked_mul(4)?
    {
        return None;
    }
    let sample_px = |x: usize, y: usize| -> [u8; 3] {
        let p = (y * src_w + x) * 4;
        [src[p], src[p + 1], src[p + 2]]
    };
    let (mut l, mut t, mut r, mut b) = (ox, oy, ox + rw, oy + rh);
    // 去除微信矩形头像按钮外侧与导航栏同色的边距。
    let nav_bg = sample_px(ox, oy);
    let is_bg = |x: usize, y: usize| -> bool {
        let c = sample_px(x, y);
        c[0].abs_diff(nav_bg[0]) <= 10
            && c[1].abs_diff(nav_bg[1]) <= 10
            && c[2].abs_diff(nav_bg[2]) <= 10
    };
    let max_tx = (rw * 22) / 100;
    let max_ty = (rh * 22) / 100;
    while l - ox < max_tx && r - l > 12 && (t..b).all(|y| is_bg(l, y)) {
        l += 1;
    }
    while (ox + rw) - r < max_tx && r - l > 12 && (t..b).all(|y| is_bg(r - 1, y)) {
        r -= 1;
    }
    while t - oy < max_ty && b - t > 12 && (l..r).all(|x| is_bg(x, t)) {
        t += 1;
    }
    while (oy + rh) - b < max_ty && b - t > 12 && (l..r).all(|x| is_bg(x, b - 1)) {
        b -= 1;
    }
    let cw = r - l;
    let ch = b - t;

    // 内部有效像素方差检查，过滤未渲染黑块或纯色空白
    let (mut min_l, mut max_l, mut any_nonzero) = (255u8, 0u8, false);
    let pad_x = (cw / 5).max(1);
    let pad_y = (ch / 5).max(1);
    for y in (t + pad_y)..(b - pad_y).max(t + pad_y + 1) {
        for x in (l + pad_x)..(r - pad_x).max(l + pad_x + 1) {
            let c = sample_px(x, y);
            if (c[0] | c[1] | c[2]) != 0 {
                any_nonzero = true;
            }
            let luma = ((c[2] as u32 * 77 + c[1] as u32 * 150 + c[0] as u32 * 29) >> 8) as u8;
            min_l = min_l.min(luma);
            max_l = max_l.max(luma);
        }
    }
    if !any_nonzero || max_l.saturating_sub(min_l) < 12 {
        return None;
    }

    let side = cw.min(ch);
    l += (cw - side) / 2;
    t += (ch - side) / 2;
    let mut pixels = Vec::with_capacity(side * side * 4);
    for y in 0..side {
        let start = ((t + y) * src_w + l) * 4;
        pixels.extend_from_slice(&src[start..start + side * 4]);
    }
    Some(Avatar { side, pixels })
}

impl Avatar {
    pub fn circle(&self, dim: usize) -> Vec<u8> {
        let src_w = self.side;
        let src = &self.pixels;
        let side = src_w as f32 * 0.96;
        let inset = (src_w as f32 - side) * 0.5;
        let center = dim as f32 * 0.5;
        let radius = center - 0.5;
        let mut out = vec![0u8; dim * dim * 4];
        let last = src_w as isize - 1;
        for y in 0..dim {
            for x in 0..dim {
                let dist = (x as f32 + 0.5 - center).hypot(y as f32 + 0.5 - center);
                let mask = (radius - dist + 0.5).clamp(0.0, 1.0);
                if mask <= 0.0 {
                    continue;
                }
                // 以像素中心对齐重采样，避免 0.5px 偏移
                let sx = inset + (x as f32 + 0.5) * side / dim as f32 - 0.5;
                let sy = inset + (y as f32 + 0.5) * side / dim as f32 - 0.5;
                let ix = sx.floor() as isize;
                let iy = sy.floor() as isize;
                let tx = sx - ix as f32;
                let ty = sy - iy as f32;
                let mut rgb = [0.0f32; 3];
                for ch_i in 0..3 {
                    let mut rows = [0.0f32; 4];
                    for dy in -1..=2 {
                        let yy = (iy + dy).clamp(0, last) as usize;
                        let mut cols = [0.0f32; 4];
                        for dx in -1..=2 {
                            let xx = (ix + dx).clamp(0, last) as usize;
                            cols[(dx + 1) as usize] = src[(yy * src_w + xx) * 4 + ch_i] as f32;
                        }
                        rows[(dy + 1) as usize] =
                            catmull_rom(cols[0], cols[1], cols[2], cols[3], tx);
                    }
                    rgb[ch_i] = catmull_rom(rows[0], rows[1], rows[2], rows[3], ty);
                }
                let dst = (y * dim + x) * 4;
                out[dst] = (rgb[0] * mask).round().clamp(0.0, 255.0) as u8;
                out[dst + 1] = (rgb[1] * mask).round().clamp(0.0, 255.0) as u8;
                out[dst + 2] = (rgb[2] * mask).round().clamp(0.0, 255.0) as u8;
                out[dst + 3] = (mask * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
        out
    }
}

// 相同的控件类可能也出现在会话区，头像必须来自左上角导航栏。
fn valid_identity_region(x: i32, y: i32, w: i32, h: i32, dpi: i32) -> bool {
    // UIA 返回物理像素。按宿主显示器换算 16–96 DIP，单次位图始终不超过 1 MiB。
    if !(96..=768).contains(&dpi) {
        return false;
    }
    let side = (16 * dpi + 48) / 96..=dpi.min(512);
    side.contains(&w)
        && side.contains(&h)
        && w.max(h) * 10 <= w.min(h) * 16
        && (0..=dpi - w).contains(&x)
        && (0..=(160 * dpi + 48) / 96 - h).contains(&y)
}

unsafe fn avatar_offset(hwnd: HWND, br: windows::Win32::Foundation::RECT) -> Option<POINT> {
    let sw = br.right.checked_sub(br.left)?;
    let sh = br.bottom.checked_sub(br.top)?;
    let mut tl = POINT {
        x: br.left,
        y: br.top,
    };
    let dpi = GetDpiForWindow(hwnd).max(96) as i32;
    let mut cr = RECT::default();
    if ScreenToClient(hwnd, &mut tl) == 0
        || !valid_identity_region(tl.x, tl.y, sw, sh, dpi)
        || GetClientRect(hwnd, &mut cr) == 0
        || cr.right < 120.max(tl.x + sw)
        || cr.bottom < 120.max(tl.y + sh)
    {
        return None;
    }
    Some(tl)
}

// 仅在内存中采集左上角头像按钮小矩形。
unsafe fn capture_avatar_from_rect(
    hwnd: HWND,
    br: windows::Win32::Foundation::RECT,
    tl: POINT,
) -> Option<Avatar> {
    read_visible(hwnd, br, tl, |pixels, w, h| {
        extract_avatar(pixels, w, h, 0, 0, w, h)
    })
}

// A bounded client-area crop, never a window print. Both panes share screen coordinates.
unsafe fn read_visible<T>(
    hwnd: HWND,
    br: windows::Win32::Foundation::RECT,
    tl: POINT,
    inspect: impl FnOnce(&[u8], usize, usize) -> Option<T>,
) -> Option<T> {
    let sw = br.right - br.left;
    let sh = br.bottom - br.top;
    if !(1..=512).contains(&sw) || !(1..=4096).contains(&sh) || sw * sh > 512 * 512 {
        return None;
    }
    let make_dib = |w: i32, h: i32| -> Option<(HDC, HBITMAP, HGDIOBJ, *mut u8)> {
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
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
        let mut bits = null_mut();
        let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bmp.is_null() || bits.is_null() {
            if !bmp.is_null() {
                DeleteObject(bmp as _);
            }
            DeleteDC(dc);
            return None;
        }
        let old = SelectObject(dc, bmp as _);
        if old.is_null() {
            DeleteObject(bmp as _);
            DeleteDC(dc);
            return None;
        }
        Some((dc, bmp, old, bits.cast::<u8>()))
    };

    // 嵌入的微信共享同一块屏幕位置。采集前后核对窗口和矩形，拒收切号期间的旧帧。
    let root = GetAncestor(hwnd, GA_ROOT);
    let pane = GetParent(hwnd);
    let stable = || {
        let mut pt = tl;
        ClientToScreen(hwnd, &mut pt) != 0
            && pt.x == br.left
            && pt.y == br.top
            && GetAncestor(hwnd, GA_ROOT) == root
            && GetParent(hwnd) == pane
            && IsWindowVisible(hwnd) != 0
            && IsIconic(root) == 0
    };
    let exposed = || {
        let belongs = |x, y| {
            let hit = WindowFromPoint(POINT { x, y });
            hit == hwnd || (!hit.is_null() && IsChild(hwnd, hit) != 0)
        };
        stable()
            && belongs(br.left + sw / 2, br.top + sh / 2)
            && [br.left, br.right - 1]
                .into_iter()
                .all(|x| belongs(x, br.top) && belongs(x, br.bottom - 1))
            && (br.top..br.bottom)
                .step_by(32)
                .all(|y| belongs(br.left, y) && belongs(br.right - 1, y))
    };
    // 仅从已确认归属的可见头像小区域取图。被遮挡时暂缓，不调用跨进程打印。
    if exposed() {
        let screen = GetDC(null_mut());
        if !screen.is_null() {
            let result = make_dib(sw, sh).and_then(|(dc, bmp, old, bits)| {
                let ok = BitBlt(dc, 0, 0, sw, sh, screen, br.left, br.top, SRCCOPY) != 0
                    && GdiFlush() != 0
                    && exposed();
                let result = if ok {
                    let pixels = std::slice::from_raw_parts(bits, (sw * sh * 4) as usize);
                    inspect(pixels, sw as usize, sh as usize)
                } else {
                    None
                };
                SelectObject(dc, old);
                DeleteObject(bmp as _);
                DeleteDC(dc);
                result
            });
            ReleaseDC(null_mut(), screen);
            if result.is_some() {
                return result;
            }
        }
    }
    None
}

// 仅通过 Windows 标准 UIA 定位窗口左上角头像按钮，只同步头像，绝不读进程内存或聊天内容。
unsafe fn probe_account(
    uia: &windows::Win32::UI::Accessibility::IUIAutomation,
    hwnd: HWND,
    want_avatar: bool,
    allow_screen: bool,
) -> Option<(Option<String>, Option<Avatar>)> {
    use windows::Win32::UI::Accessibility::UIA_ClassNamePropertyId;
    let root = uia
        .ElementFromHandle(windows::Win32::Foundation::HWND(hwnd))
        .ok()?;
    let mut pid = 0;
    if GetWindowThreadProcessId(hwnd, &mut pid) == 0 || root.CurrentProcessId().ok()? as u32 != pid
    {
        return None;
    }
    // ContactHeadView can also appear in the chat pane. Never substitute the
    // first contact's name for the user's when the navigation item is absent.
    let mut class = variant_bstr("mmui::ContactHeadView");
    let cond = uia.CreatePropertyCondition(UIA_ClassNamePropertyId, &class);
    let _ = windows::Win32::System::Variant::VariantClear(&mut class);
    let controls = root
        .FindAll(
            windows::Win32::UI::Accessibility::TreeScope_Descendants,
            &cond.ok()?,
        )
        .ok()?;
    let mut own = None;
    for i in 0..controls.Length().ok()?.min(24) {
        let Ok(control) = controls.GetElement(i) else {
            continue;
        };
        if control.CurrentProcessId().ok() != Some(pid as i32) {
            continue;
        }
        let Ok(rect) = control.CurrentBoundingRectangle() else {
            continue;
        };
        let Some(offset) = avatar_offset(hwnd, rect) else {
            continue;
        };
        if own.is_some() {
            return None;
        }
        own = Some((control, rect, offset));
    }
    let (target, avatar_rect, tl) = own?;
    if !want_avatar || !allow_screen {
        return None;
    }
    let avatar = capture_avatar_from_rect(hwnd, avatar_rect, tl)?;
    if target.CurrentBoundingRectangle().ok()? != avatar_rect {
        return None;
    }
    Some((None, Some(avatar)))
}
unsafe fn find_by_str_prop(
    uia: &windows::Win32::UI::Accessibility::IUIAutomation,
    el: &windows::Win32::UI::Accessibility::IUIAutomationElement,
    prop: windows::Win32::UI::Accessibility::UIA_PROPERTY_ID,
    value: &str,
) -> Option<windows::Win32::UI::Accessibility::IUIAutomationElement> {
    use windows::Win32::System::Variant::VariantClear;
    use windows::Win32::UI::Accessibility::TreeScope_Descendants;
    let mut val = variant_bstr(value);
    let cond = uia.CreatePropertyCondition(prop, &val);
    let _ = VariantClear(&mut val);
    cond.ok()
        .and_then(|c| el.FindFirst(TreeScope_Descendants, &c).ok())
}

#[derive(Clone, Copy)]
struct ClickScope {
    host: HWND,
    pane: HWND,
    hwnd: HWND,
    pid: u32,
}

fn allow_post_click_release(
    cancel_active: bool,
    window_alive: bool,
    window_visible: bool,
    parent_unchanged: bool,
    still_active_embedded: bool,
) -> bool {
    cancel_active && window_alive && window_visible && parent_unchanged && still_active_embedded
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PostClickAction {
    cancel_mode: bool,
    button_up: bool,
    ok: bool,
}

fn decide_post_click_cleanup(
    cancel_active: bool,
    window_alive: bool,
    window_visible: bool,
    parent_unchanged: bool,
    still_active_embedded: bool,
) -> PostClickAction {
    if !window_alive {
        return PostClickAction {
            cancel_mode: false,
            button_up: false,
            ok: false,
        };
    }
    let ok = allow_post_click_release(
        cancel_active,
        window_alive,
        window_visible,
        parent_unchanged,
        still_active_embedded,
    );
    PostClickAction {
        cancel_mode: !parent_unchanged || !still_active_embedded || !window_visible,
        button_up: true,
        ok,
    }
}

// 向目标窗口异步投递客户区坐标点击（不移动用户物理鼠标指针），解决微信 4.x Qt UIA Invoke/Select 为空实现的问题。
unsafe fn post_client_click(
    target: HWND,
    br: windows::Win32::Foundation::RECT,
    cancel_gen: u64,
    scope: ClickScope,
) -> bool {
    if !focus_gen_active(cancel_gen)
        || br.right <= br.left
        || br.bottom <= br.top
        || IsWindow(target) == 0
        || IsWindowVisible(target) == 0
        || !is_active_embedded(scope.host, scope.pane, scope.hwnd, scope.pid)
    {
        return false;
    }
    let expected_parent = GetParent(target);
    let mut pt = POINT {
        x: (br.left + br.right) / 2,
        y: (br.top + br.bottom) / 2,
    };
    if ScreenToClient(target, &mut pt) == 0 {
        return false;
    }
    let mut cr = RECT::default();
    if GetClientRect(target, &mut cr) == 0
        || pt.x < 0
        || pt.y < 0
        || pt.x >= cr.right
        || pt.y >= cr.bottom
    {
        return false;
    }
    let lp = (((pt.y as u16) as usize) << 16 | (pt.x as u16) as usize) as isize;
    let mut pane_pt = POINT {
        x: (br.left + br.right) / 2,
        y: (br.top + br.bottom) / 2,
    };
    let recorded = if ScreenToClient(scope.pane, &mut pane_pt) != 0 {
        record_synth_click_at(
            scope.pane as usize,
            pane_pt.x,
            pane_pt.y,
            cancel_gen,
            GetTickCount64(),
        );
        Some((scope.pane as usize, pane_pt.x, pane_pt.y))
    } else {
        None
    };
    PostMessageW(target, WM_MOUSEMOVE, 0, lp);
    if PostMessageW(target, WM_LBUTTONDOWN, 1, lp) == 0 {
        if let Some((pane, x, y)) = recorded {
            clear_synth_click(pane, x, y, cancel_gen);
        }
        return false;
    }
    let slept_ok = sleep_until_cancel(25, cancel_gen);
    let cancel_active = slept_ok && focus_gen_active(cancel_gen);
    let window_alive = IsWindow(target) != 0;
    let window_visible = window_alive && IsWindowVisible(target) != 0;
    let parent_unchanged = window_alive && GetParent(target) == expected_parent;
    let still_active_embedded =
        window_alive && is_active_embedded(scope.host, scope.pane, scope.hwnd, scope.pid);
    let action = decide_post_click_cleanup(
        cancel_active,
        window_alive,
        window_visible,
        parent_unchanged,
        still_active_embedded,
    );
    if action.cancel_mode {
        PostMessageW(target, WM_CANCELMODE, 0, 0);
    }
    if action.button_up {
        PostMessageW(target, WM_LBUTTONUP, 0, lp);
    }
    if let Some((pane, x, y)) = recorded {
        clear_synth_click(pane, x, y, cancel_gen);
    }
    action.ok
}

unsafe fn activate_uia_element(
    scope: ClickScope,
    el: &windows::Win32::UI::Accessibility::IUIAutomationElement,
    cancel_gen: u64,
) -> bool {
    let hwnd = scope.hwnd;
    use windows::Win32::UI::Accessibility::{
        IUIAutomationInvokePattern, IUIAutomationLegacyIAccessiblePattern,
        IUIAutomationSelectionItemPattern, UIA_InvokePatternId, UIA_LegacyIAccessiblePatternId,
        UIA_SelectionItemPatternId,
    };
    if !focus_gen_active(cancel_gen) {
        return false;
    }
    let sel = el
        .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
        .ok();
    let is_selected = || {
        sel.as_ref()
            .and_then(|p| p.CurrentIsSelected().ok())
            .is_some_and(|b| b.as_bool())
    };
    if is_selected() {
        return true;
    }
    if !focus_gen_active(cancel_gen) {
        return false;
    }
    let invoked = el
        .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
        .ok()
        .is_some_and(|p| p.Invoke().is_ok());
    if invoked {
        // 真实微信 4.x Qt 的 Invoke/Select 对外返回 S_OK 但不切换会话，校验未选中则改走客户区坐标点击。
        if sel.is_some() {
            if !sleep_until_cancel(45, cancel_gen) {
                return false;
            }
            if is_selected() {
                return true;
            }
            if let Some(ref p) = sel {
                if !focus_gen_active(cancel_gen) {
                    return false;
                }
                let _ = p.Select();
                if !sleep_until_cancel(45, cancel_gen) {
                    return false;
                }
                if is_selected() {
                    return true;
                }
            }
            if let Ok(br) = el.CurrentBoundingRectangle() {
                if post_client_click(hwnd, br, cancel_gen, scope) {
                    return true;
                }
            }
        }
        return true;
    }
    if let Some(ref p) = sel {
        if !focus_gen_active(cancel_gen) {
            return false;
        }
        if p.Select().is_ok() {
            if !sleep_until_cancel(45, cancel_gen) {
                return false;
            }
            if is_selected() {
                return true;
            }
        }
    }
    if !focus_gen_active(cancel_gen) {
        return false;
    }
    if let Ok(br) = el.CurrentBoundingRectangle() {
        if post_client_click(hwnd, br, cancel_gen, scope) {
            return true;
        }
    }
    if !focus_gen_active(cancel_gen) {
        return false;
    }
    el.GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(UIA_LegacyIAccessiblePatternId)
        .ok()
        .is_some_and(|p| p.DoDefaultAction().is_ok())
}

unsafe fn is_active_embedded(host: HWND, pane: HWND, hwnd: HWND, pid: u32) -> bool {
    let mut cur_pid = 0;
    if GetWindowThreadProcessId(hwnd, &mut cur_pid) == 0
        || cur_pid != pid
        || IsHungAppWindow(hwnd) != 0
        || GetParent(hwnd) != pane
        || GetParent(pane) != host
        || IsWindowVisible(host) == 0
        || IsIconic(host) != 0
        || IsWindowVisible(pane) == 0
    {
        return false;
    }
    let mut r = RECT::default();
    if GetClientRect(pane, &mut r) == 0 || r.right <= 2 || r.bottom <= 2 {
        return false;
    }
    let mut pt = POINT {
        x: r.right / 2,
        y: r.bottom / 2,
    };
    ClientToScreen(pane, &mut pt) != 0
        && ScreenToClient(host, &mut pt) != 0
        && ChildWindowFromPointEx(host, pt, CWP_SKIPINVISIBLE) == pane
}

fn pack_screen_point(x: i32, y: i32) -> isize {
    (((y as i16 as u16) as usize) << 16 | (x as i16 as u16) as usize) as isize
}

fn is_wechat_chat_tab_name(name: &str) -> bool {
    let t = name.trim();
    t.starts_with("微信")
        || t.starts_with("聊天")
        || t.to_ascii_lowercase().starts_with("chats")
        || t.eq_ignore_ascii_case("wechat")
}

unsafe fn wechat_table_has_session_cells(
    uia: &windows::Win32::UI::Accessibility::IUIAutomation,
    table: &windows::Win32::UI::Accessibility::IUIAutomationElement,
) -> bool {
    let Ok(walker) = uia.ControlViewWalker() else {
        return false;
    };
    let mut cur = walker.GetFirstChildElement(table).ok();
    let mut checked = 0usize;
    while let Some(el) = cur {
        if checked >= 12 {
            break;
        }
        checked += 1;
        if el
            .CurrentClassName()
            .is_ok_and(|s| s == "mmui::ChatSessionCell")
        {
            return true;
        }
        cur = walker.GetNextSiblingElement(&el).ok();
    }
    false
}

unsafe fn ensure_wechat_session_list(
    uia: &windows::Win32::UI::Accessibility::IUIAutomation,
    root: &windows::Win32::UI::Accessibility::IUIAutomationElement,
    scope: ClickScope,
    cancel_gen: u64,
) -> Option<windows::Win32::UI::Accessibility::IUIAutomationElement> {
    let hwnd = scope.hwnd;
    use windows::Win32::System::Variant::VariantClear;
    use windows::Win32::UI::Accessibility::{
        TreeScope_Descendants, UIA_AutomationIdPropertyId, UIA_ClassNamePropertyId,
    };
    if !focus_gen_active(cancel_gen) {
        return None;
    }
    let has_valid_rect = |el: &windows::Win32::UI::Accessibility::IUIAutomationElement| {
        el.CurrentBoundingRectangle()
            .is_ok_and(|r| r.right > r.left && r.bottom > r.top)
    };
    let find_list = || {
        if !focus_gen_active(cancel_gen) {
            return None;
        }
        if let Some(list) = find_by_str_prop(uia, root, UIA_AutomationIdPropertyId, "session_list")
            .filter(&has_valid_rect)
        {
            return Some(list);
        }
        // 回退匹配 mmui::XTableView 时必须校验子项为 ChatSessionCell，避免误命中「发现」「通讯录」页的列表。
        let mut val = variant_bstr("mmui::XTableView");
        let cond = uia.CreatePropertyCondition(UIA_ClassNamePropertyId, &val);
        let _ = VariantClear(&mut val);
        let all = cond
            .ok()
            .and_then(|c| root.FindAll(TreeScope_Descendants, &c).ok())?;
        let len = all.Length().unwrap_or(0).min(8);
        for idx in 0..len {
            if !focus_gen_active(cancel_gen) {
                return None;
            }
            let Ok(table) = all.GetElement(idx) else {
                continue;
            };
            if has_valid_rect(&table) && wechat_table_has_session_cells(uia, &table) {
                return Some(table);
            }
        }
        None
    };
    if let Some(list) = find_list() {
        return Some(list);
    }
    if !focus_gen_active(cancel_gen) {
        return None;
    }
    // 当前可能停在发现/通讯录/收藏等非消息页，先点左侧「微信/聊天」导航项切回会话列表。
    let mut wr = RECT::default();
    if GetWindowRect(hwnd, &mut wr) == 0 {
        return None;
    }
    let max_x = wr.left + (100 * GetDpiForWindow(hwnd).clamp(96, 480) as i32 + 48) / 96;
    let mut val = variant_bstr("mmui::XTabBarItem");
    let cond = uia.CreatePropertyCondition(UIA_ClassNamePropertyId, &val);
    let _ = VariantClear(&mut val);
    let click_and_wait = |btn: &windows::Win32::UI::Accessibility::IUIAutomationElement,
                          br: windows::Win32::Foundation::RECT| {
        if !focus_gen_active(cancel_gen) {
            return None;
        }
        if !post_client_click(hwnd, br, cancel_gen, scope) {
            activate_uia_element(scope, btn, cancel_gen);
        }
        // 热态切页约 80ms，从离屏恢复略慢；按 40ms 步进轮询至多 320ms 等待 session_list 就绪。
        for _ in 0..8 {
            if !sleep_until_cancel(40, cancel_gen) {
                return None;
            }
            if let Some(list) = find_list() {
                return Some(list);
            }
        }
        None
    };
    if let Ok(all) = cond
        .ok()
        .and_then(|c| root.FindAll(TreeScope_Descendants, &c).ok())
        .ok_or(())
    {
        let len = all.Length().unwrap_or(0).min(12);
        let mut fallback = None;
        let mut best_y = i32::MAX;
        for idx in 0..len {
            if !focus_gen_active(cancel_gen) {
                return None;
            }
            let Ok(btn) = all.GetElement(idx) else {
                continue;
            };
            let Ok(br) = btn.CurrentBoundingRectangle() else {
                continue;
            };
            if br.right <= br.left || br.bottom <= br.top || br.left >= max_x {
                continue;
            }
            let name = btn.CurrentName().map(|s| s.to_string()).unwrap_or_default();
            if is_wechat_chat_tab_name(&name) {
                return click_and_wait(&btn, br);
            }
            if br.top < best_y {
                best_y = br.top;
                fallback = Some((btn, br));
            }
        }
        if let Some((btn, br)) = fallback {
            return click_and_wait(&btn, br);
        }
    }
    None
}

unsafe fn uia_is_selected(el: &windows::Win32::UI::Accessibility::IUIAutomationElement) -> bool {
    use windows::Win32::UI::Accessibility::{
        IUIAutomationSelectionItemPattern, UIA_SelectionItemPatternId,
    };
    el.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
        .ok()
        .and_then(|p| p.CurrentIsSelected().ok())
        .is_some_and(|b| b.as_bool())
}

unsafe fn focus_wechat_unread(
    uia: &windows::Win32::UI::Accessibility::IUIAutomation,
    scope: ClickScope,
    after_current: bool,
    last_pos: Option<usize>,
    templates: &mut Option<badge::Templates>,
    cancel_gen: u64,
) -> Option<usize> {
    let hwnd = scope.hwnd;
    if !focus_gen_active(cancel_gen) {
        return None;
    }
    let Ok(root) = uia.ElementFromHandle(windows::Win32::Foundation::HWND(hwnd)) else {
        return None;
    };
    let list = ensure_wechat_session_list(uia, &root, scope, cancel_gen)?;
    let Ok(list_rect) = list.CurrentBoundingRectangle() else {
        return None;
    };
    let Ok(walker) = uia.ControlViewWalker() else {
        return None;
    };
    let mut items = Vec::new();
    let mut cur = walker.GetFirstChildElement(&list).ok();
    while let Some(el) = cur {
        if !focus_gen_active(cancel_gen) {
            return None;
        }
        if items.len() >= 40 {
            break;
        }
        if let Ok(br) = el.CurrentBoundingRectangle() {
            if br.right > br.left
                && br.bottom > br.top
                && br.bottom > list_rect.top
                && br.top < list_rect.bottom
            {
                items.push((br.top, br, el.clone()));
            }
        }
        cur = walker.GetNextSiblingElement(&el).ok();
    }
    items.sort_by_key(|(top, _, _)| *top);

    let start_pos = if after_current {
        items
            .iter()
            .position(|(_, _, el)| uia_is_selected(el))
            .or(last_pos)
            .map(|p| p + 1)
            .unwrap_or(0)
    } else {
        0
    };

    let mut fallback_els = Vec::new();
    let mut fallback_pos = Vec::new();
    let mut fallback_rects = Vec::new();
    for (pos, (_, br, el)) in items.into_iter().enumerate().skip(start_pos) {
        if !focus_gen_active(cancel_gen) {
            return None;
        }
        let name = el.CurrentName().map(|s| s.to_string()).unwrap_or_default();
        match wechat_cell_status(&name) {
            WeChatCellStatus::Muted => continue,
            WeChatCellStatus::NormalUnread => {
                return activate_uia_element(scope, &el, cancel_gen).then_some(pos);
            }
            WeChatCellStatus::NormalRead => {
                let mut tl = POINT {
                    x: br.left,
                    y: br.top,
                };
                let mut rb = POINT {
                    x: br.right,
                    y: br.bottom,
                };
                if ScreenToClient(hwnd, &mut tl) != 0 && ScreenToClient(hwnd, &mut rb) != 0 {
                    fallback_els.push(el);
                    fallback_pos.push(pos);
                    fallback_rects.push((tl.x, tl.y, rb.x, rb.y));
                }
            }
        }
    }
    if fallback_rects.is_empty() || !focus_gen_active(cancel_gen) {
        return None;
    }
    let tmpl = templates.get_or_insert_with(|| badge::Templates::build());
    let idx = badge::find_wechat_badge_row(hwnd, scope.pid, &fallback_rects, tmpl)?;
    if !focus_gen_active(cancel_gen) {
        return None;
    }
    activate_uia_element(scope, &fallback_els[idx], cancel_gen).then_some(fallback_pos[idx])
}

unsafe fn focus_unread_with_retry(
    uia: &windows::Win32::UI::Accessibility::IUIAutomation,
    scope: ClickScope,
    after_current: bool,
    last_pos: Option<usize>,
    templates: &mut Option<badge::Templates>,
    cancel_gen: u64,
) -> Option<Option<usize>> {
    let delays: &[u64] = if after_current {
        &[30]
    } else {
        &[100, 180, 260]
    };
    for &delay_ms in delays {
        if !sleep_until_cancel(delay_ms, cancel_gen) {
            return Some(None); // 已被用户点击对话或新切号取消，立即中止
        }
        if !is_active_embedded(scope.host, scope.pane, scope.hwnd, scope.pid) {
            return Some(None); // 用户已切走或弹出，直接放弃不再回退
        }
        let found = focus_wechat_unread(uia, scope, after_current, last_pos, templates, cancel_gen);
        if let Some(pos) = found {
            return Some(Some(pos));
        }
        if !focus_gen_active(cancel_gen) {
            return Some(None);
        }
    }
    None
}

pub(crate) unsafe fn automation() -> Option<windows::Win32::UI::Accessibility::IUIAutomation> {
    use windows::core::Interface;
    use windows::Win32::{
        System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER},
        UI::Accessibility::{CUIAutomation, CUIAutomation8, IUIAutomation, IUIAutomation2},
    };
    let uia = CoCreateInstance::<_, IUIAutomation>(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
        .or_else(|_| CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER))
        .ok()?;
    if let Ok(options) = uia.cast::<IUIAutomation2>() {
        let _ = options.SetConnectionTimeout(650);
        let _ = options.SetTransactionTimeout(500);
    }
    Some(uia)
}

pub(crate) unsafe fn navigation_badge(
    uia: Option<&windows::Win32::UI::Accessibility::IUIAutomation>,
    tabs: &mut TabCache,
    job: &badge::Request,
    templates: &mut Option<badge::Templates>,
) -> Option<badge::Observation> {
    let (hwnd, pid) = (job.hwnd as HWND, job.pid);
    let value = uia.and_then(|api| tabs.read(api, job));
    if !job.allow_rail || matches!(value, Some(badge::Badge::Count(_))) {
        return value.map(badge::Observation::Tab);
    }
    // Qt's translucent profile popup covers part of the red counter. While
    // it is open a partial frame must not become a read receipt or a dot.
    let active = GetForegroundWindow();
    let mut foreground_pid = 0;
    if !active.is_null()
        && active != hwnd
        && GetWindowThreadProcessId(active, &mut foreground_pid) != 0
        && foreground_pid == pid
    {
        return None;
    }
    rail::visible_badge(hwnd, pid, templates)
        .map(badge::Observation::Rail)
        .or_else(|| value.map(badge::Observation::Tab))
}

pub fn account_worker(host: HWND) -> (SyncSender<UiaRequest>, Receiver<AccountResult>) {
    let owner = host as usize;
    let (tx, rx) = mpsc::sync_channel::<UiaRequest>(32);
    let (out_tx, out_rx) = mpsc::channel::<AccountResult>();
    desktop::spawn_worker(move || unsafe {
        use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
        // 空启动或没有任何可探测账号时，不加载 UI Automation 组件。
        let Ok(first) = rx.recv() else { return };
        let init = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let mut uia = automation();
        let mut templates: Option<badge::Templates> = None;
        let mut last_focused: std::collections::HashMap<(usize, u64), usize> =
            std::collections::HashMap::new();
        for job in std::iter::once(first).chain(rx) {
            if desktop::stopping() {
                break;
            }
            if uia.is_none() {
                uia = automation();
            }
            match job {
                UiaRequest::ProbeAccount {
                    id,
                    generation,
                    avatar_at,
                    allow_screen,
                    hwnd,
                    pid,
                    kind: Kind::WeChat,
                } => {
                    let hwnd_ptr = hwnd as HWND;
                    let mut cur_pid = 0;
                    if GetWindowThreadProcessId(hwnd_ptr, &mut cur_pid) == 0
                        || cur_pid != pid
                        || IsHungAppWindow(hwnd_ptr) != 0
                    {
                        continue;
                    }
                    if let Some((account, avatar)) = uia
                        .as_ref()
                        .and_then(|api| {
                            probe_account(api, hwnd_ptr, avatar_at.is_some(), allow_screen)
                        })
                        .or_else(|| {
                            if allow_screen && avatar_at.is_some() {
                                rail::avatar(hwnd_ptr, pid).map(|a| (None, Some(a)))
                            } else {
                                None
                            }
                        })
                    {
                        if out_tx
                            .send(AccountResult {
                                id,
                                generation,
                                avatar_at,
                                hwnd,
                                pid,
                                account,
                                avatar,
                            })
                            .is_ok()
                        {
                            PostMessageW(owner as _, ACCOUNT_READY, 0, 0);
                        }
                    }
                }
                UiaRequest::FocusUnread {
                    hwnd,
                    pid,
                    generation,
                    cancel_gen,
                    kind: Kind::WeChat,
                    pane,
                    after_current,
                } => {
                    if !focus_gen_active(cancel_gen) {
                        continue;
                    }
                    let Some(ref uia) = uia else {
                        continue;
                    };
                    let prev = last_focused.get(&(hwnd, generation)).copied();
                    match focus_unread_with_retry(
                        uia,
                        ClickScope {
                            host: owner as HWND,
                            pane: pane as HWND,
                            hwnd: hwnd as HWND,
                            pid,
                        },
                        after_current,
                        prev,
                        &mut templates,
                        cancel_gen,
                    ) {
                        Some(Some(pos)) => {
                            last_focused.insert((hwnd, generation), pos);
                        }
                        Some(None) => {}
                        None => {
                            last_focused.remove(&(hwnd, generation));
                            if after_current && focus_gen_active(cancel_gen) {
                                PostMessageW(
                                    owner as _,
                                    NEXT_UNREAD_MISS,
                                    hwnd,
                                    generation as isize,
                                );
                            }
                        }
                    }
                }
            }
        }
        drop(uia);
        if init {
            CoUninitialize();
        }
    });
    (tx, out_rx)
}

#[test]
fn identity_region_rejects_chat_columns_and_invalid_bounds() {
    let fits = |left, top, width, height, dpi| valid_identity_region(left, top, width, height, dpi);
    assert!(fits(12, 20, 40, 40, 96));
    assert!(fits(36, 64, 80, 80, 192));
    assert!(!fits(154, 20, 40, 40, 96));
    assert!(!fits(12, 216, 40, 40, 96));
    assert!(!fits(-1, 20, 40, 40, 96));
    assert!(!fits(12, 20, 12, 40, 96));
    assert!(!fits(i32::MAX, 20, 40, 40, 96));
}

#[test]
fn identity_region_scales_with_per_monitor_dpi() {
    for dpi in [96, 120, 144, 192, 240, 288, 336, 384, 480, 768] {
        let px = |dip| (dip * dpi + 48) / 96;
        let side = px(48);
        assert!(valid_identity_region(px(10), px(18), side, side, dpi));
        assert!(!valid_identity_region(px(100), px(18), side, side, dpi));
        assert!(!valid_identity_region(px(10), px(130), side, side, dpi));
        assert!(!valid_identity_region(px(10), px(18), px(8), px(8), dpi));
    }
    assert!(!valid_identity_region(0, 0, 640, 640, 768));
    assert!(!valid_identity_region(0, 0, 40, 40, i32::MAX));
}

#[test]
fn sidebar_uses_note_then_verified_nickname_then_number() {
    let nickname = account_nickname(Some("wechat:account: 工作微信 🪴 "));
    assert_eq!(nickname, Some("工作微信 🪴"));
    assert_eq!(display_name("主号", nickname, 3), "主号");
    assert_eq!(display_name("", nickname, 3), "工作微信 🪴");
    assert_eq!(display_name("  ", None, 3), "微信 3");
    assert_eq!(account_nickname(None), None);
    for invalid in [
        "other:account:Alice",
        "wechat:account:  ",
        "wechat:account:A\nB",
    ] {
        assert_eq!(account_nickname(Some(invalid)), None);
    }
}

#[test]
fn simultaneous_unread_sources_do_not_cancel_each_other() {
    use badge::{Badge, Observation::*};
    let mut a = crate::test_client(1);
    a.embedded = Some(Embedded {
        pane: null_mut(),
        surface: null_mut(),
        parked: false,
        attached_at: 0,
        orig_parent: null_mut(),
        was_visible: false,
        placement: WINDOWPLACEMENT::default(),
        style: 0,
        exstyle: 0,
        last_screen_pos: Cell::new(None),
    });
    a.observe(Rail(Badge::Dot));
    assert!(!a.unread() && a.pending.is_none());
    assert_eq!(crate::ui::ItemView::from(&a).status, "微信 · 已接入");
    a.set_count(3);
    a.acknowledge();
    assert!(
        !a.observe(Tab(Badge::Count(3))).1,
        "same number is not new mail"
    );
    assert!(a.pending.is_none());
    let row = crate::ui::ItemView::from(&a);
    assert_eq!(row.status, "微信 · 已接入");
    assert_eq!(row.count, 3);
    a.set_count(0);
    assert!(a.unread() && a.pending.is_none());
    a.observe(Tab(Badge::None));
    assert!(!a.unread() && a.pending.is_none());
    a.observe(Print(Badge::Count(1)));
    assert!(a.observe(Print(Badge::Count(2))).1);
    a.observe(MissingTab);
    assert_eq!(a.unread_count(), 2);
    assert!(a.pending.is_some());
    a.observe(Print(Badge::Dot));
    assert_eq!(a.unread_count(), 2);
    a.acknowledge();
    assert!(
        !a.observe(Print(Badge::Count(2))).1,
        "OCR recovery is not new mail"
    );
    assert!(a.pending.is_none());
    a.observe(Print(Badge::Dot));
    a.observe(Print(Badge::Dot));
    assert!(!a.unread() && a.pending.is_none());
    a.observe(Rail(Badge::Count(2)));
    a.acknowledge();
    a.set_count(2);
    assert!(a.pending.is_none(), "late title repeats a visible count");
    a.set_count(3);
    assert!(a.pending.is_some());
}

#[test]
fn avatar_circle_extraction_fills_wechat() {
    let (w, h) = (80usize, 80usize);
    // 1) 模拟微信 36x36 正方形头像 + 2px 导航栏底色 padding (38,37,37) + 4px 圆角
    let mut wx_buf = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let p = (y * w + x) * 4;
            wx_buf[p] = 38;
            wx_buf[p + 1] = 37;
            wx_buf[p + 2] = 37;
            wx_buf[p + 3] = 255;
        }
    }
    for y in 14..50 {
        for x in 14..50 {
            let (lx, ly) = (x - 14, y - 14);
            let corner = !(3..33).contains(&lx) && !(3..33).contains(&ly);
            if !corner {
                let p = (y * w + x) * 4;
                wx_buf[p] = (80 + lx * 4) as u8;
                wx_buf[p + 1] = (140 + ly * 2) as u8;
                wx_buf[p + 2] = 220;
            }
        }
    }
    // 传入带 2px 外边距的 40x40 按钮矩形 (12..52)
    let wx_out = extract_avatar(&wx_buf, w, h, 12, 12, 40, 40)
        .expect("wechat avatar should extract")
        .circle(80);
    // 检查内切圆边缘（r=37）不含导航栏灰底
    let mut nav_leaks = 0;
    for deg in (0..360).step_by(10) {
        let rad = (deg as f32).to_radians();
        let x = (40.0 + 36.5 * rad.cos()).round() as usize;
        let y = (40.0 + 36.5 * rad.sin()).round() as usize;
        let p = (y * 80 + x) * 4;
        if wx_out[p + 2] < 120 {
            nav_leaks += 1;
        }
    }
    assert_eq!(nav_leaks, 0, "wechat circular fill leaked nav background");

    assert!(extract_avatar(&wx_buf, w, h, usize::MAX, 0, 40, 40).is_none());
}

#[test]
fn unread_session_filtering_rules() {
    assert!(parse_unread_label("1条未读"));
    assert!(parse_unread_label("99+条未读"));
    assert!(parse_unread_label("2条新消息"));
    assert!(parse_unread_label("3 unread"));
    assert!(parse_unread_label("1 unread message"));
    assert!(!parse_unread_label("0条未读"));
    assert!(!parse_unread_label("[3条] 通知内容"));
    assert!(!parse_unread_label("明天开会未读"));

    assert_eq!(
        wechat_cell_status("工作群\n[4条] 收到\n11:22\n消息免打扰\n"),
        WeChatCellStatus::Muted
    );
    assert_eq!(
        wechat_cell_status("通知群\n2条未读\n11:22\n消息免打扰"),
        WeChatCellStatus::Muted
    );
    assert_eq!(
        wechat_cell_status("Alice\n2条未读\n你好\n11:23"),
        WeChatCellStatus::NormalUnread
    );
    // 服务号摘要带 [3条] 但无独立未读行，交由后续头像红数字角标判定，避免误切纯红点服务号。
    assert_eq!(
        wechat_cell_status("服务号\n[3条] 账单提醒\n00:03"),
        WeChatCellStatus::NormalRead
    );

    assert!(is_wechat_chat_tab_name("微信"));
    assert!(is_wechat_chat_tab_name("微信 3"));
    assert!(is_wechat_chat_tab_name("微信(99+)"));
    assert!(is_wechat_chat_tab_name("聊天 1"));
    assert!(is_wechat_chat_tab_name("Chats (2)"));
    assert!(is_wechat_chat_tab_name("WeChat"));
    assert!(!is_wechat_chat_tab_name("通讯录"));
    assert!(!is_wechat_chat_tab_name("发现"));

    for (x, y) in [(589, 184), (3225, 674), (-1920, -40), (0, 0)] {
        let lp = pack_screen_point(x, y);
        assert_eq!((lp & 0xffff) as i16 as i32, x);
        assert_eq!(((lp >> 16) & 0xffff) as i16 as i32, y);
    }
}

#[test]
fn nonblocking_window_count_reads_titles_accurately() {
    unsafe {
        let w = CreateWindowExW(
            0,
            w!("STATIC"),
            w!("微信"),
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
        for (title, expected) in [
            ("微信", Some(0)),
            ("[18] 微信", Some(18)),
            ("WeChat (3)", Some(3)),
            ("微信（99+）", Some(100)),
            ("微信登录", None),
        ] {
            let t = wide(title);
            assert_ne!(SetWindowTextW(w, t.as_ptr()), 0);
            assert_eq!(window_count(w), expected, "title={title}");
        }
        DestroyWindow(w);
    }
}

#[cfg(test)]
static CLICK_TEST_LOCK: Mutex<()> = Mutex::new(());

#[test]
fn pane_focus_and_post_click_release_guards() {
    let _serial = CLICK_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // 焦点已在子窗、等于 child、模态打开或拖动期间均不抢焦；正常点击首次获焦仍放行。
    assert!(should_focus_on_pane_click(false, false, false, false));
    assert!(!should_focus_on_pane_click(false, false, true, false));
    assert!(!should_focus_on_pane_click(false, false, false, true));
    assert!(!should_focus_on_pane_click(true, false, false, false));
    assert!(!should_focus_on_pane_click(false, true, false, false));

    // post_client_click 投递 WM_LBUTTONUP 前五项复查及 DOWN 后配对释放决策。
    assert!(allow_post_click_release(true, true, true, true, true));
    assert!(!allow_post_click_release(false, true, true, true, true));
    assert!(!allow_post_click_release(true, false, true, true, true));
    assert!(!allow_post_click_release(true, true, false, true, true));
    assert!(!allow_post_click_release(true, true, true, false, true));
    assert!(!allow_post_click_release(true, true, true, true, false));
    assert_eq!(
        decide_post_click_cleanup(true, true, true, true, true),
        PostClickAction {
            cancel_mode: false,
            button_up: true,
            ok: true,
        }
    );
    assert_eq!(
        decide_post_click_cleanup(false, true, true, true, true),
        PostClickAction {
            cancel_mode: false,
            button_up: true,
            ok: false,
        }
    );
    for (visible, parent_ok, embedded_ok) in [
        (false, true, true),
        (true, false, true),
        (true, true, false),
    ] {
        assert_eq!(
            decide_post_click_cleanup(true, true, visible, parent_ok, embedded_ok),
            PostClickAction {
                cancel_mode: true,
                button_up: true,
                ok: false,
            }
        );
    }
    assert_eq!(
        decide_post_click_cleanup(false, false, false, false, false),
        PostClickAction {
            cancel_mode: false,
            button_up: false,
            ok: false,
        }
    );

    // 自发合成点击严格受 cancel_gen、80ms TTL、物理主键未按下与返回清理约束，不误吞真实用户点击。
    record_synth_click_at(100, 50, 80, 7, 1000);
    assert!(!take_matching_synth_click_at(200, 50, 80, 1010, 7, false));
    assert!(!take_matching_synth_click_at(100, 60, 80, 1010, 7, false));
    assert!(!take_matching_synth_click_at(100, 50, 80, 1010, 7, true));
    assert!(take_matching_synth_click_at(100, 51, 79, 1050, 7, false));
    assert!(!take_matching_synth_click_at(100, 51, 79, 1060, 7, false));
    record_synth_click_at(100, 50, 80, 7, 1000);
    assert!(!take_matching_synth_click_at(100, 50, 80, 1010, 8, false));
    record_synth_click_at(100, 50, 80, 7, 1000);
    assert!(!take_matching_synth_click_at(
        100,
        50,
        80,
        1000 + SYNTH_CLICK_TTL_MS + 1,
        7,
        false
    ));
    record_synth_click_at(100, 50, 80, 7, 1000);
    clear_synth_click(100, 50, 80, 8);
    assert!(take_matching_synth_click_at(100, 50, 80, 1010, 7, false));
    record_synth_click_at(100, 50, 80, 7, 1000);
    clear_synth_click(100, 50, 80, 7);
    assert!(!take_matching_synth_click_at(100, 50, 80, 1010, 7, false));
}

#[test]
fn post_client_click_pairs_button_up_on_normal_and_cancel_paths() {
    let _serial = CLICK_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        let host = CreateWindowExW(
            0,
            w!("STATIC"),
            null(),
            WS_POPUP | WS_VISIBLE | WS_CLIPCHILDREN,
            0,
            0,
            240,
            240,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        let pane = CreateWindowExW(
            0,
            w!("STATIC"),
            null(),
            WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN,
            0,
            0,
            200,
            200,
            host,
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        let child = CreateWindowExW(
            0,
            w!("STATIC"),
            null(),
            WS_CHILD | WS_VISIBLE,
            0,
            0,
            200,
            200,
            pane,
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        let mut rect = RECT::default();
        GetWindowRect(child, &mut rect);
        let br = windows::Win32::Foundation::RECT {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        };
        let scope = ClickScope {
            host,
            pane,
            hwnd: child,
            pid: GetCurrentProcessId(),
        };
        let drain_msgs = |w: HWND| -> Vec<u32> {
            let mut out = Vec::new();
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, w, 0, 0, PM_REMOVE) != 0 {
                if matches!(
                    msg.message,
                    WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_CANCELMODE
                ) {
                    out.push(msg.message);
                }
            }
            out
        };

        // 1) 正常放行：MOVE -> DOWN -> UP，返回 true，且退出时清理 SYNTH_CLICK 槽位。
        let g1 = cancel_focus_unread();
        assert!(post_client_click(child, br, g1, scope));
        assert_eq!(
            drain_msgs(child),
            vec![WM_MOUSEMOVE, WM_LBUTTONDOWN, WM_LBUTTONUP]
        );
        assert!(SYNTH_CLICK.lock().unwrap().is_none());

        // 2) DOWN 后 cancel_gen 失效：仍配对补发 UP 且返回 false，并清理 SYNTH_CLICK 槽位。
        let g2 = cancel_focus_unread();
        let canceller = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(5));
            cancel_focus_unread();
        });
        assert!(!post_client_click(child, br, g2, scope));
        canceller.join().unwrap();
        assert_eq!(
            drain_msgs(child),
            vec![WM_MOUSEMOVE, WM_LBUTTONDOWN, WM_LBUTTONUP]
        );
        assert!(SYNTH_CLICK.lock().unwrap().is_none());

        // 3) 窗口销毁后：不发无效消息并返回 false。
        DestroyWindow(host);
        let g3 = cancel_focus_unread();
        assert!(!post_client_click(child, br, g3, scope));
    }
}
