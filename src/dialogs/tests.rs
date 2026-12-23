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
        settings_proc(self.hwnd, WM_MOUSEMOVE, 0, pos);
        settings_proc(self.hwnd, WM_PRINTCLIENT, self.dc as usize, 0);
        assert_ne!(
            GetPixel(self.dc, scale(16, self.dpi), scale(76, self.dpi)),
            u32::MAX
        );
        settings_proc(self.hwnd, WM_LBUTTONUP, 0, pos);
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
        let mut state = SettingsState {
            snap: snap(Idle),
            hover: 0,
            done: false,
            next: None,
            canvas: Canvas::new().unwrap(),
            on_action: &mut on_action,
        };
        let f = Fixture::new();
        SetWindowLongPtrW(
            f.hwnd,
            GWLP_USERDATA,
            (&mut state as *mut SettingsState<'_>) as isize,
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
            state.snap.update = update;
            f.click(x, 430);
            assert_eq!(chosen.get(), expected);
            assert!(!state.done);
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
        assert!(state.done && matches!(state.next, Some(OpenShortcuts)));
    }
}
