// 整个测试在一个未切换到前台的新桌面执行。仅对子进程返回的窗口发送消息。
use std::{
    fs,
    mem::size_of,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    thread,
    time::{Duration, Instant},
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        Storage::Xps::PrintWindow,
        System::{
            LibraryLoader::*, StationsAndDesktops::*, SystemInformation::GetTickCount64,
            Threading::*,
        },
        UI::{
            Accessibility::NotifyWinEvent, HiDpi::*, Input::KeyboardAndMouse::*,
            WindowsAndMessaging::*,
        },
    },
};

fn utf(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

const MOCK_RESTORE: u32 = WM_APP + 1;
const MOCK_TRAY: u32 = WM_APP + 2;
const MOCK_MINIMIZE: u32 = WM_APP + 3;
const MOCK_MAXIMIZE: u32 = WM_APP + 4;
const MOCK_HIDE: u32 = WM_APP + 5;
const MOCK_NC_FRAME: u32 = WM_APP + 6;
const MOCK_ACTIVE_STATE: u32 = WM_APP + 7;
const MOCK_SUB_RENDER: u32 = WM_APP + 8;
const MOCK_ACCOUNT: u32 = WM_APP + 9;
const MOCK_SESSIONS: u32 = WM_APP + 10;
const MOCK_LAST_SESSION: u32 = WM_APP + 11;
const MOCK_MOVE_INFO: u32 = WM_APP + 12;
const MOCK_NCHITTEST_COUNT: u32 = WM_APP + 13;
const MOCK_CANCEL_COUNT: u32 = WM_APP + 16;
const MOCK_DELAY_POS: u32 = WM_APP + 17;
const MOCK_STALL: u32 = WM_APP + 300;

#[path = "desktop/bench.rs"]
mod bench;
#[path = "desktop/regressions.rs"]
mod regressions;
#[path = "desktop/wechat_compat.rs"]
mod wechat_compat;

#[test]
fn mock_window() {
    if std::env::current_exe().unwrap().file_name().unwrap() != "Weixin.exe" {
        return;
    }
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let inst = GetModuleHandleW(null());
        let class = w!("Qt51514QWindowIcon");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(mock_proc),
            hInstance: inst,
            lpszClassName: class,
            hbrBackground: GetStockObject(WHITE_BRUSH),
            ..Default::default()
        };
        assert_ne!(RegisterClassW(&wc), 0);
        let x = 40 + (std::process::id() % 130) as i32;
        let dpi = GetDpiForSystem() as i32;
        let hwnd = CreateWindowExW(
            0,
            class,
            w!("微信"),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            x,
            70,
            760 * dpi / 96,
            480 * dpi / 96,
            null_mut(),
            null_mut(),
            inst,
            null(),
        );
        assert!(!hwnd.is_null());
        // 相同标题、类名的扫码框，以及不同标题的辅助窗口都不能出现在列表。
        for (title, width) in [(w!("微信"), 290), (w!("辅助窗口"), 720)] {
            CreateWindowExW(
                0,
                class,
                title,
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                0,
                0,
                width,
                410,
                null_mut(),
                null_mut(),
                inst,
                null(),
            );
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

struct Process(PROCESS_INFORMATION);
impl Drop for Process {
    fn drop(&mut self) {
        unsafe {
            if WaitForSingleObject(self.0.hProcess, 500) != WAIT_OBJECT_0 {
                TerminateProcess(self.0.hProcess, 1);
                WaitForSingleObject(self.0.hProcess, 2000);
            }
            CloseHandle(self.0.hProcess);
        }
    }
}
unsafe fn spawn(path: &Path, args: &str, desktop: &str) -> Process {
    let mut desktop = utf(desktop);
    let si = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        lpDesktop: desktop.as_mut_ptr(),
        ..Default::default()
    };
    let mut pi = PROCESS_INFORMATION::default();
    let mut cmd = utf(&format!("\"{}\" {args}", path.display()));
    assert_ne!(
        CreateProcessW(
            null(),
            cmd.as_mut_ptr(),
            null(),
            null(),
            0,
            CREATE_NO_WINDOW,
            null(),
            null(),
            &si,
            &mut pi
        ),
        0,
        "{:?}",
        std::io::Error::last_os_error()
    );
    CloseHandle(pi.hThread);
    Process(pi)
}
fn wait_for(label: &str, mut check: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(8);
    while !check() {
        assert!(Instant::now() < end, "timeout: {label}");
        thread::sleep(Duration::from_millis(30));
    }
}
const QUERY_STATE: u32 = WM_APP + 10;
const QUERY_HIT_POINT: u32 = WM_APP + 11;
const QUERY_ITEM_CHAR: u32 = WM_APP + 12;

unsafe fn list_count(host: HWND) -> usize {
    send(host, QUERY_STATE, 0, 0)
}

unsafe fn active_idx(host: HWND) -> isize {
    send(host, QUERY_STATE, 1, 0) as isize
}

unsafe fn hit_pt(host: HWND, kind: usize, idx: isize) -> isize {
    send(host, QUERY_HIT_POINT, kind, idx) as isize
}

unsafe fn click_account(host: HWND, idx: usize) {
    let pt = hit_pt(host, 1, idx as isize);
    assert!(pt >= 0, "account {idx} missing hit point");
    send(host, WM_LBUTTONDOWN, 1, pt);
    send(host, WM_LBUTTONUP, 0, pt);
}

unsafe fn drag_account(host: HWND, from: usize, to: usize) {
    let p0 = hit_pt(host, 1, from as isize);
    let p1 = hit_pt(host, 1, to as isize);
    assert!(p0 >= 0 && p1 >= 0);
    send(host, WM_LBUTTONDOWN, 1, p0);
    send(host, WM_MOUSEMOVE, 1, p1);
    send(host, WM_LBUTTONUP, 0, p1);
}

unsafe fn item_name(host: HWND, idx: usize) -> String {
    let mut units = Vec::new();
    for pos in 0..128 {
        let ch = send(host, QUERY_ITEM_CHAR, idx, pos as isize) as u16;
        if ch == 0 {
            break;
        }
        units.push(ch);
    }
    String::from_utf16_lossy(&units)
}

unsafe fn find(process: &Process, cls: *const u16) -> HWND {
    let mut w = null_mut();
    let is_host = {
        let mut len = 0;
        while *cls.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(cls, len)) == "WeDock.Host"
    };
    wait_for("test window", || {
        w = null_mut();
        loop {
            w = FindWindowExW(null_mut(), w, cls, null());
            if w.is_null() {
                return false;
            }
            let mut pid = 0;
            GetWindowThreadProcessId(w, &mut pid);
            if pid == process.0.dwProcessId
                && (is_host
                    || (rect(w).right - rect(w).left > 500
                        && SendMessageW(w, WM_GETTEXTLENGTH, 0, 0) == 2))
            {
                return true;
            }
        }
    });
    w
}
unsafe fn rect(w: HWND) -> RECT {
    let mut r = RECT::default();
    assert_ne!(GetWindowRect(w, &mut r), 0);
    r
}
unsafe fn send(w: HWND, m: u32, wp: usize, lp: isize) -> usize {
    let mut result = 0;
    assert_ne!(
        SendMessageTimeoutW(w, m, wp, lp, SMTO_ABORTIFHUNG, 4000, &mut result),
        0,
        "message {m}"
    );
    result
}
unsafe fn focus(w: HWND) -> HWND {
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as _,
        ..Default::default()
    };
    GetGUIThreadInfo(GetWindowThreadProcessId(w, null_mut()), &mut info);
    info.hwndFocus
}
unsafe fn in_host(host: HWND, w: HWND) -> bool {
    let mut bounds = RECT::default();
    GetClientRect(host, &mut bounds);
    let mut origin = POINT::default();
    ClientToScreen(host, &mut origin);
    OffsetRect(&mut bounds, origin.x, origin.y);
    let mut overlap = RECT::default();
    if IsWindowVisible(w) == 0 || IntersectRect(&mut overlap, &bounds, &rect(w)) == 0 {
        return false;
    }
    let pt = POINT {
        x: (overlap.left + overlap.right) / 2 - origin.x,
        y: (overlap.top + overlap.bottom) / 2 - origin.y,
    };
    ChildWindowFromPointEx(host, pt, CWP_SKIPINVISIBLE) == GetParent(w)
}
unsafe fn capture_client(host: HWND) -> (i32, i32, Vec<u32>) {
    let mut r = RECT::default();
    GetClientRect(host, &mut r);
    let (w, h) = (r.right, r.bottom);
    let dc = CreateCompatibleDC(null_mut());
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
    assert!(!bmp.is_null());
    let old = SelectObject(dc, bmp);
    PrintWindow(host, dc, 1);
    GdiFlush();
    let pixels = std::slice::from_raw_parts(bits as *const u32, (w * h) as usize).to_vec();
    SelectObject(dc, old);
    DeleteObject(bmp);
    DeleteDC(dc);
    (w, h, pixels)
}

