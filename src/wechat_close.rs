use super::*;
use windows_sys::Win32::UI::Controls::{DRAWITEMSTRUCT, ODS_HOTLIGHT, ODS_SELECTED};
use windows_sys::Win32::UI::Shell::{
    DefSubclassProc, GetWindowSubclass, RemoveWindowSubclass, SetWindowSubclass,
};

const HOVER: usize = 1;
const PRESSED: usize = 2;

unsafe fn update(button: HWND, state: usize) {
    SetWindowSubclass(button, Some(mouse), ui::WIN_CLOSE, state);
    InvalidateRect(button, null(), 0);
}

// Keep native keyboard/BM_CLICK semantics, but take mouse capture without
// letting BUTTON move keyboard focus away from the current conversation.
unsafe extern "system" fn mouse(
    button: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    state: usize,
) -> LRESULT {
    let inside = || {
        let mut rect = RECT::default();
        GetClientRect(button, &mut rect) != 0
            && PtInRect(
                &rect,
                POINT {
                    x: lp as i16 as i32,
                    y: (lp >> 16) as i16 as i32,
                },
            ) != 0
    };
    match msg {
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK if inside() => {
            SetCapture(button);
            if GetCapture() == button {
                update(button, PRESSED | HOVER);
            }
            return 0;
        }
        WM_MOUSEMOVE => {
            let hot = inside();
            if hot != (state & HOVER != 0) {
                if hot {
                    TrackMouseEvent(&mut TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as _,
                        dwFlags: TME_LEAVE,
                        hwndTrack: button,
                        dwHoverTime: 0,
                    });
                }
                update(button, (state & PRESSED) | usize::from(hot));
            }
            return 0;
        }
        WM_MOUSELEAVE => update(button, state & PRESSED),
        WM_CAPTURECHANGED | WM_CANCELMODE => update(button, 0),
        WM_SHOWWINDOW if wp == 0 => {
            if GetCapture() == button {
                ReleaseCapture();
            }
            update(button, 0);
        }
        WM_LBUTTONUP if state & PRESSED != 0 => {
            let clicked = GetCapture() == button && inside();
            if GetCapture() == button {
                ReleaseCapture();
            }
            update(button, 0);
            if clicked {
                PostMessageW(
                    GetParent(button),
                    WM_COMMAND,
                    ui::WIN_CLOSE,
                    button as isize,
                );
            }
            return 0;
        }
        WM_NCDESTROY => {
            RemoveWindowSubclass(button, Some(mouse), id);
        }
        _ => {}
    }
    DefSubclassProc(button, msg, wp, lp)
}

// Read one neutral title-bar pixel, never an overlapping application's surface.
unsafe fn title_color(button: HWND, host: HWND) -> Option<u32> {
    let mut p = POINT { x: -4, y: 5 };
    if ClientToScreen(button, &mut p) == 0 {
        return None;
    }
    let neighbor = WindowFromPoint(p);
    if neighbor.is_null() || neighbor == host || GetAncestor(neighbor, GA_ROOT) != host {
        return None;
    }
    let dc = GetDC(null_mut());
    if dc.is_null() {
        return None;
    }
    let color = GetPixel(dc, p.x, p.y);
    ReleaseDC(null_mut(), dc);
    let channels = [color & 255, (color >> 8) & 255, (color >> 16) & 255];
    (color != CLR_INVALID && channels.iter().max()? - channels.iter().min()? <= 16).then_some(color)
}

// 旧版 WeChatMainWndForPC 的标题栏布局不同，不覆盖其按钮。
pub(super) unsafe fn is_qt(hwnd: HWND) -> bool {
    let mut prefix = [0; 3];
    GetClassNameW(hwnd, prefix.as_mut_ptr(), prefix.len() as i32) == 2
        && prefix[..2] == [b'Q' as u16, b't' as u16]
}

// 仅在微信兼容模式使用宿主自己的关闭按钮。保持微信主窗和渲染子窗不变；
// 复用 WIN_CLOSE 命令，和管理器空态下的关闭按钮走同一条收起路径。
pub(super) unsafe fn place(host: HWND, area: RECT, show: bool) {
    let mut button = GetDlgItem(host, ui::WIN_CLOSE as i32);
    if !show {
        if !button.is_null() {
            ShowWindow(button, SW_HIDE);
        }
        return;
    }
    if button.is_null() {
        button = CreateWindowExW(
            WS_EX_NOPARENTNOTIFY,
            w!("BUTTON"),
            w!("关闭 WeDock"),
            WS_CHILD | WS_CLIPSIBLINGS | BS_OWNERDRAW as u32,
            0,
            0,
            0,
            0,
            host,
            ui::WIN_CLOSE as HMENU,
            GetModuleHandleW(null()),
            null(),
        );
        if button.is_null() {
            return;
        }
        SetWindowSubclass(button, Some(mouse), ui::WIN_CLOSE, 0);
    }
    // 微信 4.x 标题栏每个按钮宽 44 DIP，高 32 DIP。左边的最大化按钮仍归微信。
    let dpi = GetDpiForWindow(host).max(96) as i32;
    let width = ui::scale(44, dpi);
    SetWindowPos(
        button,
        HWND_TOP,
        area.right - width,
        area.top,
        width,
        ui::scale(32, dpi),
        SWP_NOACTIVATE | SWP_SHOWWINDOW,
    );
}

pub(super) unsafe fn draw(host: HWND, lp: LPARAM) -> LRESULT {
    let item = &*(lp as *const DRAWITEMSTRUCT);
    if item.hwndItem != GetDlgItem(host, ui::WIN_CLOSE as i32) {
        return 0;
    }
    let dark = RENDER.with(|s| {
        s.try_borrow()
            .ok()
            .is_some_and(|r| r.as_ref().is_some_and(|r| r.view.dark))
    });
    let mut state = 0;
    GetWindowSubclass(item.hwndItem, Some(mouse), ui::WIN_CLOSE, &mut state);
    let hot = state & HOVER != 0 || item.itemState & (ODS_HOTLIGHT | ODS_SELECTED) != 0;
    let bg = if hot {
        ui::colorref(0xe5484d)
    } else if dark {
        0x252525
    } else {
        ui::colorref(0xf1f2f6)
    };
    let dc = item.hDC;
    let bg = if hot {
        bg
    } else {
        title_color(item.hwndItem, host).unwrap_or(bg)
    };
    let brush = CreateSolidBrush(bg);
    FillRect(dc, &item.rcItem, brush);
    DeleteObject(brush as _);
    let x = item.rcItem.right / 2;
    let y = item.rcItem.bottom / 2;
    let r = ui::scale(5, GetDpiForWindow(host).max(96) as i32);
    let pen = CreatePen(
        PS_SOLID,
        (r / 4).max(1),
        if hot || bg & 255 < 128 {
            0xffffff
        } else {
            0x484848
        },
    );
    let old = SelectObject(dc, pen as _);
    for d in [-1, 1] {
        MoveToEx(dc, x - r, y - r * d, null_mut());
        LineTo(dc, x + r, y + r * d);
    }
    SelectObject(dc, old);
    DeleteObject(pen as _);
    1
}
