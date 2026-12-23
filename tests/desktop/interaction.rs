use super::*;
#[test]
fn reactivate_keeps_active_wechat_with_background_unread() {
    test_desktop("reactivate-bg-unread", |exe, mock, label| unsafe {
        let wx1_proc = spawn(mock, "--exact mock_window", label);
        let wx2_proc = spawn(mock, "--exact mock_window", label);
        let wx1 = find(&wx1_proc, w!("Qt51514QWindowIcon"));
        let wx2 = find(&wx2_proc, w!("Qt51514QWindowIcon"));

        write_auto_attach_disabled(exe);
        let app = spawn(exe, "", label);
        let host = find(&app, w!("WeDock.Host"));
        wait_for("two wechat discovered", || list_count(host) == 2);
        send(host, WM_COMMAND, 109, 0);
        wait_for("both attached with the active pane laid out", || {
            let active = active_idx(host);
            GetAncestor(wx1, GA_ROOT) == host
                && GetAncestor(wx2, GA_ROOT) == host
                && (0..2).contains(&active)
                && in_host(host, send(host, QUERY_STATE, 7, active) as HWND)
                && in_host(host, wx1) != in_host(host, wx2)
        });
        // SetParent can complete before the first asynchronous fit. Wait for
        // the selected row and its actual pane to agree before declaring A.
        let idx_a = 0;
        let idx_b = 1;
        let wx_a = send(host, QUERY_STATE, 7, idx_a as _) as HWND;
        let wx_b = send(host, QUERY_STATE, 7, idx_b as _) as HWND;
        send(host, WM_APP + 4, idx_a, 0);
        wait_for("foreground A settled", || {
            active_idx(host) == idx_a as isize && in_host(host, wx_a) && !in_host(host, wx_b)
        });

        // 微信 B 停在会话列表并收到未读消息，当前仍停留在微信 A。
        send(wx_b, MOCK_SESSIONS, 1, 0);
        send(wx_b, MOCK_LAST_SESSION, 1, 0);
        send(wx_b, WM_SETTEXT, 0, w!("微信 (2)") as _);
        wait_for("wx_b unread triggers tray pulse", || {
            send(host, WM_APP + 7, 0, 0) & 1 != 0
        });

        // 宿主切去其他软件再经 WA_CLICKACTIVE / WA_ACTIVE 切回：必须留在微信 A，不跳微信 B，不点会话，托盘继续闪烁。
        for (tag, mode) in [("WA_CLICKACTIVE", WA_CLICKACTIVE), ("WA_ACTIVE", WA_ACTIVE)] {
            send(host, WM_ACTIVATE, WA_INACTIVE as usize, 0);
            send(host, WM_ACTIVATE, mode as usize, 0);
            thread::sleep(Duration::from_millis(320));
            assert_eq!(
                active_idx(host),
                idx_a as isize,
                "{tag} must stay on active wechat A"
            );
            assert!(in_host(host, wx_a), "{tag} must keep wechat A visible");
            assert_eq!(
                send(wx_b, MOCK_LAST_SESSION, 0, 0),
                0,
                "{tag} must not click unread session in background wechat B"
            );
            assert_ne!(
                send(host, WM_APP + 7, 0, 0) & 1,
                0,
                "{tag} must preserve pending tray pulse for wechat B"
            );
        }

        // Switching in compatibility mode selects the account, never a conversation.
        send(host, WM_APP + 4, idx_b, 0);
        wait_for("manual switch to wechat B keeps session", || {
            in_host(host, wx_b) && send(wx_b, MOCK_LAST_SESSION, 0, 0) == 0
        });

        // Restore by tray should not click a conversation, either.
        send(wx_b, WM_SETTEXT, 0, w!("微信") as _);
        wait_for("wx_b unread cleared", || send(host, WM_APP + 7, 0, 0) == 0);
        send(host, WM_APP + 4, idx_a, 0);
        wait_for("switched back to wechat A", || in_host(host, wx_a));
        send(wx_b, MOCK_LAST_SESSION, 1, 0);
        send(wx_b, WM_SETTEXT, 0, w!("微信 (1)") as _);
        wait_for("wx_b pending again", || {
            send(host, WM_APP + 7, 0, 0) & 1 != 0
        });
        send(host, WM_APP + 1, 1, WM_LBUTTONUP as _);
        wait_for(
            "tray click opens unread wechat B and preserves session",
            || in_host(host, wx_b) && send(wx_b, MOCK_LAST_SESSION, 0, 0) == 0,
        );

        send(host, WM_COMMAND, 202, 0);
        assert_eq!(WaitForSingleObject(app.0.hProcess, 4000), WAIT_OBJECT_0);
        drop(wx1_proc);
        drop(wx2_proc);
        let _ = fs::remove_file(exe.with_extension("json"));
    });
}

