unsafe extern "system" fn mock_list_proc(w: HWND, m: u32, wp: usize, lp: isize) -> isize {
    if m == WM_COMMAND {
        let id = wp & 0xffff;
        let parent = GetParent(w);
        if !parent.is_null() && id != 0 {
            SetPropW(parent, w!("WEDOCK_SESSION"), id as HANDLE);
        }
        return 0;
    }
    DefWindowProcW(w, m, wp, lp)
}

unsafe extern "system" fn mock_wx_cell_proc(w: HWND, m: u32, wp: usize, lp: isize) -> isize {
    // 模拟真实微信 4.x Qt ChatSessionCell：不暴露按钮 Invoke，只靠父窗口接收客户区坐标点击，并在头像右上角绘制红点或红数字角标。
    if matches!(m, WM_PAINT | WM_PRINTCLIENT | WM_PRINT) {
        let mut ps = PAINTSTRUCT::default();
        let dc = if m == WM_PAINT {
            BeginPaint(w, &mut ps)
        } else {
            wp as HDC
        };
        let mut r = RECT::default();
        GetClientRect(w, &mut r);
        let bg = CreateSolidBrush(0x00242020);
        FillRect(dc, &r, bg);
        DeleteObject(bg);
        let mode = GetWindowLongPtrW(w, GWLP_USERDATA);
        if mode == 1 {
            // 8x8 服务号/免打扰纯小红点（不应被识别为普通数字未读）
            let red = CreateSolidBrush(0x005151fa);
            FillRect(
                dc,
                &RECT {
                    left: 44,
                    top: 10,
                    right: 52,
                    bottom: 18,
                },
                red,
            );
            DeleteObject(red);
        } else if mode == 2 {
            // 15x15 普通未读红底白字「1」角标（对应真实微信 4.x (48,14) 位置）
            let red = CreateSolidBrush(0x005151fa);
            let white = CreateSolidBrush(0x00ffffff);
            FillRect(
                dc,
                &RECT {
                    left: 40,
                    top: 6,
                    right: 56,
                    bottom: 22,
                },
                red,
            );
            FillRect(
                dc,
                &RECT {
                    left: 47,
                    top: 9,
                    right: 50,
                    bottom: 19,
                },
                white,
            );
            DeleteObject(red);
            DeleteObject(white);
        }
        if m == WM_PAINT {
            EndPaint(w, &ps);
        }
        return 0;
    }
    DefWindowProcW(w, m, wp, lp)
}

unsafe fn paint_mock_badge(w: HWND, dc: HDC, count: usize) {
    let mut r = RECT::default();
    GetClientRect(w, &mut r);
    FillRect(dc, &r, GetStockObject(WHITE_BRUSH));
    let px = |n: i32| n * (GetDpiForWindow(w) as i32) / 96;
    let paint = |x, y, color| {
        let brush = CreateSolidBrush(color);
        FillRect(
            dc,
            &RECT {
                left: px(x),
                top: px(y),
                right: px(x + 10),
                bottom: px(y + 10),
            },
            brush,
        );
        DeleteObject(brush);
    };
    if count == 99 {
        paint(37, 91, 0x5151fa);
    } else if count > 0 {
        let text = if count > 99 {
            "99+".into()
        } else {
            count.to_string()
        };
        let padding = 4 * (text.len() as i32 - 1);
        let mut rect = RECT {
            left: px(30 - padding),
            top: px(90),
            right: px(46 + padding),
            bottom: px(106),
        };
        let red = CreateSolidBrush(0x5151fa);
        FillRect(dc, &rect, red);
        DeleteObject(red);
        let font = CreateFontW(
            -px(12),
            0,
            0,
            0,
            600,
            0,
            0,
            0,
            1,
            0,
            0,
            4,
            0,
            w!("Segoe UI"),
        );
        let old = SelectObject(dc, font);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, 0xffffff);
        DrawTextW(
            dc,
            utf(&text).as_ptr(),
            -1,
            &mut rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        SelectObject(dc, old);
        DeleteObject(font);
    }
    paint(24, 108, 0x303030);
}