unsafe fn client_box(host: HWND, child: HWND) -> RECT {
    let mut r = rect(child);
    let mut tl = POINT {
        x: r.left,
        y: r.top,
    };
    let mut br = POINT {
        x: r.right,
        y: r.bottom,
    };
    ScreenToClient(host, &mut tl);
    ScreenToClient(host, &mut br);
    r.left = tl.x;
    r.top = tl.y;
    r.right = br.x;
    r.bottom = br.y;
    r
}

fn near_rgb(px: u32, rgb: u32, tol: u8) -> bool {
    let [b, g, r, _] = px.to_le_bytes();
    let er = ((rgb >> 16) & 255) as u8;
    let eg = ((rgb >> 8) & 255) as u8;
    let eb = (rgb & 255) as u8;
    r.abs_diff(er) <= tol && g.abs_diff(eg) <= tol && b.abs_diff(eb) <= tol
}

fn frame_output_dir() -> Option<PathBuf> {
    let val = std::env::var_os("WEDOCK_TEST_FRAMES")?;
    let s = val.to_string_lossy();
    let trimmed = s.trim();
    if trimmed.is_empty() || trimmed == "0" {
        return None;
    }
    if trimmed == "1" || trimmed.eq_ignore_ascii_case("true") {
        Some(PathBuf::from("work"))
    } else {
        Some(PathBuf::from(trimmed))
    }
}

