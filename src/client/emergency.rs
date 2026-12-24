use super::*;

// Win32 can dispatch WM_DESTROY or WM_ENDSESSION while APP is mutably
// borrowed. Keep only recovery metadata on the UI thread, never pointers
// into the live App / clients vector across a potentially reentrant call.
thread_local! {
    static BACKUPS: RefCell<HashMap<HWND, (u32, Embedded)>> = RefCell::new(HashMap::new());
}

pub(super) fn remember(hwnd: HWND, pid: u32, original: &Embedded) {
    BACKUPS.with(|entries| {
        entries.borrow_mut().insert(hwnd, (pid, original.clone()));
    });
}

pub(super) fn forget(hwnd: HWND) {
    BACKUPS.with(|entries| {
        if let Ok(mut entries) = entries.try_borrow_mut() {
            entries.remove(&hwnd);
        }
    });
}

fn responsive(hwnd: HWND, pid: u32, pane: HWND) -> bool {
    unsafe {
        let mut owner = 0;
        GetWindowThreadProcessId(hwnd, &mut owner) != 0
            && owner == pid
            && GetParent(hwnd) == pane
            && IsHungAppWindow(hwnd) == 0
            && SendMessageTimeoutW(
                hwnd,
                WM_NULL,
                0,
                0,
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                60,
                null_mut(),
            ) != 0
            && GetWindowThreadProcessId(hwnd, &mut owner) != 0
            && owner == pid
            && GetParent(hwnd) == pane
    }
}

pub(crate) fn restore_clients() {
    let _ = BACKUPS.try_with(|entries| {
        let Ok(mut entries) = entries.try_borrow_mut() else {
            return;
        };
        if entries.is_empty() {
            return;
        }
        cancel_focus_unread();
        // Unlike normal release(), don't abandon every healthy client if a
        // single window has stopped responding. Never destroy a foreign HWND.
        entries.retain(|&hwnd, (pid, original)| unsafe {
            if !responsive(hwnd, *pid, original.pane) {
                return true;
            }
            SetParent(hwnd, null_mut());
            if GetParent(hwnd) == original.pane {
                return true;
            }
            original.restore(hwnd);
            false
        });
    });
}

pub(crate) fn install_panic_recovery() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_clients();
        previous(info);
    }));
}
