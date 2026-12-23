use super::*;

#[test]
fn unread_tab_alone_filters_and_switches_without_opening_a_chat() {
    test_desktop("wx-tab-unread", |exe, mock, label| unsafe {
        let a = spawn(mock, "--exact mock_window", label);
        let b = spawn(mock, "--exact mock_window", label);
        let first = find(&a, w!("Qt51514QWindowIcon"));
        let second = find(&b, w!("Qt51514QWindowIcon"));
        for wx in [first, second] {
            SetPropW(wx, w!("WEDOCK_TRACK_DOCK"), 1 as HANDLE);
            // Contacts page: a real UIA-visible chat tab and no session list.
            send(wx, MOCK_SESSIONS, 4, 0);
        }
        let tab = GetPropW(second, w!("WEDOCK_TAB")) as HWND;
        assert_eq!(GetParent(tab), second);
        let app = spawn(exe, "", label);
        let host = find(&app, w!("WeDock.Host"));
        wait_for("both attached", || {
            GetAncestor(first, GA_ROOT) == host && GetAncestor(second, GA_ROOT) == host
        });
        let idx = usize::from(send(host, QUERY_STATE, 7, 0) != first as usize);
        send(host, WM_APP + 4, idx, 0);
        wait_for("first foreground", || {
            in_host(host, first) && !in_host(host, second)
        });
        let total = || send(host, WM_APP + 7, 0, 0) >> 8;
        assert_eq!(total(), 0);
        // Only the tab changes. No title suffix, pixel badge, tray event or chat contents.
        assert_ne!(send(tab, WM_SETTEXT, 0, w!("微信 3") as _), 0);
        wait_for("background UIA chat tab contributes three unread", || {
            total() == 3
        });
        assert!(in_host(host, first));
        send(host, WM_COMMAND, 112, 0);
        wait_for("only the unread account remains", || {
            list_count(host) == 1 && send(host, QUERY_STATE, 7, 0) == second as usize
        });
        assert!(
            in_host(host, first),
            "filtering must not change the active account"
        );
        send(host, WM_COMMAND, 113, 0);
        wait_for("next unread activates the background account", || {
            in_host(host, second)
        });
        assert_eq!(total(), 3, "selecting the account must not mark it read");
        let first_tab = GetPropW(first, w!("WEDOCK_TAB")) as HWND;
        let row_count = |row| send(host, QUERY_STATE, 9, row);
        assert_ne!(send(first_tab, WM_SETTEXT, 0, w!("微信 2") as _), 0);
        wait_for("simultaneous unread on two accounts", || {
            list_count(host) == 2 && total() == 5
        });
        assert_eq!(
            (row_count(idx as isize), row_count((1 - idx) as isize)),
            (2, 3)
        );
        send(host, WM_COMMAND, 113, 0);
        wait_for("jump to first without clearing either", || {
            in_host(host, first) && total() == 5
        });
        assert_ne!(send(tab, WM_SETTEXT, 0, w!("微信 4") as _), 0);
        wait_for("background increment renews attention", || {
            total() == 6 && send(host, WM_APP + 7, 0, 0) & 1 == 1
        });
        assert_ne!(send(first_tab, WM_SETTEXT, 0, w!("微信") as _), 0);
        wait_for("second count survives first being read", || {
            total() == 4 && list_count(host) == 1 && row_count(0) == 4
        });
        send(host, WM_COMMAND, 113, 0);
        wait_for("back to second", || in_host(host, second));
        assert_ne!(send(tab, WM_SETTEXT, 0, w!("微信") as _), 0);
        wait_for("read state removes badge and filtered account", || {
            total() == 0 && list_count(host) == 0
        });
        send(host, WM_COMMAND, 112, 0);
        wait_for("both accounts restored", || list_count(host) == 2);
        for wx in [first, second] {
            assert_eq!(GetWindowTextLengthW(wx), 2);
            assert_eq!(GetPropW(wx, w!("WEDOCK_WX_PAGE")) as usize, 4);
            assert_eq!(send(wx, MOCK_LAST_SESSION, 0, 0), 0);
            assert!(GetPropW(wx, w!("WEDOCK_CLICK_SEEN")).is_null());
            assert!(GetPropW(wx, w!("WEDOCK_PRINT_SEEN")).is_null());
        }
        send(host, WM_COMMAND, 202, 0);
        assert_eq!(WaitForSingleObject(app.0.hProcess, 4000), WAIT_OBJECT_0);
        drop((a, b));
    });
}