unsafe fn paint_mock_avatar(w: HWND, dc: HDC) {
    let color = GetPropW(w, w!("WEDOCK_AVATAR")) as usize;
    if color != 0 {
        let brush = CreateSolidBrush(color as u32);
        FillRect(
            dc,
            &RECT {
                left: 8,
                top: 8,
                right: 32,
                bottom: 32,
            },
            brush,
        );
        DeleteObject(brush);
        FillRect(
            dc,
            &RECT {
                left: 10,
                top: 10,
                right: 15,
                bottom: 30,
            },
            GetStockObject(WHITE_BRUSH),
        );
    }
}

unsafe extern "system" fn mock_sub_proc(w: HWND, m: u32, wp: usize, lp: isize) -> isize {
    let parent = GetParent(w);
    let count = GetWindowLongPtrW(parent, GWLP_USERDATA) as usize;
    match m {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(w, &mut ps);
            paint_mock_badge(w, dc, count);
            paint_mock_avatar(parent, dc);
            EndPaint(w, &ps);
            0
        }
        WM_PRINTCLIENT | WM_PRINT => {
            if !GetPropW(parent, w!("WEDOCK_TRACK_DOCK")).is_null() {
                SetPropW(parent, w!("WEDOCK_PRINT_SEEN"), 1 as HANDLE);
            }
            if GetWindowLongPtrW(w, GWLP_USERDATA) == 0 {
                paint_mock_badge(w, wp as HDC, count);
                paint_mock_avatar(parent, wp as HDC);
            }
            0
        }
        _ => DefWindowProcW(w, m, wp, lp),
    }
}

unsafe extern "system" fn mock_tab_proc(w: HWND, m: u32, wp: usize, lp: isize) -> isize {
    let owner = GetParent(w);
    if !owner.is_null() && !GetPropW(owner, w!("WEDOCK_TRACK_DOCK")).is_null() {
        match m {
            WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK | BM_CLICK => {
                SetPropW(owner, w!("WEDOCK_CLICK_SEEN"), 1 as HANDLE);
            }
            WM_PRINT | WM_PRINTCLIENT => {
                SetPropW(owner, w!("WEDOCK_PRINT_SEEN"), 1 as HANDLE);
            }
            _ => {}
        }
    }
    DefWindowProcW(w, m, wp, lp)
}

