use super::*;
use windows_sys::Win32::UI::Controls::{DRAWITEMSTRUCT, ODS_HOTLIGHT, ODS_SELECTED};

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
    let hot = item.itemState & (ODS_HOTLIGHT | ODS_SELECTED) != 0;
    let bg = if hot {
        0xe5484d
    } else if dark {
        0x252525
    } else {
        0xf1f2f6
    };
    let dc = item.hDC;
    let brush = CreateSolidBrush(ui::colorref(bg));
    FillRect(dc, &item.rcItem, brush);
    DeleteObject(brush as _);
    let x = item.rcItem.right / 2;
    let y = item.rcItem.bottom / 2;
    let r = ui::scale(5, GetDpiForWindow(host).max(96) as i32);
    let pen = CreatePen(
        PS_SOLID,
        (r / 4).max(1),
        if hot || dark { 0xffffff } else { 0x484848 },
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