#[test]
fn next_unread_cycles_accounts_without_session_automation() {
    test_desktop("wx-next", |exe, mock, label| unsafe {
        let a = spawn(mock, "--exact mock_window", label);
        let b = spawn(mock, "--exact mock_window", label);
        let first = find(&a, w!("Qt51514QWindowIcon"));
        let second = find(&b, w!("Qt51514QWindowIcon"));
        let app = spawn(exe, "", label);
        let host = find(&app, w!("WeDock.Host"));
        wait_for("both attached", || {
            GetAncestor(first, GA_ROOT) == host && GetAncestor(second, GA_ROOT) == host
        });
        let idx = usize::from(send(host, QUERY_STATE, 7, 0) != first as usize);
        send(host, WM_APP + 4, idx, 0);
        wait_for("first selected", || in_host(host, first));
        for wx in [first, second] {
            send(wx, WM_SETTEXT, 0, w!("微信 (2)") as _);
        }
        wait_for("two title counts", || {
            (send(host, WM_APP + 7, 0, 0) >> 8) == 4
        });
        for wx in [second, first] {
            send(host, WM_COMMAND, 113, 0);
            wait_for("switch unread account", || in_host(host, wx));
            assert_eq!(send(wx, MOCK_LAST_SESSION, 0, 0), 0);
        }
        send(host, WM_COMMAND, 202, 0);
        assert_eq!(WaitForSingleObject(app.0.hProcess, 4000), WAIT_OBJECT_0);
        drop((a, b));
        let _ = fs::remove_file(exe.with_extension("json"));
    });
}

#[test]
fn hidden_wechat_focus_does_not_reopen_host_or_switch_accounts() {
    test_desktop("wx-hidden-focus", |exe, mock, label| unsafe {
        let first = spawn(mock, "--exact mock_window", label);
        let second = spawn(mock, "--exact mock_window", label);
        let other = find(&first, w!("Qt51514QWindowIcon"));
        let selected = find(&second, w!("Qt51514QWindowIcon"));
        let app = spawn(exe, "", label);
        let host = find(&app, w!("WeDock.Host"));
        wait_for("two accounts", || list_count(host) == 2);
        let idx = usize::from(send(host, QUERY_STATE, 7, 0) != selected as usize);
        send(host, WM_APP + 4, idx, 0);
        wait_for("both attached", || {
            in_host(host, selected) && GetAncestor(other, GA_ROOT) == host
        });
        // The isolated desktop has no tray. Reproduce the WinEvents observed
        // immediately after the real host hides, at the client_event boundary.
        ShowWindowAsync(host, SW_HIDE);
        wait_for("hidden", || IsWindowVisible(host) == 0);
        for event in [EVENT_SYSTEM_FOREGROUND, EVENT_OBJECT_FOCUS] {
            send(host, WM_APP + 5, event as usize, other as isize);
            assert_eq!(IsWindowVisible(host), 0, "spurious wake: {event}");
            assert_eq!(active_idx(host), idx as isize);
        }
        send(host, WM_COMMAND, 201, 0);
        wait_for("same account on open", || in_host(host, selected));
        ShowWindowAsync(host, SW_HIDE);
        wait_for("hidden again", || IsWindowVisible(host) == 0);
        send(other, MOCK_RESTORE, 0, 0);
        wait_for("explicit native restore still works", || {
            in_host(host, other)
        });
        send(host, WM_COMMAND, 202, 0);
        assert_eq!(WaitForSingleObject(app.0.hProcess, 4000), WAIT_OBJECT_0);
        drop((first, second));
        let _ = fs::remove_file(exe.with_extension("json"));
    });
}

#[test]
fn compat_close_belongs_to_host_not_wechat() {
    test_desktop("wx-close", |exe, mock, label| unsafe {
        let client = spawn(mock, "--exact mock_window", label);
        let wx = find(&client, w!("Qt51514QWindowIcon"));
        let app = spawn(exe, "", label);
        let host = find(&app, w!("WeDock.Host"));
        wait_for("embedded WeChat", || in_host(host, wx));
        let check = |host| {
            let mut cr = RECT::default();
            GetClientRect(host, &mut cr);
            let px = |dip: i32| (dip * GetDpiForWindow(host) as i32 + 48) / 96;
            let hit = |right| {
                ChildWindowFromPointEx(
                    host,
                    POINT {
                        x: cr.right - px(right),
                        y: px(16),
                    },
                    CWP_SKIPINVISIBLE,
                )
            };
            wait_for("host button over WeChat close area", || {
                let close = GetDlgItem(host, 118);
                !close.is_null() && hit(22) == close
            });
            assert_eq!(hit(65), GetParent(wx), "maximize stays native");
            GetDlgItem(host, 118)
        };
        check(host);
        ShowWindowAsync(host, SW_MAXIMIZE);
        wait_for("maximized", || IsZoomed(host) != 0);
        let close = check(host);
        send(close, BM_CLICK, 0, 0);
        // No Explorer on an isolated desktop: the host may safely release and exit.
        wait_for("only the host closes", || IsWindowVisible(host) == 0);
        let exited = WaitForSingleObject(app.0.hProcess, 1000) == WAIT_OBJECT_0;
        let restart = spawn(exe, "", label);
        let restored = if exited {
            find(&restart, w!("WeDock.Host"))
        } else {
            host
        };
        wait_for("same WeChat after launching exe again", || {
            in_host(restored, wx)
        });
        check(restored);
        send(restored, WM_COMMAND, 202, 0);
        assert_eq!(WaitForSingleObject(restart.0.hProcess, 4000), WAIT_OBJECT_0);
        assert_eq!(WaitForSingleObject(app.0.hProcess, 4000), WAIT_OBJECT_0);
        assert_ne!(IsWindowVisible(wx), 0);
        drop(client);
        let _ = fs::remove_file(exe.with_extension("json"));
    });
}