#[test]
fn embedded_syncs_wm_move_across_moves_and_sidebar() {
    test_desktop("sync-wm-move", |exe, mock, label| unsafe {
        let wx_proc = spawn(mock, "--exact mock_window", label);
        let wx = find(&wx_proc, w!("Qt51514QWindowIcon"));

        let app = spawn(exe, "", label);
        let host = find(&app, w!("WeDock.Host"));
        wait_for("discovered", || list_count(host) == 1);
        send(host, WM_COMMAND, 109, 0);
        wait_for("attached for move test", || {
            GetAncestor(wx, GA_ROOT) == host
        });
        let wx_idx = if send(host, QUERY_STATE, 7, 0) == wx as usize {
            0
        } else {
            1
        };
        send(host, WM_APP + 4, wx_idx, 0);
        wait_for("wx active", || in_host(host, wx));
        thread::sleep(Duration::from_millis(160));

        let client_origin = |w: HWND| -> (i32, i32) {
            let mut pt = POINT { x: 0, y: 0 };
            ClientToScreen(w, &mut pt);
            (pt.x, pt.y)
        };
        let last_move = |w: HWND| -> (i32, i32) {
            let lp = send(w, MOCK_MOVE_INFO, 0, 0) as isize;
            (
                (lp & 0xffff) as i16 as i32,
                ((lp >> 16) & 0xffff) as i16 as i32,
            )
        };

        // A move without resize still forwards the client screen position.
        send(wx, MOCK_MOVE_INFO, 3, 0);
        let hr = rect(host);
        SetWindowPos(
            host,
            null_mut(),
            hr.left + 84,
            hr.top + 38,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER,
        );
        wait_for("wx receives exact WM_MOVE on host translation", || {
            send(wx, MOCK_MOVE_INFO, 1, 0) > 0 && last_move(wx) == client_origin(wx)
        });

        // 2) 收起/展开侧栏：子窗客户区原点水平变化，收到更新后的真实屏幕坐标 WM_MOVE。
        send(wx, MOCK_MOVE_INFO, 3, 0);
        let before_x = client_origin(wx).0;
        send(host, WM_COMMAND, 111, 0);
        wait_for("wx synced WM_MOVE after sidebar collapse", || {
            let cur = client_origin(wx);
            cur.0 != before_x && send(wx, MOCK_MOVE_INFO, 1, 0) > 0 && last_move(wx) == cur
        });
        send(wx, MOCK_MOVE_INFO, 3, 0);
        send(host, WM_COMMAND, 111, 0);
        wait_for("wx synced WM_MOVE after sidebar expand", || {
            let cur = client_origin(wx);
            cur.0 == before_x && send(wx, MOCK_MOVE_INFO, 1, 0) > 0 && last_move(wx) == cur
        });

        send(host, WM_COMMAND, 202, 0);
        assert_eq!(WaitForSingleObject(app.0.hProcess, 4000), WAIT_OBJECT_0);
        drop(wx_proc);
        let _ = fs::remove_file(exe.with_extension("json"));
        println!("PASS: WeChat sync WM_MOVE across host move and sidebar toggle");
    });
}

