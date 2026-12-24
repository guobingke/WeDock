//! Regression cases use the portable copy and two mock processes on a private desktop.
use super::*;

const EXIT: usize = 202;
const FILTER: usize = 112;
const PANE_INPUT: u32 = WM_APP + 18;

fn with_pair(tag: &str, test: impl FnOnce(HWND, HWND, HWND)) {
    test_desktop(tag, |exe, mock, label| unsafe {
        let first = spawn(mock, "--exact mock_window", label);
        let second = spawn(mock, "--exact mock_window", label);
        let windows = [
            find(&first, w!("Qt51514QWindowIcon")),
            find(&second, w!("Qt51514QWindowIcon")),
        ];
        write_auto_attach_disabled(exe);
        let app = spawn(exe, "", label);
        let host = find(&app, w!("WeDock.Host"));
        wait_for("both mocks discovered", || {
            list_count(host) == 2 && active_idx(host) == 0
        });
        send(host, WM_COMMAND, 109, 0);
        let [a, b] = [0, 1].map(|i| send(host, QUERY_STATE, 7, i) as HWND);
        assert!(a != b && windows.contains(&a) && windows.contains(&b));
        wait_for("A active, B attached", || {
            in_host(host, a) && GetAncestor(b, GA_ROOT) == host && active_idx(host) == 0
        });
        test(host, a, b);
        send(host, WM_COMMAND, EXIT, 0);
        assert_eq!(WaitForSingleObject(app.0.hProcess, 4000), WAIT_OBJECT_0);
        for w in windows {
            assert_eq!(GetAncestor(w, GA_ROOT), w);
            PostMessageW(w, WM_CLOSE, 0, 0);
        }
    });
}

#[test]
fn escape_hides_host_without_hiding_the_qt_client() {
    with_pair("escape-host", |host, a, b| unsafe {
        const ESC_ID: usize = 0x5744;
        let key = (VK_ESCAPE as isize) << 16;
        // Compete for the key on this private desktop only. A synthetic
        // WM_HOTKEY on its own does not prove Windows registration or release.
        let available = || {
            if RegisterHotKey(null_mut(), 0x4210, MOD_NOREPEAT, VK_ESCAPE as u32) == 0 {
                return false;
            }
            assert_ne!(UnregisterHotKey(null_mut(), 0x4210), 0);
            true
        };
        send(host, WM_COMMAND, 207, 0);
        let focused = || {
            let mut g = GUITHREADINFO {
                cbSize: size_of::<GUITHREADINFO>() as _,
                ..Default::default()
            };
            assert_ne!(
                GetGUIThreadInfo(GetWindowThreadProcessId(host, null_mut()), &mut g),
                0
            );
            g.hwndFocus
        };
        let edit = GetDlgItem(a, 42);
        assert!(!edit.is_null());
        wait_for("initial restore focuses the mock editor", || {
            in_host(host, a) && focused() == edit
        });
        assert_ne!(SetPropW(host, w!("WeDock.Test.Escape"), 1 as HANDLE), 0);
        assert!(available());
        send(host, WM_HOTKEY, ESC_ID, key);
        assert!(
            IsIconic(host) == 0 && IsWindowVisible(host) != 0 && focused() == edit,
            "Esc in a native edit belongs to the editor"
        );
        send(a, WM_APP + 319, 0, 0);
        wait_for("main Qt window takes Esc", || {
            focused() == a && !available()
        });
        send(a, WM_APP + 320, 1, 0);
        wait_for("mouse capture releases Esc", available);
        send(a, WM_APP + 320, 0, 0);
        wait_for("capture end restores Esc", || !available());
        let hidden = || IsIconic(host) != 0 || IsWindowVisible(host) == 0;
        assert_ne!(SetPropW(a, w!("WeDock.Test.GuardHide"), 1 as HANDLE), 0);
        send(host, WM_HOTKEY, ESC_ID, key | MOD_CONTROL as isize);
        assert!(!hidden());
        send(host, WM_HOTKEY, ESC_ID, key);
        wait_for("Esc hides or minimizes the host, never exits", hidden);
        assert!(available(), "Esc leaked out of the foreground");
        assert_ne!(IsWindow(host), 0);
        assert_ne!(GetWindowLongW(a, GWL_STYLE) as u32 & WS_VISIBLE, 0);
        send(host, WM_COMMAND, 207, 0);
        wait_for("same account restored", || !hidden() && in_host(host, a));
        assert_eq!(active_idx(host), 0);
        assert!(!in_host(host, b));
        assert_eq!(GetPropW(a, w!("WeDock.Test.GuardHide")) as usize, 1);
        wait_for("restored window takes Esc again", || !available());
        let editor = open_editor(host, false);
        assert!(available(), "editor needs Esc");
        send(host, WM_HOTKEY, ESC_ID, key);
        assert!(!hidden());
        send(editor, WM_KEYDOWN, VK_ESCAPE as usize, 0);
        wait_for("editor dismissed", || IsWindow(editor) == 0);
    });
}