unsafe extern "system" fn mock_proc(w: HWND, m: u32, wp: usize, lp: isize) -> isize {
    if m == WM_SHOWWINDOW && wp == 0 && lp == 0 && !GetPropW(w, w!("WeDock.Test.GuardHide")).is_null() {
        SetPropW(w, w!("WeDock.Test.GuardHide"), 2 as HANDLE);
    }
    if matches!(
        m,
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK | BM_CLICK
    ) && !GetPropW(w, w!("WEDOCK_TRACK_DOCK")).is_null()
    {
        SetPropW(w, w!("WEDOCK_CLICK_SEEN"), 1 as HANDLE);
    }
    if matches!(m, WM_SIZE | WM_PRINT | WM_PRINTCLIENT)
        && !GetPropW(w, w!("WEDOCK_TRACK_DOCK")).is_null()
    {
        if m == WM_SIZE
            && wp == SIZE_RESTORED as usize
            && ((lp & 0xffff) <= 1 || ((lp >> 16) & 0xffff) <= 1)
        {
            SetPropW(w, w!("WEDOCK_TINY_SIZE"), 1 as HANDLE);
        }
        if m == WM_PRINT || (m == WM_PRINTCLIENT && lp != 0) {
            SetPropW(w, w!("WEDOCK_PRINT_SEEN"), 1 as HANDLE);
        }
    }
    match m {
        WM_ACTIVATE => {
            let active = (wp as u16) != (WA_INACTIVE as u16);
            let state = if active { 2usize } else { 1usize };
            SetPropW(w, w!("WEDOCK_ACT"), state as HANDLE);
            DefWindowProcW(w, m, wp, lp)
        }
        MOCK_ACTIVE_STATE => GetPropW(w, w!("WEDOCK_ACT")) as isize,
        MOCK_STALL => {
            // Block only this mock's message pump; always recover if the test aborts.
            let end = Instant::now() + Duration::from_secs(12);
            SetPropW(w, w!("WEDOCK_STALLED"), 1 as HANDLE);
            while Instant::now() < end && !GetPropW(w, w!("WEDOCK_STALLED")).is_null() {
                thread::sleep(Duration::from_millis(20));
            }
            RemovePropW(w, w!("WEDOCK_STALLED"));
            0
        }
        WM_CANCELMODE => {
            let cnt = (GetPropW(w, w!("WEDOCK_CANCEL_CNT")) as usize).saturating_add(1);
            SetPropW(w, w!("WEDOCK_CANCEL_CNT"), cnt as HANDLE);
            DefWindowProcW(w, m, wp, lp)
        }
        MOCK_CANCEL_COUNT => {
            let v = GetPropW(w, w!("WEDOCK_CANCEL_CNT")) as isize;
            if wp != 0 {
                RemovePropW(w, w!("WEDOCK_CANCEL_CNT"));
            }
            v
        }
        MOCK_DELAY_POS => {
            if wp > 0 {
                SetPropW(w, w!("WEDOCK_DELAY_POS_MS"), wp as HANDLE);
            } else {
                RemovePropW(w, w!("WEDOCK_DELAY_POS_MS"));
            }
            RemovePropW(w, w!("WEDOCK_DELAY_UNTIL"));
            0
        }
        WM_WINDOWPOSCHANGING => {
            let delay_ms = GetPropW(w, w!("WEDOCK_DELAY_POS_MS")) as u64;
            if delay_ms > 0 && (GetWindowLongW(w, GWL_STYLE) as u32 & WS_CHILD) != 0 {
                let wp_ptr = lp as *mut WINDOWPOS;
                if !wp_ptr.is_null() && ((*wp_ptr).flags & SWP_NOSIZE) == 0 {
                    let now = GetTickCount64();
                    let until = GetPropW(w, w!("WEDOCK_DELAY_UNTIL")) as u64;
                    if until == 0 {
                        SetPropW(
                            w,
                            w!("WEDOCK_DELAY_UNTIL"),
                            now.saturating_add(delay_ms) as HANDLE,
                        );
                        (*wp_ptr).flags |= SWP_NOSIZE | SWP_NOMOVE;
                    } else if now < until {
                        (*wp_ptr).flags |= SWP_NOSIZE | SWP_NOMOVE;
                    } else {
                        RemovePropW(w, w!("WEDOCK_DELAY_POS_MS"));
                        RemovePropW(w, w!("WEDOCK_DELAY_UNTIL"));
                    }
                }
            }
            DefWindowProcW(w, m, wp, lp)
        }
        WM_MOVE => {
            let cnt = (GetPropW(w, w!("WEDOCK_MOVE_CNT")) as usize).saturating_add(1);
            SetPropW(w, w!("WEDOCK_MOVE_CNT"), cnt as HANDLE);
            SetPropW(w, w!("WEDOCK_MOVE_LP"), lp as HANDLE);
            let x = (lp & 0xffff) as i16 as i32;
            if x < -100 {
                SetPropW(w, w!("WEDOCK_MOVE_OFFSCREEN"), 1 as HANDLE);
            }
            DefWindowProcW(w, m, wp, lp)
        }
        MOCK_MOVE_INFO => match wp {
            0 => GetPropW(w, w!("WEDOCK_MOVE_LP")) as isize,
            1 => GetPropW(w, w!("WEDOCK_MOVE_CNT")) as isize,
            2 => GetPropW(w, w!("WEDOCK_MOVE_OFFSCREEN")) as isize,
            3 => {
                RemovePropW(w, w!("WEDOCK_MOVE_CNT"));
                RemovePropW(w, w!("WEDOCK_MOVE_LP"));
                RemovePropW(w, w!("WEDOCK_MOVE_OFFSCREEN"));
                RemovePropW(w, w!("WEDOCK_MOVE_HIDDEN"));
                0
            }
            _ => 0,
        },
        WM_LBUTTONUP => {
            let x = (lp & 0xffff) as i16 as i32;
            let y = ((lp >> 16) & 0xffff) as i16 as i32;
            // 模拟真实微信 4.x 在发现/通讯录页点击左侧「微信」Tab 切回会话列表页。
            if GetPropW(w, w!("WEDOCK_WX_PAGE")) as usize != 0
                && (12..52).contains(&x)
                && (80..116).contains(&y)
            {
                RemovePropW(w, w!("WEDOCK_WX_PAGE"));
                SendMessageW(w, MOCK_SESSIONS, 1, 0);
                return DefWindowProcW(w, m, wp, lp);
            }
            // 模拟真实微信 4.x 主窗接收客户区坐标点击切换会话（验证 post_client_click 路径）。
            if !GetPropW(w, w!("WEDOCK_WX_CLICK")).is_null()
                && (68..308).contains(&x)
                && (80..340).contains(&y)
            {
                let id = [101usize, 104, 102, 103][((y - 80) / 65) as usize];
                SetPropW(w, w!("WEDOCK_SESSION"), id as HANDLE);
            }
            DefWindowProcW(w, m, wp, lp)
        }
        WM_NCCALCSIZE if wp != 0 && !GetPropW(w, w!("WEDOCK_NC")).is_null() => {
            let params = &mut *(lp as *mut NCCALCSIZE_PARAMS);
            params.rgrc[0].left += 8;
            params.rgrc[0].right -= 8;
            params.rgrc[0].bottom -= 8;
            0
        }
        WM_NCPAINT if !GetPropW(w, w!("WEDOCK_NC")).is_null() => {
            let dc = GetWindowDC(w);
            if !dc.is_null() {
                let mut r = RECT::default();
                GetWindowRect(w, &mut r);
                let local = RECT {
                    left: 0,
                    top: 0,
                    right: r.right - r.left,
                    bottom: r.bottom - r.top,
                };
                FillRect(dc, &local, GetStockObject(BLACK_BRUSH));
                ReleaseDC(w, dc);
            }
            0
        }
        MOCK_NC_FRAME => {
            SetPropW(w, w!("WEDOCK_NC"), wp as HANDLE);
            SetWindowPos(
                w,
                null_mut(),
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            0
        }
        WM_CREATE => {
            CreateWindowExW(
                0,
                w!("EDIT"),
                null(),
                WS_VISIBLE | WS_CHILD | WS_BORDER,
                120,
                120,
                280,
                40,
                w,
                42 as _,
                GetModuleHandleW(null()),
                null(),
            );
            0
        }
        x if x == WM_APP + 319 => {
            SetPropW(w, w!("WeDock.Test.FocusMain"), 1 as HANDLE);
            SetFocus(w);
            0
        }
        x if x == WM_APP + 320 => {
            if wp != 0 { SetCapture(w); } else { ReleaseCapture(); }
            0
        }
        WM_SETFOCUS => {
            if GetPropW(w, w!("WeDock.Test.FocusMain")).is_null() {
                SetFocus(GetDlgItem(w, 42));
            }
            0
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(w, &mut ps);
            SendMessageW(w, WM_PRINTCLIENT, dc as usize, 0);
            EndPaint(w, &ps);
            0
        }
        WM_PRINTCLIENT | WM_PRINT => {
            let dc = wp as HDC;
            if gallery::paint_if_demo(w, dc) {
                return 0;
            }
            if !GetPropW(w, w!("WEDOCK_BLACK")).is_null() {
                let mut r = RECT::default();
                GetClientRect(w, &mut r);
                FillRect(dc, &r, GetStockObject(BLACK_BRUSH));
                return 0;
            }
            paint_mock_badge(w, dc, GetWindowLongPtrW(w, GWLP_USERDATA) as usize);
            paint_mock_avatar(w, dc);
            if GetPropW(w, w!("WEDOCK_WX_CLICK")) as usize != 0 {
                // 按与真实微信 4.x 会话列表相同的客户区坐标绘制：第 0/1 行 8x8 纯小红点，第 2 行 16x16 红底白字「1」。
                let bg = CreateSolidBrush(0x00242020);
                let red = CreateSolidBrush(0x005151fa);
                let white = CreateSolidBrush(0x00ffffff);
                FillRect(
                    dc,
                    &RECT {
                        left: 68,
                        top: 80,
                        right: 308,
                        bottom: 340,
                    },
                    bg,
                );
                for row in [0i32, 1] {
                    let y = 80 + row * 65;
                    FillRect(
                        dc,
                        &RECT {
                            left: 68 + 44,
                            top: y + 10,
                            right: 68 + 52,
                            bottom: y + 18,
                        },
                        red,
                    );
                }
                let y2 = 80 + 2 * 65;
                FillRect(
                    dc,
                    &RECT {
                        left: 68 + 40,
                        top: y2 + 6,
                        right: 68 + 56,
                        bottom: y2 + 22,
                    },
                    red,
                );
                FillRect(
                    dc,
                    &RECT {
                        left: 68 + 47,
                        top: y2 + 9,
                        right: 68 + 50,
                        bottom: y2 + 19,
                    },
                    white,
                );
                DeleteObject(bg);
                DeleteObject(red);
                DeleteObject(white);
            }
            0
        }
        MOCK_ACCOUNT => {
            if lp != 0 {
                SetPropW(w, w!("WEDOCK_AVATAR"), lp as HANDLE);
                InvalidateRect(w, null(), 0);
            }
            // A real UIA-visible child, never a profile from the user desktop.
            let old = GetPropW(w, w!("WEDOCK_ACC")) as HWND;
            if !old.is_null() {
                DestroyWindow(old);
                RemovePropW(w, w!("WEDOCK_ACC"));
            }
            let spec: Option<(*const u16, *const u16)> = match wp {
                1 => Some((w!("mmui::ContactHeadView"), w!("Alice"))),
                2 => Some((w!("mmui::ContactHeadView"), w!("Bob"))),
                3 => Some((w!("mmui::ContactHeadView"), w!("小满"))),
                4 => Some((w!("mmui::ContactHeadView"), w!("青禾"))),
                5 => Some((w!("mmui::ContactHeadView"), w!("苏木"))),
                _ => None,
            };
            if let Some((cls, text)) = spec {
                let inst = GetModuleHandleW(null());
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(DefWindowProcW),
                    hInstance: inst,
                    lpszClassName: cls,
                    ..Default::default()
                };
                RegisterClassW(&wc);
                let child = CreateWindowExW(
                    0,
                    cls,
                    text,
                    WS_CHILD | WS_VISIBLE,
                    8,
                    8,
                    24,
                    24,
                    w,
                    null_mut(),
                    inst,
                    null(),
                );
                SetPropW(w, w!("WEDOCK_ACC"), child as HANDLE);
            }
            0
        }
        MOCK_SESSIONS => {
            let old = GetPropW(w, w!("WEDOCK_LIST")) as HWND;
            if !old.is_null() {
                DestroyWindow(old);
                RemovePropW(w, w!("WEDOCK_LIST"));
            }
            let old_tab = GetPropW(w, w!("WEDOCK_TAB")) as HWND;
            if !old_tab.is_null() {
                DestroyWindow(old_tab);
                RemovePropW(w, w!("WEDOCK_TAB"));
            }
            RemovePropW(w, w!("WEDOCK_SESSION"));
            RemovePropW(w, w!("WEDOCK_WX_CLICK"));
            RemovePropW(w, w!("WEDOCK_WX_PAGE"));
            let inst = GetModuleHandleW(null());
            if wp == 1 {
                SetPropW(w, w!("WEDOCK_WX_CLICK"), 1 as HANDLE);
                let list_cls = w!("mmui::XTableView");
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(mock_list_proc),
                    hInstance: inst,
                    lpszClassName: list_cls,
                    ..Default::default()
                };
                RegisterClassW(&wc);
                let cell_cls = w!("mmui::ChatSessionCell");
                let cwc = WNDCLASSW {
                    lpfnWndProc: Some(mock_wx_cell_proc),
                    hInstance: inst,
                    lpszClassName: cell_cls,
                    ..Default::default()
                };
                RegisterClassW(&cwc);
                let list = CreateWindowExW(
                    0,
                    list_cls,
                    w!("会话"),
                    WS_CHILD | WS_VISIBLE,
                    68,
                    80,
                    240,
                    260,
                    w,
                    null_mut(),
                    inst,
                    null(),
                );
                // 第 0 行：免打扰群（跳过）；第 1 行：服务号 8x8 纯小红点（跳过）；
                // 第 2 行：普通单聊无 UIA "条未读" 文本但有头像右上角红数字角标（必须经像素兜底 + WM_LBUTTONDOWN/UP 命中 102！）；
                // 第 3 行：普通已读。
                for (idx, (id, text, badge_mode)) in [
                    (101usize, "工作群\n[4条] 收到\n11:22\n消息免打扰", 1isize),
                    (104usize, "服务号\n[3条] 账单提醒\n11:23", 1isize),
                    (102usize, "Alice\n你好\n11:24", 2isize),
                    (103usize, "Bob\n收到\n11:20", 0isize),
                ]
                .into_iter()
                .enumerate()
                {
                    let label = utf(text);
                    let cell = CreateWindowExW(
                        0,
                        cell_cls,
                        label.as_ptr(),
                        WS_CHILD | WS_VISIBLE,
                        0,
                        (idx as i32) * 65,
                        240,
                        60,
                        list,
                        id as _,
                        inst,
                        null(),
                    );
                    SetWindowLongPtrW(cell, GWLP_USERDATA, badge_mode);
                }
                SetPropW(w, w!("WEDOCK_LIST"), list as HANDLE);
            } else if wp == 3 || wp == 4 {
                // wp=3: 模拟微信「发现」页（带假 mmui::XTableView + ExtensionDiscoverContentCell 及「微信 1」Tab）
                // wp=4: 模拟微信「通讯录」页（无会话列表，带「微信」Tab）
                SetPropW(w, w!("WEDOCK_WX_PAGE"), wp as HANDLE);
                let tab_cls = w!("mmui::XTabBarItem");
                let twc = WNDCLASSW {
                    lpfnWndProc: Some(mock_tab_proc),
                    hInstance: inst,
                    lpszClassName: tab_cls,
                    ..Default::default()
                };
                RegisterClassW(&twc);
                let tab_label = if wp == 3 {
                    utf("微信 1")
                } else {
                    utf("微信")
                };
                let tab = CreateWindowExW(
                    0,
                    tab_cls,
                    tab_label.as_ptr(),
                    WS_CHILD | WS_VISIBLE,
                    12,
                    80,
                    40,
                    36,
                    w,
                    null_mut(),
                    inst,
                    null(),
                );
                SetPropW(w, w!("WEDOCK_TAB"), tab as HANDLE);
                if wp == 3 {
                    let list_cls = w!("mmui::XTableView");
                    let lwc = WNDCLASSW {
                        lpfnWndProc: Some(DefWindowProcW),
                        hInstance: inst,
                        lpszClassName: list_cls,
                        ..Default::default()
                    };
                    RegisterClassW(&lwc);
                    let disc_cls = w!("ExtensionDiscoverContentCell");
                    let dwc = WNDCLASSW {
                        lpfnWndProc: Some(DefWindowProcW),
                        hInstance: inst,
                        lpszClassName: disc_cls,
                        ..Default::default()
                    };
                    RegisterClassW(&dwc);
                    let list = CreateWindowExW(
                        0,
                        list_cls,
                        w!("发现"),
                        WS_CHILD | WS_VISIBLE,
                        68,
                        80,
                        240,
                        260,
                        w,
                        null_mut(),
                        inst,
                        null(),
                    );
                    CreateWindowExW(
                        0,
                        disc_cls,
                        w!("朋友圈"),
                        WS_CHILD | WS_VISIBLE,
                        0,
                        0,
                        240,
                        60,
                        list,
                        null_mut(),
                        inst,
                        null(),
                    );
                    SetPropW(w, w!("WEDOCK_LIST"), list as HANDLE);
                }
            }
            0
        }
        MOCK_LAST_SESSION => {
            let v = GetPropW(w, w!("WEDOCK_SESSION")) as isize;
            if wp != 0 {
                RemovePropW(w, w!("WEDOCK_SESSION"));
            }
            v
        }
        MOCK_SUB_RENDER => {
            // wp=1: 主窗口返回全黑且通过 MMUIRenderSubWindow 独立渲染角标（模拟真实微信 4.x 软件渲染子窗）；
            // wp=2: black with no render child; 3: hardware surface.
            let old = GetPropW(w, w!("WEDOCK_SUB")) as HWND;
            if !old.is_null() {
                DestroyWindow(old);
                RemovePropW(w, w!("WEDOCK_SUB"));
            }
            SetPropW(
                w,
                w!("WEDOCK_BLACK"),
                (wp != 0 && lp == 0) as usize as HANDLE,
            );
            if matches!(wp, 1 | 3) {
                let inst = GetModuleHandleW(null());
                let cls = match wp {
                    3 => w!("MMUIRenderSubWindowHW"),
                    _ => w!("MMUIRenderSubWindow"),
                };
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(mock_sub_proc),
                    hInstance: inst,
                    lpszClassName: cls,
                    ..Default::default()
                };
                RegisterClassW(&wc);
                let mut r = RECT::default();
                GetClientRect(w, &mut r);
                let sub = CreateWindowExW(
                    0,
                    cls,
                    cls,
                    WS_CHILD | WS_VISIBLE,
                    0,
                    0,
                    r.right.max(200),
                    r.bottom.max(200),
                    w,
                    null_mut(),
                    inst,
                    null(),
                );
                if sub.is_null() {
                    return -(GetLastError() as isize);
                }
                if wp >= 3 {
                    SetWindowLongPtrW(sub, GWLP_USERDATA, 1);
                }
                SetPropW(w, w!("WEDOCK_SUB"), sub as HANDLE);
            }
            InvalidateRect(w, null(), 0);
            0
        }
        WM_APP => {
            SetWindowLongPtrW(w, GWLP_USERDATA, wp as _);
            InvalidateRect(w, null(), 0);
            let sub = GetPropW(w, w!("WEDOCK_SUB")) as HWND;
            if !sub.is_null() {
                InvalidateRect(sub, null(), 0);
            }
            0
        }
        MOCK_RESTORE => {
            // 模拟响应原生图标后发送的还原事件，走真实的跨进程 WinEvent。
            if wp != 2 {
                NotifyWinEvent(EVENT_SYSTEM_MINIMIZEEND, w, OBJID_WINDOW, 0);
            }
            0
        }
        WM_NCHITTEST => {
            let cnt = (GetPropW(w, w!("WEDOCK_NCHIT_CNT")) as usize).saturating_add(1);
            SetPropW(w, w!("WEDOCK_NCHIT_CNT"), cnt as HANDLE);
            let mut pt = POINT {
                x: (lp & 0xffff) as i16 as i32,
                y: ((lp >> 16) & 0xffff) as i16 as i32,
            };
            if ScreenToClient(w, &mut pt) != 0 && pt.y >= 0 && pt.y < 40 {
                return HTCAPTION as isize;
            }
            DefWindowProcW(w, m, wp, lp)
        }
        MOCK_NCHITTEST_COUNT => {
            let v = GetPropW(w, w!("WEDOCK_NCHIT_CNT")) as isize;
            if wp != 0 {
                RemovePropW(w, w!("WEDOCK_NCHIT_CNT"));
            }
            v
        }
        MOCK_MINIMIZE => {
            ShowWindow(w, SW_MINIMIZE);
            0
        }
        MOCK_MAXIMIZE => {
            ShowWindow(w, SW_MAXIMIZE);
            0
        }
        MOCK_HIDE => {
            ShowWindow(w, SW_HIDE);
            0
        }
        MOCK_TRAY => {
            let wc = WNDCLASSW {
                hInstance: GetModuleHandleW(null()),
                lpfnWndProc: Some(DefWindowProcW),
                lpszClassName: w!("Qt51514WxTrayIconMessageWindowClass"),
                ..Default::default()
            };
            RegisterClassW(&wc);
            CreateWindowExW(
                0,
                wc.lpszClassName,
                null(),
                WS_POPUP,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                wc.hInstance,
                null(),
            ) as _
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(w, m, wp, lp),
    }
}
