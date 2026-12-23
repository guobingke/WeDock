//! Screenshots from a private Win32 desktop. Only guest windows are synthetic.
//! Run tests/desktop/screenshots.ps1. No desktop switch or screen-wide capture.
use super::*;

const DEMO: *const u16 = w!("WeDock.Test.Demo");
const PROFILE: *const u16 = w!("WeDock.Test.Profile");
const NAMES: [&str; 3] = ["小满", "青禾", "苏木"];

unsafe fn assert_rendered_profiles(host: HWND) {
    let (width, _, pixels) = capture_client(host);
    let rail = send(host, QUERY_STATE, 5, 0);
    // Inspect a narrow stripe through each real avatar, never the guest pane.
    for (index, color) in [0x484675, 0x833c48, 0x326351].into_iter().enumerate() {
        let y = (hit_pt(host, 1, index as isize) >> 16) as usize;
        let found = pixels
            .chunks_exact(width as usize)
            .skip(y)
            .take(12)
            .flat_map(|row| &row[..rail])
            .filter(|&&p| near_rgb(p, color, 5))
            .count();
        assert!(
            found > 20,
            "missing or swapped profile for {}",
            NAMES[index]
        );
    }
}

unsafe fn display_demo(w: HWND, account: usize, dark: bool) {
    SetPropW(w, PROFILE, account as HANDLE);
    SetPropW(w, DEMO, if dark { 2 } else { 1 } as HANDLE);
    ShowWindowAsync(GetDlgItem(w, 42), SW_HIDE);
    InvalidateRect(w, null(), 0);
}

unsafe fn gallery_frame(host: HWND, guest: HWND, name: &str) {
    wait_for("active demo guest", || in_host(host, guest));
    let mut host_rect = RECT::default();
    GetClientRect(host, &mut host_rect);
    let rail = send(host, QUERY_STATE, 5, 0) as i32;
    wait_for("settled layout", || {
        let mut cr = RECT::default();
        GetClientRect(guest, &mut cr);
        let bounds = client_box(host, GetParent(guest));
        bounds.left == rail && cr.right == host_rect.right - rail && cr.bottom == host_rect.bottom
    });
    thread::sleep(Duration::from_millis(380));
    frame(host, name);
}

// There is no physical screen on the private desktop. Use the normal local
// avatar option and the same artwork that the guest paints for each account.
// The profile keys intentionally rely on the app recognizing the UIA names.
unsafe fn demo_profiles(output: &Path, keys: &[String]) -> serde_json::Value {
    let mut profiles = serde_json::json!({});
    for (index, key) in keys.iter().enumerate() {
        let id = index + 3;
        let path = output.join(format!("profile-{id}.bmp"));
        let bounds = RECT {
            right: 128,
            bottom: 128,
            ..Default::default()
        };
        write_bitmap(&path, bounds, |dc| {
            Surface {
                dc,
                dpi: 96,
                dark: false,
            }
            .avatar(0, 0, 128, id);
        });
        profiles[key.as_str()] = serde_json::json!({
            "mode": "local", "avatar_path": path
        });
    }
    profiles
}