unsafe fn open_editor(host: HWND, key: bool) -> HWND {
    if key {
        PostMessageW(host, WM_KEYDOWN, VK_F2 as usize, 0);
    } else {
        PostMessageW(host, WM_COMMAND, 105, 0);
    }
    let mut dlg = null_mut();
    wait_for("rename dialog", || {
        dlg = FindWindowW(w!("WeDock.Rename"), w!("修改备注"));
        !dlg.is_null() && IsWindowVisible(dlg) != 0 && !GetDlgItem(dlg, 103).is_null()
    });
    dlg
}

unsafe fn save_note(dlg: HWND, note: &str) {
    send(GetDlgItem(dlg, 103), WM_SETTEXT, 0, utf(note).as_ptr() as _);
    send(dlg, WM_COMMAND, IDOK as usize, 0);
    wait_for("rename saved", || IsWindow(dlg) == 0);
}

unsafe fn unread(host: HWND) -> usize {
    send(host, WM_APP + 7, 0, 0) >> 8
}

unsafe fn mark_b(host: HWND, b: HWND) {
    send(b, WM_SETTEXT, 0, w!("微信 (3)") as _);
    wait_for("B unread", || unread(host) == 3);
}

unsafe fn tray_click(host: HWND) {
    send(host, WM_APP + 1, 1, WM_LBUTTONUP as _);
}

#[test]
fn invalid_config_survives_close_and_exit() {
    test_desktop("bad-config", |exe, _, label| unsafe {
        let path = exe.with_extension("json");
        let original =
            r#"{"order":[["example","saved-note"]],"auto_attach_authorized":"bad-type"}"#;
        fs::write(&path, original).unwrap();
        let app = spawn(exe, "", label);
        wait_for("config warning", || {
            let warning = FindWindowW(w!("#32770"), w!("WeDock"));
            let mut pid = 0;
            !warning.is_null()
                && GetWindowThreadProcessId(warning, &mut pid) != 0
                && pid == app.0.dwProcessId
                && IsWindowVisible(warning) != 0
                && PostMessageW(warning, WM_CLOSE, 0, 0) != 0
        });
        let host = find(&app, w!("WeDock.Host"));
        wait_for("host shown", || IsWindowVisible(host) != 0);
        send(host, WM_CLOSE, 0, 0);
        if WaitForSingleObject(app.0.hProcess, 400) == WAIT_TIMEOUT && IsWindow(host) != 0 {
            send(host, WM_COMMAND, EXIT, 0);
        }
        assert_eq!(WaitForSingleObject(app.0.hProcess, 4000), WAIT_OBJECT_0);
        assert_eq!(fs::read_to_string(path).unwrap(), original);
    });
}

#[test]
fn emergency_destroy_restores_active_and_parked_clients() {
    test_desktop("emergency", |exe, mock, label| unsafe {
        let a = spawn(mock, "--exact mock_window", label);
        let b = spawn(mock, "--exact mock_window", label);
        let windows = [
            find(&a, w!("Qt51514QWindowIcon")),
            find(&b, w!("Qt51514QWindowIcon")),
        ];
        let app = spawn(exe, "", label);
        let host = find(&app, w!("WeDock.Host"));
        wait_for("both applications embedded", || {
            windows.iter().all(|&w| GetAncestor(w, GA_ROOT) == host)
        });
        let inactive = windows.into_iter().find(|&w| !in_host(host, w)).unwrap();
        send(inactive, MOCK_SUB_RENDER, 3, 0);
        wait_for("offscreen surface", || {
            GetAncestor(inactive, GA_ROOT) != host
        });
        send(host, WM_DESTROY, 0, 0);
        assert_eq!(WaitForSingleObject(app.0.hProcess, 4000), WAIT_OBJECT_0);
        for w in windows {
            assert_eq!(GetAncestor(w, GA_ROOT), w);
            assert_ne!(IsWindowVisible(w), 0);
            assert_eq!(GetWindowLongW(w, GWL_STYLE) as u32 & WS_CHILD, 0);
        }
    });
}

