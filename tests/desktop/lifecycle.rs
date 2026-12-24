use super::*;
unsafe fn render_and_control_checks(host: HWND, active: HWND) {
    // 反复高频拖拽边缘（模拟 WM_ENTERSIZEMOVE -> 30 帧快速 WM_SIZE -> WM_EXITSIZEMOVE）验证无卡顿。
    send(host, WM_ENTERSIZEMOVE, 0, 0);
    let drag_start = Instant::now();
    for step in 0..30 {
        let w = 980 + (step % 15) * 20;
        let h = 620 + (step % 10) * 18;
        SetWindowPos(host, null_mut(), 50, 30, w, h, SWP_NOZORDER);
    }
    send(host, WM_EXITSIZEMOVE, 0, 0);
    assert!(
        drag_start.elapsed() < Duration::from_secs(3),
        "edge resize lagged: {:?}",
        drag_start.elapsed()
    );
    thread::sleep(Duration::from_millis(160));
    ShowWindowAsync(host, SW_MAXIMIZE);
    wait_for("maximized", || IsZoomed(host) != 0);
    thread::sleep(Duration::from_millis(160));
    // 校验最大化状态微信从 (216, 0) 铺满，无顶部空隙且右/底零缝隙。
    let dpi = GetDpiForWindow(host).max(96) as i32;
    let scale = |n: i32| (n * dpi + 48) / 96;
    let assert_fit = || {
        let mut c = RECT::default();
        GetClientRect(host, &mut c);
        let mut tl = POINT {
            x: scale(216),
            y: 0,
        };
        let mut br = POINT {
            x: c.right,
            y: c.bottom,
        };
        ClientToScreen(host, &mut tl);
        ClientToScreen(host, &mut br);
        wait_for("embedded fills host from y=0 without edge gap", || {
            let mut cr = RECT::default();
            let mut origin = POINT::default();
            GetClientRect(active, &mut cr);
            ClientToScreen(active, &mut origin);
            (
                origin.x,
                origin.y,
                origin.x + cr.right,
                origin.y + cr.bottom,
            ) == (tl.x, tl.y, br.x, br.y)
        });
    };
    // 模拟真实微信 4.x 的 WM_NCCALCSIZE=(8,0,8,8) 非客户区黑边，验证客户区仍严丝合缝铺满容器。
    send(active, MOCK_NC_FRAME, 1, 0);
    send(host, WM_EXITSIZEMOVE, 0, 0);
    assert_fit();
    frame(host, "dark_max");

    let (cw, ch, pixels) = capture_client(host);
    let at = |x: i32, y: i32| pixels[(y * cw + x) as usize];

    // 1) 深色模式左侧外框(#101010)与悬浮栏(#292929)空白区无白边/白块。
    let rail_l = scale(16);
    let rail_r = scale(200);
    let blank_top = scale(260);
    let blank_bottom = (ch - scale(220)).min(ch - 1);
    assert!(blank_bottom > blank_top + 20);
    let mut white_in_rail = 0usize;
    let mut dark_rail_px = 0usize;
    for y in (blank_top..blank_bottom).step_by(4) {
        for x in (rail_l..rail_r).step_by(4) {
            let px = at(x, y);
            let [b, g, r, _] = px.to_le_bytes();
            if r > 200 && g > 200 && b > 200 {
                white_in_rail += 1;
            }
            if near_rgb(px, 0x292929, 8) {
                dark_rail_px += 1;
            }
        }
    }
    assert_eq!(
        white_in_rail, 0,
        "dark orbit rail blank area had white pixels"
    );
    assert!(
        dark_rail_px > 50,
        "dark orbit rail missing #292929 surface fill"
    );
    // 外框左边缘 (#101010) 无白色描边
    assert!(
        near_rgb(at(2, ch / 2), 0x101010, 8),
        "dark frame left edge mismatch"
    );

    ShowWindowAsync(host, SW_RESTORE);
    wait_for("restored after maximize", || IsZoomed(host) == 0);
    thread::sleep(Duration::from_millis(160));
    assert_fit();
    frame(host, "dark_restored");
    send(active, MOCK_NC_FRAME, 0, 0);
    send(host, WM_EXITSIZEMOVE, 0, 0);
    assert_fit();

    // 验证 432 DIP Direct2D 设置弹窗可打开、渲染并按 Esc 干净关闭。
    PostMessageW(host, WM_COMMAND, 104, 0);
    let mut set_wnd = null_mut();
    wait_for("settings dialog", || {
        set_wnd = FindWindowW(w!("WeDock.Settings"), null());
        !set_wnd.is_null() && IsWindowVisible(set_wnd) != 0
    });
    let sr = rect(set_wnd);
    assert_eq!(
        sr.right - sr.left,
        scale(432),
        "settings dialog must be 432 DIP"
    );
    thread::sleep(Duration::from_millis(60));
    frame(set_wnd, "settings_dark");
    send(set_wnd, WM_KEYDOWN, VK_ESCAPE as usize, 0);
    wait_for("settings dialog closed", || IsWindow(set_wnd) == 0);

    // 微信内部自绘控制栏联动：最大化/还原 + 最小化。
    PostMessageW(active, MOCK_MAXIMIZE, 0, 0);
    wait_for("child maximize zooms host", || {
        IsZoomed(host) != 0 && IsZoomed(active) == 0
    });
    assert_fit();
    thread::sleep(Duration::from_millis(300));
    PostMessageW(active, MOCK_MAXIMIZE, 0, 0);
    wait_for("second child maximize restores host", || {
        IsZoomed(host) == 0 && IsZoomed(active) == 0
    });
    assert_fit();
    thread::sleep(Duration::from_millis(300));
    PostMessageW(active, MOCK_MINIMIZE, 0, 0);
    wait_for("child minimize iconifies host", || {
        IsIconic(host) != 0 && IsIconic(active) == 0
    });
    ShowWindowAsync(host, SW_RESTORE);
    wait_for("host restored with visible child", || {
        IsIconic(host) == 0 && IsWindowVisible(active) != 0
    });
    assert_fit();
    println!("PASS: Orbit dark rail without white borders, y=0 zero edge gap, child min/max sync");
}

