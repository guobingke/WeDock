use super::*;

pub(crate) unsafe fn monitor_dpi(mon: HMONITOR, fallback: i32) -> i32 {
    let (mut x, mut y) = (0, 0);
    if GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut x, &mut y) == 0 && (48..=960).contains(&x) {
        x as i32
    } else {
        fallback
    }
}

// Keep the surface outside the virtual desktop, nearest to the host's monitor.
// On single-monitor systems keep the previous left-edge placement.
fn outside(screen: RECT, host: RECT, width: i32, height: i32) -> (i32, i32) {
    let center_x = host.left + (host.right - host.left - width) / 2;
    let center_y = host.top + (host.bottom - host.top - height) / 2;
    let options = [
        (host.left - screen.left, screen.left - width - 64, center_y),
        (screen.right - host.right, screen.right + 64, center_y),
        (host.top - screen.top, center_x, screen.top - height - 64),
        (screen.bottom - host.bottom, center_x, screen.bottom + 64),
    ];
    let (_, x, y) = options
        .into_iter()
        .min_by_key(|v| v.0)
        .unwrap_or(options[0]);
    (x, y)
}

pub(crate) unsafe fn parking_origin(host: HWND, width: i32, height: i32) -> (i32, i32) {
    let left = GetSystemMetrics(SM_XVIRTUALSCREEN);
    let top = GetSystemMetrics(SM_YVIRTUALSCREEN);
    let screen = RECT {
        left,
        top,
        right: left + GetSystemMetrics(SM_CXVIRTUALSCREEN),
        bottom: top + GetSystemMetrics(SM_CYVIRTUALSCREEN),
    };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as _,
        ..Default::default()
    };
    let mon = MonitorFromWindow(host, MONITOR_DEFAULTTONEAREST);
    let target = if GetMonitorInfoW(mon, &mut info) != 0 {
        info.rcMonitor
    } else {
        screen
    };
    outside(screen, target, width, height)
}

#[test]
fn parked_surface_stays_beside_the_host_monitor() {
    let screen = RECT {
        left: -1920,
        top: 0,
        right: 2560,
        bottom: 1440,
    };
    let primary = RECT { left: 0, ..screen };
    let left = RECT {
        right: 0,
        bottom: 1080,
        ..screen
    };
    assert_eq!(outside(screen, primary, 800, 600), (2624, 420));
    assert_eq!(outside(screen, left, 800, 600), (-2784, 240));
    assert_eq!(outside(primary, primary, 800, 600), (-864, 420));
    let middle = RECT {
        left: 0,
        right: 1280,
        ..screen
    };
    let (x, y) = outside(screen, middle, 700, 500);
    assert!(x >= middle.left && x + 700 <= middle.right && y + 500 < screen.top);
}