#[test]
fn session_end_restores_responsive_clients_despite_stalled_renderer() {
    with_pair("end-session", |host, a, b| unsafe {
        send(b, MOCK_SUB_RENDER, 3, 0);
        wait_for("B parked", || GetAncestor(b, GA_ROOT) != host);
        PostMessageW(b, MOCK_STALL, 0, 0);
        wait_for("B message pump stalled", || {
            !GetPropW(b, w!("WEDOCK_STALLED")).is_null() && IsHungAppWindow(b) != 0
        });
        let mut result = 0;
        let tick = SendMessageTimeoutW(host, WM_TIMER, 2, 0, SMTO_NORMAL, 500, &mut result);
        let switched = SendMessageTimeoutW(host, WM_APP + 4, 1, 0, SMTO_NORMAL, 500, &mut result);
        let stayed_parked = GetAncestor(b, GA_ROOT) != host;
        let sent = SendMessageTimeoutW(host, WM_ENDSESSION, 1, 0, SMTO_NORMAL, 1000, &mut result);
        let restored = GetAncestor(a, GA_ROOT) == a && IsWindowVisible(a) != 0;
        RemovePropW(b, w!("WEDOCK_STALLED"));
        assert_ne!(tick, 0, "host blocked waiting for a parked renderer");
        assert_ne!(switched, 0, "switching waited for a stalled renderer");
        assert!(stayed_parked, "a stalled renderer must not be reparented");
        assert_ne!(sent, 0, "host blocked waiting for B during session end");
        assert!(restored, "A was left embedded because B was stalled");
        wait_for("B message pump recovered", || IsHungAppWindow(b) == 0);
    });
}

#[test]
fn close_button_releases_focus_after_dragging_out() {
    with_pair("close-cancel", |host, _, _| unsafe {
        let button = GetDlgItem(host, 118);
        assert!(!button.is_null());
        send(button, WM_MOUSEMOVE, 0, 0x00080008);
        send(button, WM_LBUTTONDOWN, 1, 0x00080008);
        send(button, WM_MOUSEMOVE, 1, -1);
        send(button, WM_LBUTTONUP, 0, -1);
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as _,
            ..Default::default()
        };
        assert_ne!(
            GetGUIThreadInfo(GetWindowThreadProcessId(host, null_mut()), &mut gui),
            0
        );
        assert_ne!(gui.hwndFocus, button);
        assert_ne!(IsWindowVisible(host), 0);
    });
}

#[test]
fn exit_refuses_stalled_client_without_detaching_others_then_recovers() {
    with_pair("stalled", |host, a, b| unsafe {
        PostMessageW(b, MOCK_STALL, 0, 0);
        wait_for("B message pump stalled", || {
            !GetPropW(b, w!("WEDOCK_STALLED")).is_null() && IsHungAppWindow(b) != 0
        });
        let mut result = 0;
        let sent = SendMessageTimeoutW(host, WM_COMMAND, EXIT, 0, SMTO_NORMAL, 700, &mut result);
        let attached = [a, b].map(|w| GetAncestor(w, GA_ROOT));
        RemovePropW(b, w!("WEDOCK_STALLED"));
        assert_ne!(sent, 0, "host blocked waiting for B");
        assert_eq!(attached, [host, host], "partial detach despite failed exit");
        wait_for("B message pump recovered", || IsHungAppWindow(b) == 0);
        send(b, WM_NULL, 0, 0);
        // with_pair retries EXIT and checks restoration of both windows.
    });
}

#[test]
fn hidden_running_client_keeps_its_note_across_another_edit() {
    with_pair("hidden-note", |host, _, b| unsafe {
        send(host, WM_APP + 4, 1, 0);
        wait_for("B selected", || active_idx(host) == 1);
        save_note(open_editor(host, false), "Note-B");
        wait_for("B saved", || item_name(host, 1) == "Note-B");
        send(host, WM_COMMAND, 108, 0);
        wait_for("B detached", || GetAncestor(b, GA_ROOT) == b);
        send(b, MOCK_HIDE, 0, 0);
        send(host, WM_COMMAND, 103, 0);
        wait_for("only A remains", || list_count(host) == 1);
        save_note(open_editor(host, false), "Note-A");
        wait_for("A saved", || item_name(host, 0) == "Note-A");
        ShowWindowAsync(b, SW_SHOW);
        wait_for("B visible", || IsWindowVisible(b) != 0);
        send(host, WM_COMMAND, 103, 0);
        wait_for("B rediscovered", || list_count(host) == 2);
        let idx = usize::from(send(host, QUERY_STATE, 7, 0) != b as usize);
        assert_eq!(send(host, QUERY_STATE, 7, idx as isize), b as usize);
        assert_eq!(item_name(host, idx), "Note-B");
        assert_eq!(item_name(host, 1 - idx), "Note-A");
    });
}