#[test]
fn pane_click_gates_nchittest_and_cancels_focus_unread() {
    test_desktop("pane-click-gate", |exe, mock, label| unsafe {
        let wx1_proc = spawn(mock, "--exact mock_window", label);
        let wx2_proc = spawn(mock, "--exact mock_window", label);
        let wx1 = find(&wx1_proc, w!("Qt51514QWindowIcon"));
        let wx2 = find(&wx2_proc, w!("Qt51514QWindowIcon"));
        send(wx1, MOCK_SESSIONS, 1, 0);

        let app = spawn(exe, "", label);
        let host = find(&app, w!("WeDock.Host"));
        wait_for("two wechat discovered", || {
            IsWindowVisible(host) != 0 && list_count(host) == 2
        });
        send(host, WM_COMMAND, 109, 0);
        wait_for("both attached", || {
            GetAncestor(wx1, GA_ROOT) == host && GetAncestor(wx2, GA_ROOT) == host
        });
        let i_wx1 = if send(host, QUERY_STATE, 7, 0) == wx1 as usize {
            0
        } else {
            1
        };
        let i_wx2 = 1 - i_wx1;

        send(host, WM_APP + 4, i_wx1, 0);
        wait_for("wx1 active", || in_host(host, wx1));
        thread::sleep(Duration::from_millis(320));

        let pane1 = GetParent(wx1);
        let dpi = GetDpiForWindow(pane1).max(96) as i32;
        let px = |n: i32| (n * dpi + 48) / 96;

        // 1) 正文区（y > 64 DIP）快速双击绝不向客户端发送同步 WM_NCHITTEST，也不会误最大化宿主。
        send(wx1, MOCK_NCHITTEST_COUNT, 1, 0);
        let body_lp = (((px(180) as u16) as isize) << 16) | ((px(180) as u16) as isize);
        send(pane1, WM_PARENTNOTIFY, WM_LBUTTONDOWN as usize, body_lp);
        thread::sleep(Duration::from_millis(30));
        send(pane1, WM_PARENTNOTIFY, WM_LBUTTONDOWN as usize, body_lp);
        thread::sleep(Duration::from_millis(160));
        assert_eq!(
            IsZoomed(host),
            0,
            "body double-click must not maximize host"
        );
        assert_eq!(
            send(wx1, MOCK_NCHITTEST_COUNT, 0, 0),
            0,
            "body double-click must not send synchronous WM_NCHITTEST to client"
        );

        // 顶部标题栏区（y <= 64 DIP）双击仍正常通过 WM_NCHITTEST 兜底触发最大化与还原。
        let top_lp = (((px(18) as u16) as isize) << 16) | ((px(120) as u16) as isize);
        send(pane1, WM_PARENTNOTIFY, WM_LBUTTONDOWN as usize, top_lp);
        thread::sleep(Duration::from_millis(30));
        send(pane1, WM_PARENTNOTIFY, WM_LBUTTONDOWN as usize, top_lp);
        wait_for("top titlebar double-click maximizes host", || {
            IsZoomed(host) != 0
        });
        assert!(
            send(wx1, MOCK_NCHITTEST_COUNT, 0, 0) > 0,
            "top titlebar double-click should probe WM_NCHITTEST"
        );
        thread::sleep(Duration::from_millis(320));
        send(pane1, WM_PARENTNOTIFY, WM_LBUTTONDOWN as usize, top_lp);
        thread::sleep(Duration::from_millis(30));
        send(pane1, WM_PARENTNOTIFY, WM_LBUTTONDOWN as usize, top_lp);
        wait_for("top titlebar double-click restores host", || {
            IsZoomed(host) == 0
        });

        // 2) 切到有未读的账号后，用户立刻点击右侧 pane（左键/右键），挂起中的 FocusUnread 须即时取消，绝不抢点会话。
        let total_unread = || (send(host, WM_APP + 7, 0, 0) >> 8) as u32;
        for (title, expected, btn) in [
            (w!("微信 (2)"), 2u32, WM_LBUTTONDOWN as usize),
            (w!("微信 (3)"), 3u32, WM_RBUTTONDOWN as usize),
        ] {
            send(host, WM_APP + 4, i_wx2, 0);
            wait_for("switched to wx2", || in_host(host, wx2));
            send(wx1, MOCK_LAST_SESSION, 1, 0);
            send(wx1, WM_SETTEXT, 0, title as _);
            wait_for("cross-process nonblocking window_count updated", || {
                total_unread() == expected && (send(host, WM_APP + 7, 0, 0) & 1) != 0
            });
            send(host, WM_APP + 4, i_wx1, 0);
            send(pane1, WM_PARENTNOTIFY, btn, body_lp);
            thread::sleep(Duration::from_millis(700));
            assert_eq!(
                send(wx1, MOCK_LAST_SESSION, 0, 0),
                0,
                "user click on pane must cancel pending FocusUnread (btn={btn})"
            );
        }

        // Without an intervening click, do not auto-navigate while restoring unread.
        send(host, WM_APP + 4, i_wx2, 0);
        wait_for("switched back to wx2", || in_host(host, wx2));
        send(wx1, MOCK_LAST_SESSION, 1, 0);
        send(wx1, WM_SETTEXT, 0, w!("微信 (4)") as _);
        wait_for("wx1 unread 4 ready", || total_unread() == 4);
        send(host, WM_APP + 4, i_wx1, 0);
        wait_for("uninterrupted switch keeps session", || {
            in_host(host, wx1) && send(wx1, MOCK_LAST_SESSION, 0, 0) == 0
        });
        send(wx1, WM_SETTEXT, 0, w!("微信") as _);
        wait_for("nonblocking window_count clears back to 0", || {
            total_unread() == 0
        });

        send(host, WM_COMMAND, 202, 0);
        assert_eq!(WaitForSingleObject(app.0.hProcess, 4000), WAIT_OBJECT_0);
        drop(wx1_proc);
        drop(wx2_proc);
        let _ = fs::remove_file(exe.with_extension("json"));
        println!("PASS: pane y<=64 DIP gate skips body WM_NCHITTEST, pane click cancels pending FocusUnread, nonblocking window_count");
    });
}