#[test]
#[ignore = "captures the compiled Windows UI with synthetic data"]
fn screenshots() {
    let output = frame_output_dir().expect("use tests/desktop/screenshots.ps1");
    test_desktop("gallery", |exe, mock, label| unsafe {
        let dpi = GetDpiForSystem().max(96) as i32;
        let px = |dip| (dip * dpi + 48) / 96;
        let mut accounts = Vec::new();
        let mut keys = Vec::new();
        for profile in 3..=5 {
            let process = spawn(mock, "--exact mock_window", label);
            let wx = find(&process, w!("Qt51514QWindowIcon"));
            display_demo(wx, profile, false);
            send(wx, MOCK_ACCOUNT, profile, 0);
            let mut start = FILETIME::default();
            assert_ne!(
                GetProcessTimes(
                    process.0.hProcess,
                    &mut start,
                    &mut FILETIME::default(),
                    &mut FILETIME::default(),
                    &mut FILETIME::default()
                ),
                0
            );
            keys.push(format!(
                "{}-{:08x}{:08x}",
                process.0.dwProcessId, start.dwHighDateTime, start.dwLowDateTime
            ));
            accounts.push((process, wx, profile));
        }
        let cfg = serde_json::json!({
            "theme":205,"auto_check_update":false,"auto_attach_authorized":true,
            "profiles":demo_profiles(&output,&keys),
            "order":keys.iter().zip(NAMES).collect::<Vec<_>>(),
            "window":[40,40,40+px(1184),40+px(752)]
        });
        fs::write(
            exe.with_extension("json"),
            serde_json::to_vec(&cfg).unwrap(),
        )
        .unwrap();
        let app = spawn(exe, "", label);
        let host = find(&app, w!("WeDock.Host"));
        wait_for("three demo profiles", || {
            list_count(host) == 3
                && accounts
                    .iter()
                    .all(|(_, wx, _)| GetAncestor(*wx, GA_ROOT) == host)
        });
        let wx = accounts[0].1;
        let i = (0..3)
            .find(|&i| send(host, QUERY_STATE, 7, i as isize) == wx as usize)
            .unwrap();
        send(host, WM_APP + 4, i, 0);
        wait_for("manual labels", || {
            (0..3).all(|i| item_name(host, i) == NAMES[i])
        });
        send(accounts[1].1, WM_SETTEXT, 0, w!("微信 (3)") as _);
        send(accounts[2].1, WM_SETTEXT, 0, w!("微信 (1)") as _);
        wait_for("demo pending counts", || {
            send(host, WM_APP + 7, 0, 0) >> 8 == 4
        });
        wait_for("startup toast gone", || {
            send(host, QUERY_STATE, 4, 0) & 8 == 0
        });
        gallery_frame(host, wx, "overview");
        assert_rendered_profiles(host);
        send(host, WM_COMMAND, 111, 0);
        gallery_frame(host, wx, "compact");
        send(host, WM_COMMAND, 111, 0);
        for (_, w, id) in &accounts {
            display_demo(*w, *id, true);
        }
        send(host, WM_COMMAND, 206, 0);
        gallery_frame(host, wx, "dark");
        send(host, WM_COMMAND, 205, 0);
        PostMessageW(host, WM_COMMAND, 104, 0);
        let mut settings = null_mut();
        wait_for("settings window", || {
            settings = FindWindowW(w!("WeDock.Settings"), null());
            let mut pid = 0;
            !settings.is_null()
                && GetWindowThreadProcessId(settings, &mut pid) != 0
                && pid == app.0.dwProcessId
                && IsWindowVisible(settings) != 0
        });
        thread::sleep(Duration::from_millis(180));
        frame(settings, "settings");
        PostMessageW(settings, WM_CLOSE, 0, 0);
        wait_for("settings closed", || IsWindow(settings) == 0);
        send(host, WM_COMMAND, 202, 0);
        assert_eq!(WaitForSingleObject(app.0.hProcess, 4000), WAIT_OBJECT_0);
        drop(accounts);
        let _ = fs::remove_file(exe.with_extension("json"));
    });
}

// Simulated chat window content for the Weixin.exe fixture.
// No sockets, clipboard, actual dialogs or accounts are consulted.
struct Surface {
    dc: HDC,
    dpi: i32,
    dark: bool,
}

fn bgr(rgb: u32) -> u32 {
    rgb.swap_bytes() >> 8
}