unsafe fn notification_routes(host: HWND, first: HWND, second: HWND) {
    let icon = || send(host, WM_GETICON, ICON_BIG as _, 0);
    let normal = icon();
    let current = || active_idx(host);
    let tray = || send(host, WM_APP + 1, 1, WM_LBUTTONUP as _);
    let shell = RegisterWindowMessageW(w!("SHELLHOOK"));
    let attention = |w: HWND| send(host, shell, (HSHELL_HIGHBIT | HSHELL_REDRAW) as _, w as _);
    let pulse_state = || send(host, WM_APP + 7, 0, 0);
    let total_unread = || (pulse_state() >> 8) as u32;
    let received = |wx: HWND, expected| {
        send(wx, WM_SETTEXT, 0, w!("微信 (1)") as _);
        wait_for("numbered title received", || total_unread() == expected);
    };
    let read = |wx: HWND, expected| {
        send(wx, WM_SETTEXT, 0, w!("微信") as _);
        wait_for("numbered title cleared", || total_unread() == expected);
    };
    // 验证托盘真闪烁交替，且任务栏主图标全程不闪灭（始终等于 normal）。
    let blinking = || {
        wait_for("tray pulse running", || (pulse_state() & 1) != 0);
        wait_for("tray blank frame", || (pulse_state() & 2) != 0);
        assert_eq!(icon(), normal, "taskbar icon must not flash");
        wait_for("tray normal frame", || (pulse_state() & 2) == 0);
        assert_eq!(icon(), normal, "taskbar icon must not flash");
        wait_for("tray next blank frame", || (pulse_state() & 2) != 0);
        assert_eq!(icon(), normal, "taskbar icon must not flash");
    };
    let stopped = || {
        assert_eq!(pulse_state() & 1, 0);
        assert_eq!(icon(), normal);
        thread::sleep(Duration::from_millis(520));
        assert_eq!(pulse_state() & 1, 0);
        assert_eq!(icon(), normal);
    };

    // 验证切走账号及宿主最小化时，嵌入微信均收到 WM_ACTIVATE(WA_INACTIVE) 失活通知（状态 1）。
    wait_for("inactive first received WA_INACTIVE", || {
        send(first, MOCK_ACTIVE_STATE, 0, 0) == 1
    });

    // 托盘和窗口的闪烁都不是未读凭据。隐藏时只有数字才触发提醒，不能弹回主窗。
    ShowWindowAsync(host, SW_HIDE);
    wait_for("hidden", || IsWindowVisible(host) == 0);
    let owner = send(first, MOCK_TRAY, 0, 0) as HWND;
    assert!(!owner.is_null());
    attention(owner);
    attention(first);
    stopped();
    assert_eq!(total_unread(), 0);
    received(first, 1);
    assert_eq!(IsWindowVisible(host), 0);
    assert_eq!(current(), 1);
    assert_eq!(total_unread(), 1);
    blinking();
    tray();
    wait_for("tray opens first", || {
        current() == 0 && IsIconic(host) == 0 && in_host(host, first)
    });
    assert_eq!(total_unread(), 1, "opening the tray is not a read receipt");
    stopped();
    read(first, 0);

    ShowWindowAsync(host, SW_MINIMIZE);
    wait_for("minimized for taskbar", || IsIconic(host) != 0);
    wait_for("minimized host deactivates embedded weixin", || {
        send(first, MOCK_ACTIVE_STATE, 0, 0) == 1 && send(second, MOCK_ACTIVE_STATE, 0, 0) == 1
    });
    attention(second);
    assert_eq!(total_unread(), 0);
    assert_eq!(pulse_state() & 5, 0);
    received(second, 1);
    wait_for("minimized taskbar receives attention request", || {
        pulse_state() & 4 != 0
    });
    send(host, WM_SYSCOMMAND, SC_RESTORE as usize, 0);
    wait_for("taskbar restore keeps current first", || {
        IsIconic(host) == 0 && current() == 0 && in_host(host, first)
    });
    thread::sleep(Duration::from_millis(320));
    assert_eq!(
        current(),
        0,
        "taskbar restore must not switch away from first"
    );
    assert!(
        in_host(host, first),
        "taskbar restore must keep first visible"
    );
    assert_eq!(
        total_unread(),
        1,
        "taskbar restore must keep background unread"
    );
    blinking();
    tray();
    wait_for("tray opens pending second after taskbar restore", || {
        current() == 1 && IsIconic(host) == 0 && in_host(host, second)
    });
    assert_eq!(total_unread(), 1);
    stopped();
    read(second, 0);
    println!(
        "PASS: taskbar restore keeps current account & unread pulse, tray opens pending second"
    );

    // 两个号各有一条，按侧栏顺序优先；重复的闪烁提示不增加未读。
    received(first, 1);
    received(second, 2);
    attention(first);
    assert_eq!(current(), 1);
    assert_eq!(total_unread(), 2);
    tray();
    assert_eq!(current(), 0);
    assert_eq!(total_unread(), 2);
    blinking();
    tray();
    assert_eq!(current(), 1);
    assert_eq!(total_unread(), 2);
    stopped();
    read(first, 1);
    read(second, 0);

    // 明确的微信窗口激活比未读数/侧栏顺序优先。
    ShowWindowAsync(host, SW_MINIMIZE);
    wait_for("minimized for native restore", || IsIconic(host) != 0);
    received(second, 1);
    received(first, 2);
    send(second, MOCK_RESTORE, 0, 0);
    wait_for("native activation of older account", || {
        current() == 1 && IsIconic(host) == 0 && in_host(host, second)
    });
    blinking();
    tray();
    assert_eq!(current(), 0);
    stopped();
    assert_eq!(total_unread(), 2);
    read(first, 1);
    read(second, 0);

    // 验证跨账号总未读消息条数累加（3 + 2 = 5），管理器直达按有效未读数降序（3 > 2 先打开 second，再打开 first）。
    send(second, WM_SETTEXT, 0, w!("微信 (3)") as _);
    wait_for("total unread 3", || total_unread() == 3);
    send(first, WM_SETTEXT, 0, w!("微信 (2)") as _);
    wait_for("total unread 5", || total_unread() == 5);
    blinking();
    tray();
    assert_eq!(current(), 1);
    blinking();
    tray();
    assert_eq!(current(), 0);
    stopped();
    send(second, WM_SETTEXT, 0, w!("微信 (4)") as _);
    wait_for("total unread 6", || total_unread() == 6);
    blinking();
    send(first, WM_SETTEXT, 0, w!("微信") as _);
    send(second, WM_SETTEXT, 0, w!("微信") as _);
    wait_for("count reset", || {
        GetWindowTextLengthW(host) == "WeDock".len() as i32 && total_unread() == 0
    });
    stopped();
    println!("PASS: tray-only pulse, Kettu-style total unread taskbar badge, child deactivation sync, native activation priority");
}