#[test]
fn delayed_async_fit_retries_and_emits_real_wm_move() {
    test_desktop("delayed-fit", |exe, mock, label| unsafe {
        let wx_proc = spawn(mock, "--exact mock_window", label);
        let wx = find(&wx_proc, w!("Qt51514QWindowIcon"));
        let app = spawn(exe, "", label);
        let host = find(&app, w!("WeDock.Host"));
        wait_for("host discovered mock wx", || {
            IsWindowVisible(host) != 0 && list_count(host) == 1
        });
        send(host, WM_COMMAND, 107, 0); // attach wx
        wait_for("wx embedded", || in_host(host, wx));
        let pane = GetParent(wx);
        let client_size = |w: HWND| -> (i32, i32) {
            let mut r = RECT::default();
            GetClientRect(w, &mut r);
            (r.right - r.left, r.bottom - r.top)
        };
        let client_origin = |w: HWND| -> (i32, i32) {
            let mut pt = POINT { x: 0, y: 0 };
            ClientToScreen(w, &mut pt);
            (pt.x, pt.y)
        };
        let last_move = |w: HWND| -> (i32, i32) {
            let lp = send(w, MOCK_MOVE_INFO, 0, 0) as isize;
            (
                (lp & 0xffff) as i16 as i32,
                ((lp >> 16) & 0xffff) as i16 as i32,
            )
        };
        // 等初始异步 fit 对齐且其 PostMessageW(WM_MOVE) 排空，避免上一拍残留计入下一拍断言。
        wait_for("wx initial fit aligned", || {
            client_size(wx) == client_size(pane)
                && send(wx, MOCK_MOVE_INFO, 1, 0) > 0
                && last_move(wx) == client_origin(wx)
        });

        // 模拟异步缩放延迟 280ms（明显超过单次 FIT_TIMER 120ms），验证有限重试最终对齐并补发真实 WM_MOVE。
        let mut hr = RECT::default();
        GetWindowRect(host, &mut hr);
        send(wx, MOCK_MOVE_INFO, 3, 0);
        send(wx, MOCK_DELAY_POS, 280, 0);
        SetWindowPos(
            host,
            null_mut(),
            hr.left,
            hr.top,
            hr.right - hr.left + 120,
            hr.bottom - hr.top + 80,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOMOVE,
        );
        thread::sleep(Duration::from_millis(150));
        assert_ne!(
            client_size(wx),
            client_size(pane),
            "mock wx should still be mid-delay past the first 120ms FIT_TIMER"
        );
        assert_eq!(
            send(wx, MOCK_MOVE_INFO, 1, 0),
            0,
            "should not emit stale WM_MOVE before delayed resize completes"
        );
        wait_for(
            "delayed async fit retries and emits accurate WM_MOVE",
            || {
                client_size(wx) == client_size(pane)
                    && send(wx, MOCK_MOVE_INFO, 1, 0) > 0
                    && last_move(wx) == client_origin(wx)
            },
        );
        let settled_moves = send(wx, MOCK_MOVE_INFO, 1, 0);
        thread::sleep(Duration::from_millis(400));
        assert_eq!(
            send(wx, MOCK_MOVE_INFO, 1, 0),
            settled_moves,
            "FIT_TIMER should stop once aligned instead of spinning"
        );

        send(host, WM_COMMAND, 202, 0);
        assert_eq!(WaitForSingleObject(app.0.hProcess, 4000), WAIT_OBJECT_0);
        drop(wx_proc);
        let _ = fs::remove_file(exe.with_extension("json"));
        println!(
            "PASS: delayed async fit retries past single FIT_TIMER, emits real WM_MOVE, and stops"
        );
    });
}