unsafe fn write_bmp_from_window(host: HWND, name: &str, client_only: bool) {
    let Some(dir) = frame_output_dir() else {
        return;
    };
    let _ = fs::create_dir_all(&dir);
    let mut r = RECT::default();
    if client_only {
        GetClientRect(host, &mut r);
    } else {
        GetWindowRect(host, &mut r);
        r.right -= r.left;
        r.bottom -= r.top;
        r.left = 0;
        r.top = 0;
    }
    if r.right <= 0 || r.bottom <= 0 {
        return;
    }
    write_bitmap(&dir.join(format!("{name}.bmp")), r, |dc| {
        assert_ne!(PrintWindow(host, dc, if client_only { 1 } else { 0 }), 0);
    });
}

unsafe fn write_bitmap(path: &Path, r: RECT, paint: impl FnOnce(HDC)) {
    let dc = CreateCompatibleDC(null_mut());
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as _,
            biWidth: r.right,
            biHeight: -r.bottom,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = null_mut();
    let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    assert!(!bmp.is_null());
    let old = SelectObject(dc, bmp);
    paint(dc);
    GdiFlush();
    let mut file = Vec::new();
    let len = (r.right * r.bottom * 4) as u32;
    file.extend_from_slice(b"BM");
    for x in [
        54 + len,
        0u32,
        54,
        40,
        r.right as u32,
        (-r.bottom) as u32,
        0x200001,
        0,
        len,
        0,
        0,
        0,
        0,
    ] {
        file.extend_from_slice(&x.to_le_bytes());
    }
    file.extend_from_slice(std::slice::from_raw_parts(bits as *const u8, len as usize));
    fs::write(path, file).unwrap();
    SelectObject(dc, old);
    DeleteObject(bmp);
    DeleteDC(dc);
}

unsafe fn frame(host: HWND, name: &str) {
    write_bmp_from_window(host, name, true);
}

unsafe fn frame_window(host: HWND, name: &str) {
    write_bmp_from_window(host, name, false);
}

fn write_auto_attach_disabled(exe: &Path) {
    fs::write(
        exe.with_extension("json"),
        r#"{"auto_attach_authorized": false, "auto_check_update": false}"#,
    )
    .unwrap();
}

fn test_desktop(tag: &str, test: impl FnOnce(&Path, &Path, &str)) {
    unsafe {
        let label = format!("WeDockTest-{tag}-{}", std::process::id());
        let desktop = CreateDesktopW(utf(&label).as_ptr(), null(), null(), 0, GENERIC_ALL, null());
        assert!(
            !desktop.is_null(),
            "desktop: {:?}",
            std::io::Error::last_os_error()
        );
        let old = GetThreadDesktop(GetCurrentThreadId());
        assert_ne!(SetThreadDesktop(desktop), 0);
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let dir = PathBuf::from("work").join(&label);
        fs::create_dir_all(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        let exe = dir.join("WeDock.exe");
        let mock = dir.join("Weixin.exe");
        fs::copy(env!("CARGO_BIN_EXE_WeDock"), &exe).unwrap();
        fs::copy(std::env::current_exe().unwrap(), &mock).unwrap();
        // Even a stalled fixture must not trigger the delayed update check.
        let config = exe.with_extension("json");
        fs::write(&config, r#"{"auto_check_update":false}"#).unwrap();
        test(&exe, &mock, &label);
        if config.exists() {
            fs::remove_file(config).unwrap();
        }
        fs::remove_file(exe).unwrap();
        fs::remove_file(mock).unwrap();
        fs::remove_dir(dir).unwrap();
        SetThreadDesktop(old);
        CloseDesktop(desktop);
    }
}

#[path = "desktop/add_flow.rs"]
mod add_flow;
#[path = "desktop/gallery.rs"]
mod gallery;
#[path = "desktop/identity.rs"]
mod identity;
#[path = "desktop/interaction.rs"]
mod interaction;
#[path = "desktop/lifecycle.rs"]
mod lifecycle;
#[path = "desktop/rail_flow.rs"]
mod rail_flow;
#[path = "desktop/windows.rs"]
mod windows;
include!("desktop/mock.rs");
