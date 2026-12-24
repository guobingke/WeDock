//! Intercept only a plain Esc while the embedded Qt main window owns focus.
//! Letting Qt hide itself and then restoring just WS_VISIBLE can leave the
//! hardware renderer frozen. Close the host instead, as the title-bar X does.
use super::*;
use std::cell::Cell;

const ID: i32 = 0x5744;

thread_local! {
    // Window activation can re-enter winproc while App is already borrowed.
    static OWNER: Cell<Option<(HWND, HWND)>> = const { Cell::new(None) };
}

pub(super) unsafe fn release(host: HWND) {
    if OWNER.get().is_some_and(|(owner, _)| owner == host)
        && (UnregisterHotKey(host, ID) != 0
            || GetLastError() == ERROR_HOTKEY_NOT_REGISTERED
            || IsWindow(host) == 0)
    {
        OWNER.set(None);
    }
}

pub(super) fn leaving(m: u32, wp: usize) -> bool {
    match m {
        WM_ACTIVATE => wp as u16 == WA_INACTIVE as u16,
        WM_ACTIVATEAPP | WM_SHOWWINDOW | WM_ENABLE => wp == 0,
        WM_SIZE => wp == SIZE_MINIMIZED as usize,
        WM_ENTERMENULOOP | WM_ENTERSIZEMOVE | WM_DESTROY | WM_CANCELMODE => true,
        _ => false,
    }
}

pub(super) fn refresh(m: u32, wp: usize) -> bool {
    match m {
        WM_TIMER => wp == BADGE_TIMER,
        CLIENT_EVENT => matches!(
            wp as u32,
            EVENT_OBJECT_FOCUS
                | EVENT_SYSTEM_FOREGROUND
                | EVENT_OBJECT_HIDE
                | EVENT_OBJECT_SHOW
                | EVENT_SYSTEM_CAPTURESTART
                | EVENT_SYSTEM_CAPTUREEND
        ),
        WM_COMMAND
        | WM_ACTIVATE
        | WM_SETFOCUS
        | WM_SHOWWINDOW
        | WM_SIZE
        | WM_ENABLE
        | WM_EXITSIZEMOVE
        | WM_EXITMENULOOP
        | WM_KEYDOWN
        | WM_LBUTTONDOWN
        | WM_LBUTTONUP
        | desktop::TRAY
        | client::PANE_CLICK
        | client::PANE_INPUT
        | MODAL_TRIGGER => true,
        _ => false,
    }
}

unsafe fn target(app: &App) -> Option<HWND> {
    let host = app.host;
    let foreground = GetForegroundWindow();
    // An isolated test desktop has no foreground window. Its mock explicitly
    // opts in to using the active window of its own input queue instead.
    #[cfg(feature = "desktop-tests")]
    let foreground = if foreground.is_null() && !GetPropW(host, w!("WeDock.Test.Escape")).is_null()
    {
        GetActiveWindow()
    } else {
        foreground
    };
    if foreground != host
        || app.modal_open
        || app.pending_modal.is_some()
        || app.resizing
        || app.keyboard_focus
        || app.client_drag.is_some()
        || app.drag_start.is_some()
        || IsWindowVisible(host) == 0
        || IsIconic(host) != 0
        || IsWindowEnabled(host) == 0
        || GetLastActivePopup(host) != host
    {
        return None;
    }
    let c = app.current()?;
    let pane = c.embedded.as_ref()?.pane;
    let mut gui = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as _,
        ..Default::default()
    };
    if !app.settings.low_interference(c.kind)
        || c.parked()
        || GetGUIThreadInfo(GetWindowThreadProcessId(host, null_mut()), &mut gui) == 0
        || gui.hwndActive != host
        || gui.hwndFocus != c.hwnd
        || !gui.hwndCapture.is_null()
        || !gui.hwndMenuOwner.is_null()
        || !gui.hwndMoveSize.is_null()
        || GetParent(c.hwnd) != pane
        || GetParent(pane) != host
        || IsWindowVisible(c.hwnd) == 0
        || IsWindowEnabled(c.hwnd) == 0
        || !wechat_close::is_qt(c.hwnd)
        || !c.valid()
    {
        return None;
    }
    Some(c.hwnd)
}

pub(super) unsafe fn sync(app: &App) {
    let next = target(app).map(|client| (app.host, client));
    if OWNER.get() == next {
        return;
    }
    release(app.host);
    // Never replace another registration. On conflict, leave Esc to Windows.
    if next.is_some()
        && OWNER.get().is_none()
        && RegisterHotKey(app.host, ID, MOD_NOREPEAT, VK_ESCAPE as u32) != 0
    {
        OWNER.set(next);
    }
}

pub(super) unsafe fn take(app: &App, wp: usize, lp: isize) -> bool {
    if wp != ID as usize || (lp & !(MOD_NOREPEAT as isize)) != (VK_ESCAPE as isize) << 16 {
        return false;
    }
    let Some((host, client)) = OWNER.get() else {
        return false;
    };
    if host != app.host {
        return false;
    }
    release(host);
    target(app) == Some(client)
}