#[test]
fn filtered_f2_edits_only_the_visible_account() {
    with_pair("filtered-edit", |host, _, b| unsafe {
        let original = item_name(host, 0);
        mark_b(host, b);
        send(host, WM_COMMAND, FILTER, 0);
        assert_eq!(list_count(host), 1);
        assert_eq!(send(host, QUERY_STATE, 7, 0), b as usize);
        send(host, WM_KEYDOWN, VK_TAB as usize, 0);
        assert_eq!(send(host, QUERY_STATE, 2, 0), 0, "focus should be on B");
        save_note(open_editor(host, true), "Edited");
        wait_for("filtered B has the saved note", || {
            item_name(host, 0) == "Edited"
        });
        send(host, WM_COMMAND, FILTER, 0);
        wait_for("filter reset, A visible first", || {
            list_count(host) == 2 && send(host, QUERY_STATE, 7, 1) == b as usize
        });
        assert_eq!(item_name(host, 0), original);
        assert_eq!(item_name(host, 1), "Edited");
    });
}

#[test]
fn clicking_filter_keeps_keyboard_on_the_visible_row() {
    with_pair("filter-keyboard", |host, _, b| unsafe {
        mark_b(host, b);
        let pt = hit_pt(host, 3, 0);
        assert_ne!(pt, -1);
        send(host, WM_LBUTTONDOWN, 1, pt);
        send(host, WM_LBUTTONUP, 0, pt);
        wait_for("only B shown", || list_count(host) == 1);
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as _,
            ..Default::default()
        };
        assert_ne!(
            GetGUIThreadInfo(GetWindowThreadProcessId(host, null_mut()), &mut info),
            0
        );
        assert_eq!(info.hwndFocus, host);
        assert_eq!(send(host, QUERY_STATE, 2, 0), 0);
        save_note(open_editor(host, true), "B-only");
        wait_for("visible B edited", || item_name(host, 0) == "B-only");
        send(host, WM_KEYDOWN, VK_DOWN as usize, 0);
        send(host, WM_KEYDOWN, VK_RETURN as usize, 0);
        wait_for("keyboard selected B", || {
            active_idx(host) == 1 && in_host(host, b)
        });
        let thread_id = GetWindowThreadProcessId(host, null_mut());
        assert_ne!(GetGUIThreadInfo(thread_id, &mut info), 0);
        assert_eq!(
            info.hwndFocus, host,
            "keyboard navigation must remain on sidebar"
        );
        send(host, WM_KEYDOWN, VK_ESCAPE as usize, 0);
        wait_for("escape hands keyboard to B", || {
            GetGUIThreadInfo(thread_id, &mut info) != 0
                && (info.hwndFocus == b || IsChild(b, info.hwndFocus) != 0)
        });
    });
}

#[test]
fn tray_reopens_unread_even_after_acknowledgement() {
    with_pair("tray-again", |host, _, b| unsafe {
        mark_b(host, b);
        tray_click(host);
        wait_for("first tray goes to B", || active_idx(host) == 1);
        send(host, WM_APP + 4, 0, 0);
        wait_for("back on A", || active_idx(host) == 0 && unread(host) == 3);
        tray_click(host);
        assert_eq!(active_idx(host), 1);
        assert_eq!(unread(host), 3);
    });
}

#[test]
fn tray_does_not_change_account_behind_editor() {
    with_pair("modal-tray", |host, _, b| unsafe {
        mark_b(host, b);
        let dlg = open_editor(host, false);
        assert_eq!(active_idx(host), 0);
        tray_click(host);
        assert_eq!(active_idx(host), 0);
        assert_ne!(IsWindowVisible(dlg), 0);
        assert_eq!(IsWindowEnabled(host), 0);
        send(host, WM_CLOSE, 0, 0);
        assert_ne!(IsWindowVisible(host), 0);
        assert_ne!(IsWindowVisible(dlg), 0);
        send(dlg, WM_COMMAND, IDCANCEL as usize, 0);
        wait_for("editor closed", || {
            IsWindow(dlg) == 0 && IsWindowEnabled(host) != 0
        });
        tray_click(host);
        assert_eq!(active_idx(host), 1);
    });
}

#[test]
fn pane_input_quiets_only_current_alert_without_reading_messages() {
    with_pair("pulse-input", |host, a, b| unsafe {
        let pulsing = || send(host, WM_APP + 7, 0, 0) & 1 != 0;
        let input = |w| send(host, PANE_INPUT, GetParent(w) as usize, 0);
        send(a, WM_SETTEXT, 0, w!("微信 (2)") as _);
        wait_for("A has an alert", || unread(host) == 2 && pulsing());
        input(b);
        assert!(pulsing());
        input(a);
        assert!(!pulsing());
        assert_eq!(unread(host), 2);
        send(b, WM_SETTEXT, 0, w!("微信 (3)") as _);
        wait_for("B has an alert", || unread(host) == 5 && pulsing());
        input(a);
        input(b);
        assert!(
            pulsing(),
            "B remains in the background with a pending alert"
        );
        assert_eq!(unread(host), 5);
    });
}
