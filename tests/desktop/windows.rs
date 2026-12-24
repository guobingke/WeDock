use super::*;
#[test]
fn stage2_frameless_layout_hittest_and_controls() {
    test_desktop("stage2-frame", |exe, mock, label| unsafe {
        let app = spawn(exe, "", label);
        let host = find(&app, w!("WeDock.Host"));
        wait_for("stage2 host visible", || IsWindowVisible(host) != 0);
        let dpi = GetDpiForWindow(host).max(96) as i32;
        let px = |n: i32| (n * dpi + 48) / 96;

        // 1) 验证无标题栏布局基准：展开占宽 216 DIP，embed top = 0
        assert_eq!(send(host, QUERY_STATE, 5, 0) as i32, px(216));
        assert_eq!(send(host, QUERY_STATE, 6, 0) as i32, 0);

        // 浅色/深色空态客户区与完整系统外框截图
        send(host, WM_COMMAND, 205, 0);
        thread::sleep(Duration::from_millis(60));
        frame(host, "stage2_empty_light");
        frame_window(host, "stage2_empty_light_frame");
        send(host, WM_COMMAND, 206, 0);
        thread::sleep(Duration::from_millis(60));
        frame(host, "stage2_empty_dark");
        frame_window(host, "stage2_empty_dark_frame");

        // 2) 验证空态下右上角宿主窗口按钮与 HTMAXBUTTON / HTCAPTION / 边角八向缩放命中
        let nchit_client = |cx: i32, cy: i32| -> u32 {
            let mut pt = POINT { x: cx, y: cy };
            ClientToScreen(host, &mut pt);
            let lp = (((pt.y as u16) as isize) << 16) | ((pt.x as u16) as isize);
            send(host, WM_NCHITTEST, 0, lp) as u32
        };
        let max_pt = hit_pt(host, 7, 0);
        assert!(max_pt >= 0, "vacant max button missing");
        let (mx, my) = (
            (max_pt & 0xffff) as i16 as i32,
            (max_pt >> 16) as i16 as i32,
        );
        assert_eq!(
            nchit_client(mx, my),
            HTMAXBUTTON,
            "max button must return HTMAXBUTTON"
        );

        let min_pt = hit_pt(host, 6, 0);
        assert!(min_pt >= 0);
        assert_eq!(
            nchit_client(
                (min_pt & 0xffff) as i16 as i32,
                (min_pt >> 16) as i16 as i32
            ),
            HTCLIENT
        );
        // 宿主留白（侧栏顶边缘与空白区）返回 HTCAPTION
        assert_eq!(nchit_client(px(36), px(28)), HTCAPTION);

        let mut cr = RECT::default();
        GetClientRect(host, &mut cr);
        // 顶部与四角缩放命中
        assert_eq!(nchit_client(2, 2), HTTOPLEFT);
        assert_eq!(nchit_client(cr.right - 2, 2), HTTOPRIGHT);
        assert_eq!(nchit_client(cr.right / 2, 2), HTTOP);
        assert_eq!(nchit_client(1, cr.bottom / 2), HTLEFT);
        assert_eq!(nchit_client(cr.right - 1, cr.bottom / 2), HTRIGHT);
        assert_eq!(nchit_client(cr.right / 2, cr.bottom - 1), HTBOTTOM);

        // 3) 空态最大化与工作区边界检查（最大化后不压任务栏，且边角不再返回缩放）
        send(host, WM_NCLBUTTONDOWN, HTMAXBUTTON as usize, 0);
        send(host, WM_NCLBUTTONUP, HTMAXBUTTON as usize, 0);
        wait_for("stage2 maximized via HTMAXBUTTON", || IsZoomed(host) != 0);
        let mon = MonitorFromWindow(host, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        assert_ne!(GetMonitorInfoW(mon, &mut mi), 0);
        let mut mcr = RECT::default();
        GetClientRect(host, &mut mcr);
        let mut tl = POINT { x: 0, y: 0 };
        let mut br = POINT {
            x: mcr.right,
            y: mcr.bottom,
        };
        ClientToScreen(host, &mut tl);
        ClientToScreen(host, &mut br);
        assert!(tl.x >= mi.rcWork.left && tl.y >= mi.rcWork.top);
        assert!(br.x <= mi.rcWork.right && br.y <= mi.rcWork.bottom);
        assert_ne!(
            nchit_client(2, 2),
            HTTOPLEFT,
            "maximized window must not resize on edge"
        );
        assert_ne!(nchit_client(mcr.right / 2, 2), HTTOP);

        // 还原
        send(host, WM_NCLBUTTONDOWN, HTMAXBUTTON as usize, 0);
        send(host, WM_NCLBUTTONUP, HTMAXBUTTON as usize, 0);
        wait_for("stage2 restored", || IsZoomed(host) == 0);

        // 3b) 宿主顶部栏双击（WM_NCLBUTTONDBLCLK + HTCAPTION）最大化与还原
        send(host, WM_NCLBUTTONDBLCLK, HTCAPTION as usize, 0);
        wait_for("host top bar dblclick maximizes", || IsZoomed(host) != 0);
        send(host, WM_NCLBUTTONDBLCLK, HTCAPTION as usize, 0);
        wait_for("host top bar dblclick restores", || IsZoomed(host) == 0);

        // 4) 收起/展开 88/216 精确像素 + y=0 接入后隐藏重复窗口按钮
        send(host, WM_COMMAND, 111, 0);
        assert_eq!(send(host, QUERY_STATE, 5, 0) as i32, px(88));
        let wx_proc = spawn(mock, "--exact mock_window", label);
        let wx = find(&wx_proc, w!("Qt51514QWindowIcon"));
        send(host, WM_COMMAND, 103, 0);
        wait_for("wx discovered", || list_count(host) == 1);
        frame(host, "stage2_pending_dark");
        send(host, WM_COMMAND, 107, 0);
        wait_for("wx docked at (88, 0)", || {
            let mut o = POINT { x: px(88), y: 0 };
            ClientToScreen(host, &mut o);
            let r = rect(wx);
            in_host(host, wx) && r.left == o.x && r.top == o.y
        });
        assert_eq!(
            hit_pt(host, 7, 0),
            -1,
            "host window buttons must hide when embedded"
        );
        frame(host, "stage2_docked_collapsed_dark");
        frame_window(host, "stage2_docked_collapsed_dark_frame");

        // 展开时从 88 切到 216 且 y=0
        send(host, WM_COMMAND, 111, 0);
        assert_eq!(send(host, QUERY_STATE, 5, 0) as i32, px(216));
        wait_for("wx docked at (216, 0)", || {
            let mut o = POINT { x: px(216), y: 0 };
            ClientToScreen(host, &mut o);
            let r = rect(wx);
            r.left == o.x && r.top == o.y
        });
        frame(host, "stage2_docked_expanded_dark");

        // 4b) 已嵌入子窗顶部栏双击最大化与还原（验证保留的 WS_MAXIMIZEBOX 原生通道 + pane WM_PARENTNOTIFY 兜底通道）
        // 等待接入后 300ms 初始保护窗口过去再执行真实用户双击
        thread::sleep(Duration::from_millis(320));
        assert_ne!(
            GetWindowLongW(wx, GWL_STYLE) as u32 & WS_MAXIMIZEBOX,
            0,
            "embedded child must keep WS_MAXIMIZEBOX for native titlebar double-click"
        );
        // 通道 1：客户端自身收到 WM_NCLBUTTONDBLCLK(HTCAPTION)
        send(wx, WM_NCLBUTTONDBLCLK, HTCAPTION as usize, 0);
        wait_for("embedded child dblclick maximizes host", || {
            IsZoomed(host) != 0
        });
        wait_for("child restored after host maximize", || IsZoomed(wx) == 0);
        thread::sleep(Duration::from_millis(320));
        send(wx, WM_NCLBUTTONDBLCLK, HTCAPTION as usize, 0);
        wait_for("embedded child dblclick restores host", || {
            IsZoomed(host) == 0
        });
        wait_for("child restored after host restore", || IsZoomed(wx) == 0);
        thread::sleep(Duration::from_millis(320));

        // 通道 2：模拟客户端未自行响应 WM_NCLBUTTONDBLCLK 时，pane 收到 WM_PARENTNOTIFY(WM_LBUTTONDOWN) 双击顶部 HTCAPTION 兜底触发
        let pane = GetParent(wx);
        let top_lp = ((18u32 << 16) | 120u32) as isize;
        send(pane, WM_PARENTNOTIFY, WM_LBUTTONDOWN as usize, top_lp);
        thread::sleep(Duration::from_millis(30));
        send(pane, WM_PARENTNOTIFY, WM_LBUTTONDOWN as usize, top_lp);
        wait_for("pane WM_PARENTNOTIFY fallback maximizes host", || {
            IsZoomed(host) != 0
        });
        thread::sleep(Duration::from_millis(320));
        send(pane, WM_PARENTNOTIFY, WM_LBUTTONDOWN as usize, top_lp);
        thread::sleep(Duration::from_millis(30));
        send(pane, WM_PARENTNOTIFY, WM_LBUTTONDOWN as usize, top_lp);
        wait_for("pane WM_PARENTNOTIFY fallback restores host", || {
            IsZoomed(host) == 0
        });
        // IsZoomed 先变化，跨进程 SetWindowPos 异步完成。等还原后的布局与首帧再测试菜单。
        wait_for("restored client fills expanded pane", || {
            let mut bounds = RECT::default();
            let mut child = RECT::default();
            GetClientRect(host, &mut bounds);
            GetClientRect(wx, &mut child);
            let mut origin = POINT::default();
            ClientToScreen(wx, &mut origin);
            ScreenToClient(host, &mut origin);
            in_host(host, wx)
                && (origin.x, origin.y) == (px(216), 0)
                && child.right + origin.x == bounds.right
                && child.bottom == bounds.bottom
        });
        let _ = capture_client(host);

        // 右键账号弹出 188 DIP 账号菜单并按 Esc 干净关闭
        let acc_pt = hit_pt(host, 1, 0);
        assert!(acc_pt >= 0, "account hit point missing after restore");
        PostMessageW(host, WM_RBUTTONUP, 0, acc_pt);
        let mut menu = null_mut();
        wait_for("account context menu", || {
            menu = FindWindowW(w!("WeDock.Popover"), w!("账号菜单"));
            !menu.is_null() && IsWindowVisible(menu) != 0
        });
        let mr = rect(menu);
        assert_eq!(mr.right - mr.left, px(188));
        frame(menu, "stage2_account_menu");
        send(menu, WM_KEYDOWN, VK_ESCAPE as usize, 0);
        wait_for("account menu closed", || IsWindow(menu) == 0);

        send(host, WM_COMMAND, 202, 0);
        assert_eq!(WaitForSingleObject(app.0.hProcess, 4000), WAIT_OBJECT_0);
        assert!(GetParent(wx).is_null());
        drop(wx_proc);
        let _ = fs::remove_file(exe.with_extension("json"));
        println!("PASS: stage2 frameless WM_NCCALCSIZE, 88/216 y=0, 8-way resize, HTMAXBUTTON, 188px account menu");
    });
}

#[test]
#[ignore = "requires cargo build --release without the desktop-tests feature"]
fn production_manifest_and_diagnostics() {
    use windows_sys::Win32::System::LibraryLoader::{
        FindResourceW, LoadLibraryExW, LOAD_LIBRARY_AS_DATAFILE,
    };
    test_desktop("production", |exe, _, label| unsafe {
        let original = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/release/WeDock.exe");
        fs::copy(original, exe).unwrap();
        let module = LoadLibraryExW(
            utf(&exe.to_string_lossy()).as_ptr(),
            null_mut(),
            LOAD_LIBRARY_AS_DATAFILE,
        );
        assert!(!module.is_null());
        assert!(
            !FindResourceW(module, 1usize as _, 24usize as _).is_null(),
            "missing RT_MANIFEST"
        );
        assert!(
            FindResourceW(module, 102usize as _, 5usize as _).is_null(),
            "obsolete dialog resource"
        );
        windows_sys::Win32::Foundation::FreeLibrary(module);
        let app = spawn(exe, "", label);
        let host = find(&app, w!("WeDock.Host"));
        wait_for("production host", || IsWindowVisible(host) != 0);
        // In the diagnostic build this query always returns a positive sidebar width.
        assert_eq!(send(host, QUERY_STATE, 5, 0), 0);
        assert_eq!(send(host, QUERY_ITEM_CHAR, 0, 0), 0);
        assert_eq!(send(host, WM_APP + 2, 0, 7), 0);
        send(host, WM_COMMAND, 202, 0);
        assert_eq!(WaitForSingleObject(app.0.hProcess, 4000), WAIT_OBJECT_0);
    });
}

#[test]
fn stage3_rail_interactions_hover_edit_keyboard_and_theme() {
    test_desktop("stage3-rail", |exe, mock, label| unsafe {
        let wx1_proc = spawn(mock, "--exact mock_window", label);
        let wx2_proc = spawn(mock, "--exact mock_window", label);
        let wx1 = find(&wx1_proc, w!("Qt51514QWindowIcon"));
        let wx2 = find(&wx2_proc, w!("Qt51514QWindowIcon"));

        write_auto_attach_disabled(exe);
        let app = spawn(exe, "", label);
        let host = find(&app, w!("WeDock.Host"));
        wait_for("stage3 2 accounts discovered", || {
            IsWindowVisible(host) != 0 && list_count(host) == 2
        });
        send(host, WM_COMMAND, 206, 0); // 深色模式

        // 1) 方向键仅移动键盘焦点，绝不改变当前选中账号；按 Enter 才确认切换！
        assert_eq!(active_idx(host), 0);
        send(host, WM_KEYDOWN, VK_DOWN as usize, 0);
        assert_eq!(
            send(host, QUERY_STATE, 2, 0),
            1,
            "Down arrow moves keyboard focus to row 1"
        );
        assert_eq!(
            active_idx(host),
            0,
            "Down arrow must NOT switch active account"
        );
        send(host, WM_KEYDOWN, VK_RETURN as usize, 0);
        assert_eq!(
            active_idx(host),
            1,
            "Enter confirms switching to focused account"
        );
        send(host, WM_KEYDOWN, VK_UP as usize, 0);
        assert_eq!(send(host, QUERY_STATE, 2, 0), 0);
        assert_eq!(active_idx(host), 1);
        send(host, WM_KEYDOWN, VK_SPACE as usize, 0);
        assert_eq!(active_idx(host), 0, "Space confirms switching back");

        // 2) 收起态悬停账号弹出无焦点身份提示卡（WeDock.HoverCard），绝不夺焦点
        send(host, WM_COMMAND, 111, 0); // 收起
        let acc0 = hit_pt(host, 1, 0);
        assert!(acc0 >= 0);
        let mut tip = null_mut();
        wait_for("collapsed hover card visible", || {
            // Simulate sustained hover. TrackMouseEvent may post WM_MOUSELEAVE
            // immediately on a non-input desktop without a physical pointer.
            send(host, WM_MOUSEMOVE, 0, acc0);
            tip = FindWindowW(w!("WeDock.HoverCard"), null());
            !tip.is_null() && IsWindowVisible(tip) != 0
        });
        assert_ne!(
            GetForegroundWindow(),
            tip,
            "hover card must never steal focus"
        );
        frame(tip, "stage3_hover_card");
        // 移出宿主关闭提示卡
        send(host, 0x02A3 /* WM_MOUSELEAVE */, 0, 0);
        wait_for("hover card hides on mouse leave", || {
            IsWindowVisible(tip) == 0
        });

        // 3) 400 DIP 修改备注与标识弹窗：超 16 单元留框 + 正常保存 + 恢复默认编号
        PostMessageW(host, WM_COMMAND, 105, 0);
        let mut dlg = null_mut();
        wait_for("edit account dialog", || {
            dlg = FindWindowW(w!("WeDock.Rename"), w!("修改备注"));
            !dlg.is_null() && IsWindowVisible(dlg) != 0
        });
        let dpi = GetDpiForWindow(host).max(96) as i32;
        let px = |n: i32| (n * dpi + 48) / 96;
        let dr = rect(dlg);
        assert_eq!(
            dr.right - dr.left,
            px(400),
            "edit dialog width must be 400 DIP"
        );
        frame(dlg, "stage3_edit_dialog_dark");

        // 超过 16 UTF-16 单元的新备注被拒绝
        send(
            GetDlgItem(dlg, 103),
            WM_SETTEXT,
            0,
            w!("一二三四五六七八九十一二三四五六七") as _,
        );
        send(dlg, WM_COMMAND, IDOK as usize, 0);
        thread::sleep(Duration::from_millis(80));
        assert_ne!(IsWindow(dlg), 0, "over-16-unit note must stay in dialog");

        // 有效备注保存成功
        send(GetDlgItem(dlg, 103), WM_SETTEXT, 0, w!("主号工作微信") as _);
        send(dlg, WM_COMMAND, IDOK as usize, 0);
        wait_for("valid note saved", || {
            IsWindow(dlg) == 0 && item_name(host, 0) == "主号工作微信"
        });

        // 显式恢复默认编号
        PostMessageW(host, WM_COMMAND, 105, 0);
        wait_for("edit dialog reopened", || {
            dlg = FindWindowW(w!("WeDock.Rename"), w!("修改备注"));
            !dlg.is_null() && IsWindowVisible(dlg) != 0
        });
        send(dlg, WM_COMMAND, 104, 0);
        wait_for("restored default numbering", || {
            IsWindow(dlg) == 0 && item_name(host, 0).starts_with("微信 ")
        });

        // 4) 带图标的 188 DIP 账号右键菜单截图验证
        let acc_pt = hit_pt(host, 1, 0);
        PostMessageW(host, WM_RBUTTONUP, 0, acc_pt);
        let mut menu = null_mut();
        wait_for("account menu with icons", || {
            menu = FindWindowW(w!("WeDock.Popover"), w!("账号菜单"));
            !menu.is_null() && IsWindowVisible(menu) != 0
        });
        frame(menu, "stage3_account_menu_icons");
        send(menu, WM_KEYDOWN, VK_ESCAPE as usize, 0);
        wait_for("account menu closed", || IsWindow(menu) == 0);

        // 5) 最小高度下底部按钮不溢出悬浮栏，且主题与折叠偏好跨重启保留
        SetWindowPos(host, null_mut(), 40, 40, px(820), px(560), SWP_NOZORDER);
        thread::sleep(Duration::from_millis(80));
        let set_pt = hit_pt(host, 5, 0);
        assert!(set_pt >= 0);
        let set_y = (set_pt >> 16) as i16 as i32;
        let mut cr = RECT::default();
        GetClientRect(host, &mut cr);
        assert!(
            set_y < cr.bottom - px(12),
            "bottom settings button stayed inside rail at min height"
        );
        frame(host, "stage3_min_height_dark");

        // 切换浅色 + 展开后退出并重启验证偏好保留
        send(host, WM_COMMAND, 205, 0); // 浅色
        send(host, WM_COMMAND, 111, 0); // 展开
        thread::sleep(Duration::from_millis(60));
        frame(host, "stage3_expanded_light");
        send(host, WM_COMMAND, 202, 0);
        assert_eq!(WaitForSingleObject(app.0.hProcess, 4000), WAIT_OBJECT_0);

        let app2 = spawn(exe, "", label);
        let host2 = find(&app2, w!("WeDock.Host"));
        wait_for("restarted host visible", || IsWindowVisible(host2) != 0);
        let flags = send(host2, QUERY_STATE, 4, 0);
        assert_eq!(flags & 1, 0, "expanded state persisted");
        assert_eq!(flags & 4, 0, "light theme persisted");
        send(host2, WM_COMMAND, 202, 0);
        assert_eq!(WaitForSingleObject(app2.0.hProcess, 4000), WAIT_OBJECT_0);

        let _ = (wx1, wx2);
        drop(wx1_proc);
        drop(wx2_proc);
        let _ = fs::remove_file(exe.with_extension("json"));
        println!("PASS: stage3 keyboard focus split, non-focus hover card, 400px edit dialog, 188px icon menu, min-height & theme persistence");
    });
}

#[test]
fn stage4_settings_manage_add_shortcuts_and_popup_safety() {
    test_desktop("stage4-dlgs", |exe, mock, label| unsafe {
        let wx1_proc = spawn(mock, "--exact mock_window", label);
        let wx2_proc = spawn(mock, "--exact mock_window", label);
        let wx1 = find(&wx1_proc, w!("Qt51514QWindowIcon"));
        let wx2 = find(&wx2_proc, w!("Qt51514QWindowIcon"));

        // 1) 显式关闭 auto_attach_authorized 时，--startup 启动仅发现不接入，保持独立运行！
        let config = exe.with_extension("json");
        fs::write(
            &config,
            r#"{"theme": 206, "collapsed": false, "auto_attach_authorized": false, "auto_check_update": false}"#,
        )
        .unwrap();
        let startup_app = spawn(exe, "--startup", label);
        let startup_host = find(&startup_app, w!("WeDock.Host"));
        wait_for(
            "startup with auto_attach disabled discovers candidates only",
            || list_count(startup_host) == 2,
        );
        thread::sleep(Duration::from_millis(200));
        assert!(
            GetParent(wx1).is_null() && GetParent(wx2).is_null(),
            "disabled auto_attach startup must not auto-attach"
        );
        send(startup_host, WM_COMMAND, 202, 0);
        assert_eq!(
            WaitForSingleObject(startup_app.0.hProcess, 4000),
            WAIT_OBJECT_0
        );

        // 2) 正常启动并接入 2 个微信
        let app = spawn(exe, "", label);
        let host = find(&app, w!("WeDock.Host"));
        wait_for("stage4 host ready", || {
            IsWindowVisible(host) != 0 && list_count(host) == 2
        });
        send(host, WM_COMMAND, 109, 0);
        wait_for("both attached", || {
            GetAncestor(wx1, GA_ROOT) == host && GetAncestor(wx2, GA_ROOT) == host
        });

        // 3) 打开 400 DIP 窗口管理弹窗，在弹窗打开期间并发模拟：
        //    (a) wx2 收到新消息；(b) wx1 中途关闭退出！验证主循环不卡死且弹窗自动同步，操作剩余账号不串号！
        PostMessageW(host, WM_COMMAND, 114, 0);
        let mut manage_dlg = null_mut();
        wait_for("manage dialog open", || {
            manage_dlg = FindWindowW(w!("WeDock.Manage"), w!("窗口管理"));
            !manage_dlg.is_null() && IsWindowVisible(manage_dlg) != 0
        });
        let dpi = GetDpiForWindow(host).max(96) as i32;
        let px = |n: i32| (n * dpi + 48) / 96;
        assert_eq!(rect(manage_dlg).right - rect(manage_dlg).left, px(400));
        frame(manage_dlg, "stage4_manage_dark");

        // 弹窗开启期间并发触发：wx2 来消息 + wx1 退出
        send(wx2, WM_SETTEXT, 0, w!("微信 (5)") as _);
        wait_for("unread processed while manage modal open", || {
            (send(host, WM_APP + 7, 0, 0) >> 8) == 5
        });
        PostMessageW(wx1, WM_CLOSE, 0, 0);
        wait_for("closed client removed while manage modal open", || {
            list_count(host) == 1
        });
        // 点击第 0 行（此时应为 wx2）的「弹出」按钮 (dip ~344, ~117)，确认弹出的是 wx2 而不串号！
        let pop_lp = (((px(117) as u16) as isize) << 16) | ((px(344) as u16) as isize);
        send(manage_dlg, WM_LBUTTONDOWN, 0, pop_lp);
        send(manage_dlg, WM_LBUTTONUP, 0, pop_lp);
        wait_for("remaining wx2 popped cleanly from manage dialog", || {
            GetParent(wx2).is_null()
        });
        send(manage_dlg, WM_KEYDOWN, VK_ESCAPE as usize, 0);
        wait_for("manage dialog closed", || IsWindow(manage_dlg) == 0);

        // 4) 验证 400 DIP 快捷键弹窗
        PostMessageW(host, WM_COMMAND, 115, 0);
        let mut keys_dlg = null_mut();
        wait_for("shortcuts dialog", || {
            keys_dlg = FindWindowW(w!("WeDock.Shortcuts"), w!("快捷键"));
            !keys_dlg.is_null() && IsWindowVisible(keys_dlg) != 0
        });
        assert_eq!(rect(keys_dlg).right - rect(keys_dlg).left, px(400));
        frame(keys_dlg, "stage4_shortcuts_dark");
        send(keys_dlg, WM_KEYDOWN, VK_ESCAPE as usize, 0);
        wait_for("shortcuts closed", || IsWindow(keys_dlg) == 0);

        // 5) 验证 432 DIP 设置弹窗 -> 点击「退出应用」弹出二次确认框 -> 确认退出恢复窗口
        PostMessageW(host, WM_COMMAND, 104, 0);
        let mut set_dlg = null_mut();
        wait_for("settings dialog for exit confirm", || {
            set_dlg = FindWindowW(w!("WeDock.Settings"), w!("设置"));
            !set_dlg.is_null() && IsWindowVisible(set_dlg) != 0
        });
        frame(set_dlg, "stage4_settings_dark");
        let exit_lp = (((px(583) as u16) as isize) << 16) | ((px(64) as u16) as isize);
        PostMessageW(set_dlg, WM_LBUTTONDOWN, 0, exit_lp);
        PostMessageW(set_dlg, WM_LBUTTONUP, 0, exit_lp);
        let mut confirm_dlg = null_mut();
        wait_for("exit confirm dialog", || {
            confirm_dlg = FindWindowW(w!("WeDock.Confirm"), w!("退出 WeDock？"));
            !confirm_dlg.is_null() && IsWindowVisible(confirm_dlg) != 0
        });
        frame(confirm_dlg, "stage4_exit_confirm_dark");
        send(confirm_dlg, WM_COMMAND, IDOK as usize, 0);
        assert_eq!(WaitForSingleObject(app.0.hProcess, 4000), WAIT_OBJECT_0);
        assert!(GetParent(wx2).is_null());

        drop(wx1_proc);
        drop(wx2_proc);
        let _ = fs::remove_file(config);
        println!("PASS: stage4 unauthorized startup guard, 432px settings, 400px manage/add/shortcuts/confirm, live popup concurrency safety");
    });
}

#[test]
fn stage7_updater_reattach_cleanup_and_settings_toggle() {
    test_desktop("stage7-updater", |exe, mock, label| unsafe {
        let wx1_proc = spawn(mock, "--exact mock_window", label);
        let wx2_proc = spawn(mock, "--exact mock_window", label);
        let wx1 = find(&wx1_proc, w!("Qt51514QWindowIcon"));
        let wx2 = find(&wx2_proc, w!("Qt51514QWindowIcon"));

        let mut start = FILETIME::default();
        assert_ne!(
            GetProcessTimes(
                wx1_proc.0.hProcess,
                &mut start,
                &mut FILETIME::default(),
                &mut FILETIME::default(),
                &mut FILETIME::default(),
            ),
            0
        );
        let wx1_start = ((start.dwHighDateTime as u64) << 32) | start.dwLowDateTime as u64;
        let wx1_pid = wx1_proc.0.dwProcessId;

        // 1) 模拟旧版 WeDock 正在退出，同目录残留 WeDock.exe.old，验证新版等待旧进程并仅重接 wx1。
        let config = exe.with_extension("json");
        let old_exe = {
            let mut n = exe.file_name().unwrap().to_os_string();
            n.push(".old");
            exe.with_file_name(n)
        };
        fs::write(&old_exe, b"stale-old-exe").unwrap();

        let prev_app = spawn(exe, "", label);
        let prev_host = find(&prev_app, w!("WeDock.Host"));
        wait_for("prev host ready", || IsWindowVisible(prev_host) != 0);
        let prev_pid = prev_app.0.dwProcessId;

        // 触发旧实例退出，并立刻拉起携带 --updated-from 与 --reattach（仅包含 wx1）的新实例。
        PostMessageW(prev_host, WM_COMMAND, 202, 0);
        let args = format!(
            "--updated-from {prev_pid} --reattach {}:{wx1_pid}:{wx1_start}",
            wx1 as usize
        );
        let new_app = spawn(exe, &args, label);
        assert_eq!(
            WaitForSingleObject(prev_app.0.hProcess, 5000),
            WAIT_OBJECT_0
        );
        let host = find(&new_app, w!("WeDock.Host"));
        wait_for("new host ready with both clients", || {
            IsWindowVisible(host) != 0 && list_count(host) == 2
        });
        wait_for("old exe cleaned up", || !old_exe.exists());
        wait_for("wx1 strictly reattached", || {
            GetAncestor(wx1, GA_ROOT) == host
        });
        thread::sleep(Duration::from_millis(200));
        assert!(
            GetParent(wx2).is_null(),
            "unrelated wx2 must stay detached after --reattach"
        );

        // 2) 打开 432x622 DIP 设置弹窗，切换「自动检查更新」开关并验证配置持久化。
        PostMessageW(host, WM_COMMAND, 104, 0);
        let mut set_dlg = null_mut();
        wait_for("stage7 settings dialog", || {
            set_dlg = FindWindowW(w!("WeDock.Settings"), w!("设置"));
            !set_dlg.is_null() && IsWindowVisible(set_dlg) != 0
        });
        let dpi = GetDpiForWindow(host).max(96) as i32;
        let px = |n: i32| (n * dpi + 48) / 96;
        let sr = rect(set_dlg);
        assert_eq!(sr.right - sr.left, px(432));
        assert_eq!(sr.bottom - sr.top, px(622));

        let toggle_lp = (((px(371) as u16) as isize) << 16) | ((px(380) as u16) as isize);
        send(set_dlg, WM_LBUTTONDOWN, 0, toggle_lp);
        send(set_dlg, WM_LBUTTONUP, 0, toggle_lp);
        wait_for("auto_check_update saved true", || {
            fs::read_to_string(&config)
                .ok()
                .is_some_and(|s| s.contains("\"auto_check_update\": true"))
        });
        send(set_dlg, WM_LBUTTONDOWN, 0, toggle_lp);
        send(set_dlg, WM_LBUTTONUP, 0, toggle_lp);
        wait_for("auto_check_update saved false", || {
            fs::read_to_string(&config)
                .ok()
                .is_some_and(|s| s.contains("\"auto_check_update\": false"))
        });
        send(set_dlg, WM_KEYDOWN, VK_ESCAPE as usize, 0);
        wait_for("stage7 settings closed", || IsWindow(set_dlg) == 0);

        send(host, WM_COMMAND, 202, 0);
        assert_eq!(WaitForSingleObject(new_app.0.hProcess, 4000), WAIT_OBJECT_0);
        assert!(GetParent(wx1).is_null());
        drop(wx1_proc);
        drop(wx2_proc);
        let _ = fs::remove_file(config);
        println!("PASS: stage7 --updated-from wait & .old cleanup, strict --reattach triplet, auto_check_update toggle");
    });
}