impl Surface {
    fn px(&self, d: i32) -> i32 {
        (d * self.dpi + 48) / 96
    }
    fn ink(&self) -> u32 {
        if self.dark {
            0xe3e5e7
        } else {
            0x212630
        }
    }
    fn minor(&self) -> u32 {
        if self.dark {
            0x96989d
        } else {
            0x848993
        }
    }
    fn panel(&self) -> u32 {
        if self.dark {
            0x242528
        } else {
            0xffffff
        }
    }
    unsafe fn pill(&self, xywh: [i32; 4], radius: i32, rgb: u32) {
        let [x, y, w, h] = xywh;
        let dc = self.dc;
        let [l, t, r, b, diam] = [x, y, x + w, y + h, radius * 2].map(|d| self.px(d));
        let brush = CreateSolidBrush(bgr(rgb));
        let prev = SelectObject(dc, brush);
        let oldpen = SelectObject(dc, GetStockObject(NULL_PEN));
        RoundRect(dc, l, t, r + 1, b + 1, diam, diam);
        SelectObject(dc, oldpen);
        SelectObject(dc, prev);
        DeleteObject(brush);
    }
    unsafe fn text(&self, xywh: [i32; 4], size: i32, bold: bool, align: u32, rgb: u32, text: &str) {
        let [x, y, w, h] = xywh;
        let font = CreateFontW(
            -self.px(size),
            0,
            0,
            0,
            if bold { 600 } else { 400 },
            0,
            0,
            0,
            DEFAULT_CHARSET as _,
            OUT_DEFAULT_PRECIS as _,
            CLIP_DEFAULT_PRECIS as _,
            ANTIALIASED_QUALITY as _,
            0,
            w!("Microsoft YaHei UI"),
        );
        let old = SelectObject(self.dc, font);
        SetTextColor(self.dc, bgr(rgb));
        SetBkMode(self.dc, TRANSPARENT as _);
        let mut bounds = RECT {
            left: self.px(x),
            top: self.px(y),
            right: self.px(x + w),
            bottom: self.px(y + h),
        };
        let mut value = utf(text);
        DrawTextW(
            self.dc,
            value.as_mut_ptr(),
            -1,
            &mut bounds,
            align | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        SelectObject(self.dc, old);
        DeleteObject(font);
    }
    unsafe fn avatar(&self, x: i32, y: i32, width: i32, id: usize) {
        let colors = [
            (0xb8d9f3, 0x38688a, 0x204a64),
            (0xf1cca0, 0xc67c46, 0x8a4537),
            (0xa6d4cb, 0x427c76, 0x214e49),
            (0xc5c3ec, 0x7373ac, 0x484675),
            (0xf5ccbe, 0xd38472, 0x833c48),
            (0xc2dac3, 0x629471, 0x326351),
        ];
        let (sky, hills, ground) = colors[id % colors.len()];
        self.pill([x, y, width, width], width / 6, sky);
        let dc = self.dc;
        let region = CreateRoundRectRgn(
            self.px(x),
            self.px(y),
            self.px(x + width),
            self.px(y + width),
            self.px(width / 3),
            self.px(width / 3),
        );
        let saved = SaveDC(dc);
        ExtSelectClipRgn(dc, region, RGN_AND);
        let sun = width / 4;
        let offset = if id.is_multiple_of(2) {
            width * 3 / 5
        } else {
            width / 6
        };
        self.pill([x + offset, y + width / 7, sun, sun], sun, 0xfff0c8);
        self.pill(
            [x - width / 3, y + width * 2 / 5, width, width],
            width,
            hills,
        );
        self.pill(
            [x + width / 4, y + width / 2, width + 4, width],
            width,
            ground,
        );
        RestoreDC(dc, saved);
        DeleteObject(region);
    }

    unsafe fn list(&self, h: i32, profile: usize) {
        let base = if self.dark { 0x292a2c } else { 0xf5f6f7 };
        let strip = if self.dark { 0x1e1f21 } else { 0xe9ebed };
        self.pill([0, 0, 302, h], 0, base);
        self.pill([0, 0, 58, h], 0, strip);
        self.avatar(12, 19, 34, profile);
        let icons = ["●", "◎", "☆", "◇"];
        for (i, icon) in icons.into_iter().enumerate() {
            self.text(
                [0, 67 + i as i32 * 48, 58, 42],
                24,
                false,
                DT_CENTER,
                if i == 0 { 0x07b85b } else { self.minor() },
                icon,
            );
        }
        self.text([0, h - 60, 58, 40], 22, false, DT_CENTER, self.minor(), "☰");
        self.pill([71, 18, 179, 32], 8, strip);
        self.text([84, 18, 150, 32], 13, false, DT_LEFT, self.minor(), "搜索");
        self.pill([258, 18, 31, 32], 8, strip);
        self.text([258, 17, 31, 32], 22, false, DT_CENTER, self.minor(), "+");
        let contacts = [
            ("海岸漫步", "明天见！", "16:42"),
            ("南风工作室", "新的配色收到了", "16:12"),
            ("苏木", "[图片]", "15:20"),
            ("周末书社", "这次一起读哪本？", "14:30"),
            ("文件传输助手", "[文件] 行程表.pdf", "12:05"),
            ("落日飞行队", "周六下午出发", "昨天"),
            ("阿北", "好，我来订票", "昨天"),
            ("岛屿咖啡", "天气不错，窗边见", "周三"),
            ("云朵收藏家", "[图片]", "周二"),
            ("山间来信", "林间的花开了", "周一"),
            ("画室", "下周见", "周一"),
        ];
        for (i, (name, line, time)) in contacts.into_iter().enumerate() {
            let y = 65 + i as i32 * 68;
            if y >= h {
                break;
            }
            if i == 0 {
                self.pill(
                    [64, y, 232, 66],
                    9,
                    if self.dark { 0x3e4145 } else { 0xe1e6ea },
                );
            }
            self.avatar(76, y + 13, 40, i);
            self.text([127, y + 9, 122, 24], 14, true, DT_LEFT, self.ink(), name);
            self.text(
                [234, y + 10, 52, 22],
                11,
                false,
                DT_RIGHT,
                self.minor(),
                time,
            );
            self.text(
                [127, y + 32, 161, 23],
                12,
                false,
                DT_LEFT,
                self.minor(),
                line,
            );
        }
    }
    unsafe fn chat(&self, w: i32, h: i32, profile: usize) {
        let x = 302;
        let bg = if self.dark { 0x1a1b1d } else { 0xf6f7f8 };
        let divider = if self.dark { 0x323438 } else { 0xe5e6e8 };
        let user = if self.dark { 0x7bcc5b } else { 0x97ec6b };
        self.pill([x, 0, w - x, h], 0, bg);
        self.pill([x, 0, 1, h], 0, divider);
        self.text(
            [x + 23, 4, 170, 57],
            17,
            true,
            DT_LEFT,
            self.ink(),
            "海岸漫步",
        );
        self.text(
            [w - 303, 3, 139, 52],
            12,
            false,
            DT_RIGHT,
            self.minor(),
            "演示数据",
        );
        for (i, s) in ["—", "□", "×"].iter().enumerate() {
            self.text(
                [w - 132 + 44 * i as i32, 0, 44, 32],
                16,
                false,
                DT_CENTER,
                self.ink(),
                s,
            );
        }
        self.pill([x, 63, w - x, 1], 0, divider);
        self.text(
            [x, 88, w - x, 28],
            12,
            false,
            DT_CENTER,
            self.minor(),
            "今天  16:35",
        );
        let bubble = |right: bool, y: i32, width: i32, content: &str| {
            let left = if right { w - 69 - width } else { x + 69 };
            let avatar = if right { w - 58 } else { x + 22 };
            self.avatar(avatar, y, 36, if right { profile } else { 0 });
            self.pill(
                [left, y, width, 40],
                9,
                if right { user } else { self.panel() },
            );
            self.text(
                [left + 14, y, width - 22, 40],
                14,
                false,
                DT_LEFT,
                if right { 0x183a20 } else { self.ink() },
                content,
            );
        };
        bubble(false, 137, 230, "明天沿海岸走走，一起吗？");
        bubble(true, 199, 179, "好呀，几点碰面？");
        let y = 263;
        self.avatar(x + 22, y, 36, 0);
        self.pill([x + 69, y, 271, 109], 10, self.panel());
        self.text(
            [x + 86, y + 9, 240, 30],
            15,
            true,
            DT_LEFT,
            self.ink(),
            "海边步道  ·  日落散步",
        );
        self.text(
            [x + 86, y + 39, 230, 25],
            13,
            false,
            DT_LEFT,
            self.minor(),
            "明天  16:30    /    灯塔入口",
        );
        self.pill([x + 86, y + 74, 40, 3], 2, 0x32af98);
        self.text(
            [x + 134, y + 64, 184, 24],
            12,
            false,
            DT_LEFT,
            self.minor(),
            "全程 3.2 公里",
        );
        bubble(true, 393, 211, "收到，我带上相机。");
        bubble(false, 455, 100, "明天见！");
        self.pill([x + 16, h - 163, w - x - 32, 144], 12, self.panel());
        self.text(
            [x + 35, h - 159, 230, 40],
            20,
            false,
            DT_LEFT,
            self.minor(),
            "☺    +    ···",
        );
        self.pill(
            [w - 110, h - 65, 77, 31],
            7,
            if self.dark { 0x264234 } else { 0xe4f5e8 },
        );
        self.text(
            [w - 110, h - 65, 77, 31],
            13,
            true,
            DT_CENTER,
            0x10a057,
            "发送",
        );
    }
}

pub(super) unsafe fn paint_if_demo(w: HWND, dc: HDC) -> bool {
    let mode = GetPropW(w, DEMO) as usize;
    if mode == 0 {
        return false;
    }
    let profile = GetPropW(w, PROFILE) as usize;
    let mut cr = RECT::default();
    GetClientRect(w, &mut cr);
    let ui = Surface {
        dc,
        dpi: GetDpiForWindow(w).max(96) as i32,
        dark: mode == 2,
    };
    let width = (cr.right * 96 + ui.dpi / 2) / ui.dpi;
    let height = (cr.bottom * 96 + ui.dpi / 2) / ui.dpi;
    let saved = SaveDC(dc);
    ui.list(height, profile);
    ui.chat(width, height, profile);
    RestoreDC(dc, saved);
    true
}
