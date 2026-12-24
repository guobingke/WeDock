use super::*;
use updater::UpdateView;

// Test the actual popup event dispatch and rendering without showing a dialog,
// opening a release URL, contacting GitHub or changing any desktop preference.
struct Fixture {
    hwnd: HWND,
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    dpi: i32,
}

impl Fixture {
    unsafe fn new() -> Self {
        let hwnd = CreateWindowExW(
            0,
            w!("STATIC"),
            null(),
            WS_POPUP,
            0,
            0,
            432,
            622,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        assert!(!hwnd.is_null());
        let dpi = GetDpiForWindow(hwnd).max(96) as i32;
        let (w, h) = (scale(432, dpi), scale(622, dpi));
        assert_ne!(
            SetWindowPos(hwnd, null_mut(), 0, 0, w, h, SWP_NOZORDER | SWP_NOACTIVATE),
            0
        );
        let screen = GetDC(hwnd);
        let dc = CreateCompatibleDC(screen);
        let bitmap = CreateCompatibleBitmap(screen, w, h);
        ReleaseDC(hwnd, screen);
        assert!(!dc.is_null() && !bitmap.is_null());
        let old = SelectObject(dc, bitmap);
        Self {
            hwnd,
            dc,
            bitmap,
            old,
            dpi,
        }
    }

    unsafe fn click(&self, x: i32, y: i32) {
        let pos = (scale(x, self.dpi) | (scale(y, self.dpi) << 16)) as isize;
        Dialog::<SettingsState<'_>>::proc(self.hwnd, WM_MOUSEMOVE, 0, pos);
        Dialog::<SettingsState<'_>>::proc(self.hwnd, WM_PRINTCLIENT, self.dc as usize, 0);
        assert_ne!(
            GetPixel(self.dc, scale(16, self.dpi), scale(76, self.dpi)),
            u32::MAX
        );
        Dialog::<SettingsState<'_>>::proc(self.hwnd, WM_LBUTTONDOWN, 0, pos);
        Dialog::<SettingsState<'_>>::proc(self.hwnd, WM_LBUTTONUP, 0, pos);
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            DestroyWindow(self.hwnd);
            SelectObject(self.dc, self.old);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

fn snap(update: UpdateView) -> SettingsSnap {
    SettingsSnap {
        theme: desktop::LIGHT,
        dark: false,
        collapsed: false,
        autostart: false,
        auto_attach: true,
        auto_check_update: false,
        current_version: "1.0.0".into(),
        update,
        status: Some("测试".into()),
    }
}

#[test]
fn update_buttons_follow_state_and_do_not_mutate_preferences() {
    use SettingsAction::*;
    use UpdateView::*;
    let chosen = std::cell::Cell::new(0);
    let mut on_action = |_: HWND, action| {
        chosen.set(match action {
            CheckUpdate => 40,
            StartUpdate => 41,
            CancelUpdate => 42,
            OpenReleasePage => 43,
            SetTheme(theme) => theme as i32,
            ToggleSidebar => 20,
            ToggleAutostart => 21,
            ToggleAutoAttach => 22,
            ToggleAutoCheckUpdate => 23,
            _ => -1,
        });
        snap(Idle)
    };
    unsafe {
        let state = Dialog::new(SettingsState {
            snap: snap(Idle),
            hover: 0,
            done: false,
            next: None,
            canvas: Canvas::new().unwrap(),
            on_action: Some(&mut on_action),
        });
        let f = Fixture::new();
        state.bind(f.hwnd);
        let action = (scale(50, f.dpi) | (scale(190, f.dpi) << 16)) as isize;
        let other = (scale(50, f.dpi) | (scale(244, f.dpi) << 16)) as isize;
        Dialog::<SettingsState<'_>>::proc(f.hwnd, WM_LBUTTONUP, 0, action);
        assert_eq!(chosen.get(), 0, "an orphaned mouse-up is not a click");
        Dialog::<SettingsState<'_>>::proc(f.hwnd, WM_LBUTTONDOWN, 0, other);
        Dialog::<SettingsState<'_>>::proc(f.hwnd, WM_LBUTTONUP, 0, action);
        assert_eq!(
            chosen.get(),
            0,
            "press and release must target the same control"
        );
        let version = "1.1.0".to_string();
        let offer = Available {
            version: version.clone(),
            html_url: String::new(),
        };
        let error = |retry| Error {
            message: "离线".into(),
            release_url: String::new(),
            can_retry_download: retry,
        };
        for (update, x, expected) in [
            (Idle, 350, 40),
            (Checking, 350, 0),
            (UpToDate, 350, 40),
            (offer.clone(), 265, 43),
            (offer, 350, 41),
            (
                Downloading {
                    version: version.clone(),
                    downloaded: 10,
                    total: 30,
                },
                350,
                42,
            ),
            (
                Downloading {
                    version: version.clone(),
                    downloaded: 10,
                    total: 0,
                },
                265,
                0,
            ),
            (Applying { version }, 350, 0),
            (error(false), 350, 40),
            (error(true), 350, 41),
            (error(true), 265, 43),
        ] {
            chosen.set(0);
            state.body.borrow_mut().snap.update = update;
            f.click(x, 430);
            assert_eq!(chosen.get(), expected);
            assert!(!state.body.borrow().done);
        }
        for (x, y, id) in [
            (80, 100, 204),
            (200, 100, 205),
            (320, 100, 206),
            (50, 190, 20),
            (50, 244, 21),
            (50, 300, 22),
            (50, 370, 23),
        ] {
            f.click(x, y);
            assert_eq!(chosen.get(), id);
        }
        f.click(175, 512);
        assert!(
            state.body.borrow().done && matches!(state.body.borrow().next, Some(OpenShortcuts))
        );
    }
}

fn rows(count: u64) -> Vec<ManageRow> {
    (1..=count)
        .map(|id| ManageRow {
            id,
            kind: Kind::WeChat,
            name: format!("模拟 {id}"),
            pid: id as u32,
            embedded: false,
            failed: None,
        })
        .collect()
}

#[test]
fn default_confirmation_is_cancel_and_drag_release_does_not_accept() {
    unsafe {
        let d = Dialog::new(ConfirmState {
            dark: false,
            title: "退出？".into(),
            body: String::new(),
            confirm_label: "退出".into(),
            danger: true,
            hover: 0,
            accepted: false,
            done: false,
            canvas: Canvas::new().unwrap(),
        });
        let f = Fixture::new();
        d.bind(f.hwnd);
        let send = |m, wp, lp| Dialog::<ConfirmState>::proc(f.hwnd, m, wp, lp);
        let pt = |x| (scale(x, f.dpi) | (scale(160, f.dpi) << 16)) as isize;
        send(WM_LBUTTONDOWN, 0, pt(230));
        send(WM_LBUTTONUP, 0, pt(316));
        assert!(!d.body.borrow().done);
        send(WM_KEYDOWN, VK_RETURN as usize, 0);
        assert!(d.body.borrow().done);
        assert!(!d.body.borrow().accepted);
    }
}

#[test]
fn shortcuts_can_navigate_back_with_arrows() {
    unsafe {
        let d = Dialog::new(ShortcutsState {
            dark: false,
            hover: 0,
            back_to_settings: false,
            done: false,
            canvas: Canvas::new().unwrap(),
        });
        let f = Fixture::new();
        d.bind(f.hwnd);
        for key in [VK_DOWN, VK_DOWN, VK_SPACE] {
            Dialog::<ShortcutsState>::proc(f.hwnd, WM_KEYDOWN, key as usize, 0);
        }
        assert!(d.body.borrow().done && d.body.borrow().back_to_settings);
    }
}

#[test]
fn refresh_during_callback_defers_action_but_paints_safely() {
    unsafe {
        let f = Fixture::new();
        let hits = std::cell::Cell::new(0);
        let mut on_action = |w, action| {
            hits.set(hits.get() + 1);
            if matches!(action, SettingsAction::ToggleAutostart) {
                Dialog::<SettingsState<'_>>::proc(w, ui::DIALOG_REFRESH, 0, 0);
                Dialog::<SettingsState<'_>>::proc(w, WM_PRINTCLIENT, f.dc as usize, 0);
                assert_eq!(hits.get(), 1);
            }
            snap(UpdateView::Idle)
        };
        let d = Dialog::new(SettingsState {
            snap: snap(UpdateView::Idle),
            hover: 0,
            done: false,
            next: None,
            canvas: Canvas::new().unwrap(),
            on_action: Some(&mut on_action),
        });
        d.bind(f.hwnd);
        f.click(50, 244);
        let mut msg = MSG::default();
        assert_ne!(
            PeekMessageW(
                &mut msg,
                f.hwnd,
                ui::DIALOG_REFRESH,
                ui::DIALOG_REFRESH,
                PM_REMOVE
            ),
            0
        );
        Dialog::<SettingsState<'_>>::proc(f.hwnd, msg.message, 0, 0);
        assert_eq!(hits.get(), 2);
        SetWindowLongPtrW(f.hwnd, GWLP_USERDATA, 0);
    }
}

#[test]
fn manage_clips_list_and_clamps_scroll_after_refresh() {
    unsafe {
        let mut on_action = |_| (rows(1), String::new());
        let d = Dialog::new(ManageState {
            dark: false,
            rows: rows(6),
            status: "列表".into(),
            scroll: 0.,
            hover: 0,
            busy: false,
            done: false,
            next: None,
            canvas: Canvas::new().unwrap(),
            on_action: Some(&mut on_action),
        });
        let f = Fixture::new();
        d.bind(f.hwnd);
        let send = |m, wp| Dialog::<ManageState<'_>>::proc(f.hwnd, m, wp, 0);
        send(WM_PRINTCLIENT, f.dc as usize);
        let header = || {
            (10..84)
                .flat_map(|y| (10..390).step_by(4).map(move |x| (x, y)))
                .map(|(x, y)| GetPixel(f.dc, scale(x, f.dpi), scale(y, f.dpi)))
                .collect::<Vec<_>>()
        };
        let before = header();
        send(WM_MOUSEWHEEL, ((-195i16) as u16 as usize) << 16);
        assert!(d.body.borrow().scroll > 60.);
        send(WM_PRINTCLIENT, f.dc as usize);
        assert_eq!(before, header());
        send(ui::DIALOG_REFRESH, 0);
        assert_eq!(d.body.borrow().scroll, 0.);
        assert_eq!(d.body.borrow().rows.len(), 1);
    }
}

#[test]
fn add_reaches_fifth_candidate_by_wheel_and_keyboard() {
    unsafe {
        let selected = std::cell::Cell::new(0);
        let mut on_action = |action| {
            if let AddAction::Attach(id) = action {
                selected.set(id)
            }
            (rows(5), false)
        };
        let d = Dialog::new(AddState {
            dark: false,
            candidates: rows(5),
            scroll: 0.,
            hover: 0,
            done: false,
            canvas: Canvas::new().unwrap(),
            on_action: Some(&mut on_action),
        });
        let f = Fixture::new();
        d.bind(f.hwnd);
        let send = |m, wp| Dialog::<AddState<'_>>::proc(f.hwnd, m, wp, 0);
        send(WM_MOUSEWHEEL, ((-240i16) as u16 as usize) << 16);
        assert_eq!(d.body.borrow().hit(344., 367.), 108);
        assert_eq!(d.body.borrow().hit(344., 234.), 0);
        send(WM_MOUSEWHEEL, 240 << 16);
        for _ in 0..12 {
            send(WM_KEYDOWN, VK_DOWN as usize);
        }
        send(WM_PRINTCLIENT, f.dc as usize);
        send(WM_KEYDOWN, VK_RETURN as usize);
        assert_eq!(selected.get(), 5);
    }
}