#[test]
fn batch_attach_preserves_active_and_never_fits_placeholder() {
    test_desktop("batch-fit", |exe, mock, label| unsafe {
        write_auto_attach_disabled(exe);
        let a = spawn(mock, "--exact mock_window", label);
        let b = spawn(mock, "--exact mock_window", label);
        let first = find(&a, w!("Qt51514QWindowIcon"));
        let second = find(&b, w!("Qt51514QWindowIcon"));
        let app = spawn(exe, "", label);
        let host = find(&app, w!("WeDock.Host"));
        wait_for("two independent accounts", || list_count(host) == 2);
        let idx = usize::from(send(host, QUERY_STATE, 7, 0) != first as usize);
        send(host, WM_APP + 4, idx, 0);
        send(host, WM_COMMAND, 107, 0);
        wait_for("first attached and active", || in_host(host, first));
        SetPropW(second, w!("WEDOCK_TRACK_DOCK"), 1 as HANDLE);
        send(host, WM_COMMAND, 109, 0);
        wait_for("second attached", || GetAncestor(second, GA_ROOT) == host);
        let pane = rect(GetParent(second));
        assert!(
            pane.right - pane.left > 100 && pane.bottom - pane.top > 100,
            "batch left a 1px placeholder pane"
        );
        thread::sleep(Duration::from_millis(650));
        assert!(GetPropW(second, w!("WEDOCK_TINY_SIZE")).is_null());
        assert!(in_host(host, first));
        send(host, WM_APP + 4, 1 - idx, 0);
        wait_for("second usable", || in_host(host, second));
        send(host, WM_COMMAND, 202, 0);
        assert_eq!(WaitForSingleObject(app.0.hProcess, 4000), WAIT_OBJECT_0);
        drop((a, b));
        let _ = fs::remove_file(exe.with_extension("json"));
    });
}

#[test]
fn low_interference_keeps_title_badges_without_printing_wechat() {
    test_desktop("wx-compat", |exe, mock, label| unsafe {
        let client = spawn(mock, "--exact mock_window", label);
        let wx = find(&client, w!("Qt51514QWindowIcon"));
        SetPropW(wx, w!("WEDOCK_TRACK_DOCK"), 1 as HANDLE);
        let app = spawn(exe, "", label);
        let host = find(&app, w!("WeDock.Host"));
        wait_for("compat attached", || in_host(host, wx));
        assert_eq!(send(wx, MOCK_SUB_RENDER, 1, 0), 0);
        send(wx, WM_APP, 1, 0);
        thread::sleep(Duration::from_millis(1400));
        assert_eq!(send(host, WM_APP + 7, 0, 0) >> 8, 0, "no pixel sampling");
        send(wx, WM_APP, 0, 0);
        assert_eq!(send(wx, MOCK_SUB_RENDER, 3, 0), 0);
        // The isolated desktop has no Explorer tray; WM_CLOSE would exit the host.
        ShowWindowAsync(host, SW_HIDE);
        wait_for("hidden host", || IsWindowVisible(host) == 0);
        thread::sleep(Duration::from_millis(800));
        assert_eq!(GetAncestor(wx, GA_ROOT), host, "no offscreen reparent");
        send(host, WM_COMMAND, 207, 0);
        wait_for("restored after tray", || in_host(host, wx));
        send(wx, WM_SETTEXT, 0, w!("微信 (4)") as _);
        wait_for("title count stays available", || {
            (send(host, WM_APP + 7, 0, 0) >> 8) == 4
        });
        thread::sleep(Duration::from_millis(1200));
        assert!(
            GetPropW(wx, w!("WEDOCK_PRINT_SEEN")).is_null(),
            "cross-process WM_PRINT"
        );
        send(host, WM_COMMAND, 202, 0);
        assert_eq!(WaitForSingleObject(app.0.hProcess, 4000), WAIT_OBJECT_0);
        drop(client);
        let _ = fs::remove_file(exe.with_extension("json"));
    });
}