#[test]
fn isolated_desktop() {
    full_lifecycle(false);
}

#[test]
fn default_compat_lifecycle() {
    full_lifecycle(true);
}

fn full_lifecycle(compat: bool) {
    test_desktop(
        if compat { "wechat-default" } else { "wechat" },
        |exe, mock, label| {
            unsafe {
                fs::write(
                    exe.with_extension("json"),
                    if compat {
                        r#"{"auto_check_update":false}"#
                    } else {
                        r#"{"wechat_compat":false,"auto_check_update":false}"#
                    },
                )
                .unwrap();
                let app = spawn(exe, "", label);
                let host = find(&app, w!("WeDock.Host"));
                let action = |id| send(host, WM_COMMAND, id, 0);
                wait_for("host visible", || IsWindowVisible(host) != 0);
                assert_eq!(list_count(host), 0);
                action(205);
                frame(host, "light");
                let a = spawn(mock, "--exact mock_window", label);
                let b = spawn(mock, "--exact mock_window", label);
                let wa = find(&a, w!("Qt51514QWindowIcon"));
                let wb = find(&b, w!("Qt51514QWindowIcon"));
                let orig = [
                    (wa, rect(wa), GetWindowLongW(wa, GWL_STYLE)),
                    (wb, rect(wb), GetWindowLongW(wb, GWL_STYLE)),
                ];
                action(103);
                wait_for("two main windows", || list_count(host) == 2);
                action(206);
                frame(host, "dark");
                let unread = || GetWindowTextLengthW(host) > "WeDock".len() as i32;
                let pulse = || send(host, WM_APP + 7, 0, 0);
                send(wa, WM_SETTEXT, 0, w!("微信 (6)") as _);
                send(wb, WM_APP, 1, 0);
                thread::sleep(Duration::from_millis(1100));
                assert!(!unread());
                assert_eq!(
                    pulse(),
                    0,
                    "unattached title and badge leaked into notifications"
                );
                send(wa, WM_SETTEXT, 0, w!("微信") as _);
                send(wb, WM_APP, 0, 0);
                println!("PASS: unattached windows excluded from notifications");
                let click = |i| click_account(host, i);
                action(109);
                wait_for("dock all attaches both windows", || {
                    GetAncestor(wa, GA_ROOT) == host && GetAncestor(wb, GA_ROOT) == host
                });
                let (first, second) = if in_host(host, wa) {
                    (wa, wb)
                } else {
                    (wb, wa)
                };
                // 切到第二个账号验证双击/单独接入与切换路径。
                click(1);
                assert!(in_host(host, second));
                println!("PASS: dock all button attaches all free windows at once");
                send(first, WM_SETTEXT, 0, w!("微信 (7)") as _);
                wait_for("inactive title", unread);
                send(first, WM_SETTEXT, 0, w!("微信") as _);
                wait_for("inactive title cleared", || !unread());
                println!("PASS: inactive embedded title");
                // Default navigation samples only an isolated renderer, not a
                // bare mock host. Use WeChat 4's software surface for this path.
                if compat {
                    assert_eq!(send(first, MOCK_SUB_RENDER, 1, 0), 0);
                }
                send(first, WM_APP, 99, 0);
                thread::sleep(Duration::from_millis(1100));
                assert_eq!(pulse(), 0, "muted dot must not start a tray pulse or count");
                assert!(!unread());
                send(first, WM_APP, 1, 0);
                wait_for("inactive embedded number", unread);
                send(first, WM_APP, 99, 0);
                wait_for("only muted dot left", || !unread() && pulse() == 0);
                send(first, WM_APP, 0, 0);
                // 验证防串帧：当前选中 second 有数字、底层 first 主窗全黑时，总未读必为 1 绝不串成 2。
                let total_unread = || (send(host, WM_APP + 7, 0, 0) >> 8) as u32;
                send(first, MOCK_SUB_RENDER, 2, 0);
                // An isolated desktop has no physical pixels: provide the front
                // pane's actual default input, the accessible chat tab label.
                if compat {
                    send(second, MOCK_SESSIONS, 3, 0);
                }
                send(second, WM_APP, 1, 0);
                wait_for("active number without bleed", || total_unread() == 1);
                thread::sleep(Duration::from_millis(650));
                assert_eq!(total_unread(), 1, "active badge bled onto inactive account");
                send(second, WM_APP, 0, 0);
                if compat {
                    send(second, MOCK_SESSIONS, 4, 0);
                }
                wait_for("active number cleared", || total_unread() == 0);
                // 主窗全黑、压在底层非选中（allow_full=false）时，子窗的数字仍能触发托盘闪烁。
                send(first, MOCK_SUB_RENDER, 1, 0);
                send(first, WM_APP, 1, 0);
                wait_for("sub render number while buried", || {
                    total_unread() == 1 && (send(host, WM_APP + 7, 0, 0) & 1) != 0
                });
                send(first, WM_APP, 0, 0);
                wait_for("sub render number cleared", || total_unread() == 0);
                send(first, MOCK_SUB_RENDER, 0, 0);
                println!("PASS: muted dots ignored, numbered unread isolated across panes and buried MMUIRenderSubWindow");
                assert_eq!(
                    send(first, MOCK_SUB_RENDER, 3, 0),
                    0,
                    "create hardware subwindow"
                );
                assert!(
                    !FindWindowExW(first, null_mut(), w!("MMUIRenderSubWindowHW"), null())
                        .is_null()
                );
                wait_for("independent background surface", || {
                    GetAncestor(first, GA_ROOT) != host
                });
                let surface = GetAncestor(first, GA_ROOT);
                assert_ne!(surface, first);
                let parked = rect(surface);
                let left = GetSystemMetrics(SM_XVIRTUALSCREEN);
                let top = GetSystemMetrics(SM_YVIRTUALSCREEN);
                assert!(
                    parked.right <= left
                        || parked.bottom <= top
                        || parked.left >= left + GetSystemMetrics(SM_CXVIRTUALSCREEN)
                        || parked.top >= top + GetSystemMetrics(SM_CYVIRTUALSCREEN)
                );
                assert!(in_host(host, second));
                send(first, WM_APP, 1, 0);
                wait_for("hardware number without native tray flash", || {
                    total_unread() == 1 && pulse() & 1 != 0
                });
                send(first, WM_APP, 0, 0);
                wait_for("hardware number clear", || pulse() == 0);
                click(0);
                wait_for("hardware window restored", || {
                    in_host(host, first) && IsWindow(surface) != 0 && IsWindowVisible(surface) == 0
                });
                ShowWindowAsync(host, SW_MINIMIZE);
                wait_for("minimized hardware isolation", || {
                    IsIconic(host) != 0 && GetAncestor(first, GA_ROOT) != host
                });
                assert_eq!(send(second, MOCK_SUB_RENDER, 1, 0), 0);
                send(second, WM_APP, 1, 0);
                wait_for("distinct surfaces while minimized", || {
                    GetAncestor(second, GA_ROOT) != host
                        && GetAncestor(first, GA_ROOT) != GetAncestor(second, GA_ROOT)
                });
                wait_for("minimized software unread", || {
                    total_unread() == 1 && pulse() & 1 != 0
                });
                send(first, WM_APP, 1, 0);
                wait_for("both accounts unread", || {
                    total_unread() == 2 && pulse() & 1 != 0
                });
                send(host, WM_APP + 1, 1, WM_LBUTTONUP as _);
                wait_for("open newest hardware account", || {
                    in_host(host, first) && pulse() & 1 != 0
                });
                send(host, WM_APP + 1, 1, WM_LBUTTONUP as _);
                wait_for("open remaining software account", || {
                    in_host(host, second) && pulse() & 1 == 0
                });
                send(first, WM_APP, 0, 0);
                send(second, WM_APP, 0, 0);
                if compat {
                    // A private desktop has no readable screen. Verify each
                    // renderer's empty frame while it owns an isolated surface.
                    wait_for("inactive hardware cleared before switching", || {
                        send(host, QUERY_STATE, 9, 0) == 0
                    });
                    click(0);
                }
                wait_for("both samples cleared", || total_unread() == 0);
                for _ in 0..6 {
                    click(0);
                    assert!(in_host(host, first));
                    click(1);
                    assert!(in_host(host, second));
                }
                assert_eq!(pulse(), 0);
                send(second, MOCK_SUB_RENDER, 0, 0);
                send(first, MOCK_SUB_RENDER, 0, 0);
                wait_for("reset hardware surface", || {
                    GetAncestor(first, GA_ROOT) == host
                });
                println!(
                "PASS: hardware child isolated while inactive/minimized, tray click restores it"
            );
                notification_routes(host, first, second);
                for i in 0..40 {
                    click(i % 2);
                    let (active, other) = if i % 2 == 0 {
                        (first, second)
                    } else {
                        (second, first)
                    };
                    assert!(in_host(host, active));
                    assert!(!in_host(host, other));
                    let edit = GetDlgItem(active, 42);
                    wait_for("edit focus", || focus(active) == edit);
                    send(edit, WM_CHAR, b'x' as usize, 1);
                }
                for w in [first, second] {
                    assert_eq!(send(GetDlgItem(w, 42), WM_GETTEXTLENGTH, 0, 0), 20);
                }
                println!("PASS: discovery, 40 switches, input focus + edit isolation");
                let mut bounds = RECT::default();
                for n in 0..8 {
                    SetWindowPos(
                        host,
                        null_mut(),
                        60 + n * 5,
                        40 + n * 3,
                        1110 + n * 11,
                        740 + n * 4,
                        SWP_NOZORDER,
                    );
                    GetClientRect(host, &mut bounds);
                    let mut corner = POINT {
                        x: bounds.right,
                        y: bounds.bottom,
                    };
                    ClientToScreen(host, &mut corner);
                    wait_for("fit to host", || {
                        let s = rect(second);
                        (s.right, s.bottom) == (corner.x, corner.y)
                    });
                }
                ShowWindowAsync(host, SW_MINIMIZE);
                wait_for("minimize", || IsIconic(host) != 0);
                ShowWindowAsync(host, SW_RESTORE);
                wait_for("restore", || {
                    IsIconic(host) == 0 && IsWindowVisible(second) != 0
                });
                render_and_control_checks(host, second);
                wait_for("restored pane is ready for dragging", || {
                    active_idx(host) == 1 && in_host(host, second) && !in_host(host, first)
                });
                let before_drag = send(host, QUERY_STATE, 7, 0);
                let from = hit_pt(host, 1, 1);
                let to = hit_pt(host, 1, 0);
                for cancel_key in [false, true] {
                    send(host, WM_LBUTTONDOWN, 1, from);
                    send(host, WM_MOUSEMOVE, 1, to);
                    if cancel_key {
                        send(host, WM_KEYDOWN, 0x1b, 0);
                        send(host, WM_LBUTTONUP, 0, to);
                    } else {
                        send(host, WM_MOUSEMOVE, 1, -1);
                        send(host, WM_LBUTTONUP, 0, -1);
                    }
                    assert_eq!(send(host, QUERY_STATE, 7, 0), before_drag);
                }
                drag_account(host, 1, 0);
                wait_for("drag moves the active account to the first row", || {
                    active_idx(host) == 0 && send(host, QUERY_STATE, 7, 0) == second as usize
                });
                let config = exe.with_extension("json");
                let saved: serde_json::Value =
                    serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
                assert_eq!(saved["theme"], 206);
                let mut second_pid = 0u32;
                GetWindowThreadProcessId(second, &mut second_pid);
                assert!(saved["order"][0][0]
                    .as_str()
                    .unwrap()
                    .starts_with(&format!("{second_pid}-")));
                println!("PASS: move, resize, minimize, restore, drag and theme");
                PostMessageW(host, WM_COMMAND, 105, 0);
                let mut dlg = null_mut();
                wait_for("rename dialog", || {
                    dlg = FindWindowW(w!("WeDock.Rename"), w!("修改备注"));
                    !dlg.is_null() && GetWindow(dlg, GW_OWNER) == host
                });
                thread::sleep(Duration::from_millis(60));
                frame(dlg, "rename_dark");
                send(GetDlgItem(dlg, 103), WM_SETTEXT, 0, w!("工作") as _);
                send(dlg, WM_COMMAND, IDOK as usize, 0);
                // Without a UIA identity the edit must apply immediately to the
                // window, but not be assigned to any persisted account profile.
                wait_for("window-local note applied", || {
                    IsWindow(dlg) == 0 && item_name(host, 0) == "工作"
                });
                let settings: serde_json::Value =
                    serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
                assert!(settings["notes"].as_object().unwrap().is_empty());
                assert_eq!(settings["order"][0][1], "工作");
                // 导出已设备注的展开态截图，以及点击折叠按钮(111)后的折叠态截图并验证微信从 (88, 0) 铺满。
                thread::sleep(Duration::from_millis(80));
                frame(host, "sidebar_expanded");
                send(first, WM_SETTEXT, 0, w!("微信 (3)") as _);
                wait_for("unread before collapse", unread);
                action(111);
                let dpi_c = GetDpiForWindow(host).max(96) as i32;
                let collapsed_left = (88 * dpi_c + 48) / 96;
                wait_for("embedded expands left when collapsed", || {
                    let mut pt = POINT {
                        x: collapsed_left,
                        y: 0,
                    };
                    ClientToScreen(host, &mut pt);
                    let s = rect(second);
                    s.left == pt.x && s.top == pt.y
                });
                // 验证折叠后底部三个按钮（只看未读、下一未读、设置）竖直排成一列。
                let p_filter = hit_pt(host, 3, 0);
                let p_next = hit_pt(host, 4, 0);
                let p_settings = hit_pt(host, 5, 0);
                assert_eq!(p_filter & 0xffff, p_next & 0xffff);
                assert_eq!(p_next & 0xffff, p_settings & 0xffff);
                assert!((p_filter >> 16) < (p_next >> 16));
                assert!((p_next >> 16) < (p_settings >> 16));
                thread::sleep(Duration::from_millis(80));
                frame(host, "sidebar_collapsed");
                send(first, WM_SETTEXT, 0, w!("微信") as _);
                wait_for("unread cleared after collapse", || !unread());
                // 恢复展开态以继续后续测试
                action(111);
                let open_left = (216 * dpi_c + 48) / 96;
                wait_for("embedded returns to expanded width", || {
                    let mut pt = POINT { x: open_left, y: 0 };
                    ClientToScreen(host, &mut pt);
                    let s = rect(second);
                    s.left == pt.x && s.top == pt.y
                });
                println!(
                    "PASS: sidebar collapse/expand, note initial badge, vertical icon buttons"
                );
                send(second, WM_SETTEXT, 0, w!("微信 (4)") as _);
                wait_for("pre-detach unread", || total_unread() == 4);
                let old_pane = GetParent(second);
                action(108);
                assert!(GetParent(second).is_null());
                send(host, WM_APP + 2, old_pane as usize, 7);
                thread::sleep(Duration::from_millis(550));
                assert_eq!(pulse(), 0, "stale result after detach");
                send(second, WM_SETTEXT, 0, w!("微信") as _);
                action(107);
                assert_eq!(GetAncestor(second, GA_ROOT), host);
                send(host, WM_APP + 2, old_pane as usize, 7);
                assert_eq!(pulse(), 0, "previous attachment must not affect new one");
                println!(
                    "PASS: detach clears unread and rejects stale samples across reattachment"
                );
                send(host, WM_APP + 1, 1, WM_LBUTTONUP as _);
                assert_ne!(IsWindowVisible(host), 0);
                let saved_bounds = rect(host);
                send(first, MOCK_SUB_RENDER, 3, 0);
                wait_for("park before exit", || GetAncestor(first, GA_ROOT) != host);
                let old_surface = GetAncestor(first, GA_ROOT);
                action(202);
                assert_eq!(WaitForSingleObject(app.0.hProcess, 4000), WAIT_OBJECT_0);
                assert_eq!(IsWindow(old_surface), 0);
                send(first, MOCK_SUB_RENDER, 0, 0);
                for (w, r, style) in orig {
                    assert!(GetParent(w).is_null());
                    let after = rect(w);
                    assert_eq!(
                        (after.left, after.top, after.right, after.bottom),
                        (r.left, r.top, r.right, r.bottom)
                    );
                    assert_eq!(GetWindowLongW(w, GWL_STYLE), style);
                }
                let mut cfg_val: serde_json::Value =
                    serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
                cfg_val["auto_attach_authorized"] = serde_json::Value::Bool(true);
                fs::write(&config, serde_json::to_vec_pretty(&cfg_val).unwrap()).unwrap();
                let again = spawn(exe, "--startup", label);
                let other = find(&again, w!("WeDock.Host"));
                wait_for("startup attach", || {
                    GetAncestor(first, GA_ROOT) == other && GetAncestor(second, GA_ROOT) == other
                });
                send(other, WM_COMMAND, 201, 0);
                wait_for("order and window bounds preserved", || {
                    let r = rect(other);
                    in_host(other, second)
                        && !in_host(other, first)
                        && (r.left, r.top, r.right, r.bottom)
                            == (
                                saved_bounds.left,
                                saved_bounds.top,
                                saved_bounds.right,
                                saved_bounds.bottom,
                            )
                });
                PostMessageW(first, WM_CLOSE, 0, 0);
                wait_for("closed client removed", || list_count(other) == 1);
                send(other, WM_COMMAND, 202, 0);
                assert_eq!(WaitForSingleObject(again.0.hProcess, 4000), WAIT_OBJECT_0);
                assert!(GetParent(second).is_null());
                let tray_app = spawn(exe, "", label);
                let tray_host = find(&tray_app, w!("WeDock.Host"));
                wait_for("tray test host", || IsWindowVisible(tray_host) != 0);
                send(tray_host, WM_COMMAND, 103, 0);
                wait_for("tray test discovers second", || list_count(tray_host) == 1);
                send(tray_host, WM_COMMAND, 107, 0);
                wait_for("tray test attaches second", || {
                    GetAncestor(second, GA_ROOT) == tray_host
                });
                thread::sleep(Duration::from_millis(300));
                PostMessageW(second, MOCK_HIDE, 0, 0);
                wait_for("child hide triggers host close", || {
                    IsWindow(tray_host) == 0 || IsWindowVisible(tray_host) == 0
                });
                let still_running = WaitForSingleObject(tray_app.0.hProcess, 150) != WAIT_OBJECT_0;
                if still_running && IsWindow(tray_host) != 0 {
                    assert_ne!(GetWindowLongW(second, GWL_STYLE) as u32 & WS_VISIBLE, 0);
                    send(tray_host, WM_APP + 1, 1, WM_LBUTTONUP as _);
                    wait_for("tray restores host", || IsWindowVisible(tray_host) != 0);
                    send(tray_host, WM_COMMAND, 202, 0);
                    println!("PASS: child close hides host to tray, restores child and exits");
                } else {
                    println!("No tray on this desktop: verified child close -> host exit fallback");
                }
                assert_eq!(
                    WaitForSingleObject(tray_app.0.hProcess, 4000),
                    WAIT_OBJECT_0
                );
                assert!(GetParent(second).is_null());
                assert_ne!(GetWindowLongW(second, GWL_STYLE) as u32 & WS_VISIBLE, 0);
                PostMessageW(second, WM_CLOSE, 0, 0);
                println!(
                    "PASS: pop out, reattach, tray callback, exit, startup, ordering, client exit"
                );
                fs::remove_file(config).unwrap();
            }
        },
    );
}
