use super::*;
pub(crate) mod access;
pub(crate) mod modal;
mod panels;
use client::Kind;
use modal::{focus_ring, Control, Dialog, Panel, REFRESH};
#[cfg(test)]
mod tests;
use ui::{
    apply_rounded_window, clamp_to_monitor, palette, rect, scale, Canvas, PopoverIcon, F_ACC,
    F_BTN, F_HEAD, F_MENU, F_SUB, F_SUB_C,
};

#[derive(Clone)]
pub struct ManageRow {
    pub id: u64,
    pub kind: Kind,
    pub name: String,
    pub pid: u32,
    pub embedded: bool,
    pub failed: Option<&'static str>,
}

#[derive(Clone)]
pub struct SettingsSnap {
    pub theme: usize,
    pub dark: bool,
    pub collapsed: bool,
    pub autostart: bool,
    pub auto_attach: bool,
    pub auto_check_update: bool,
    pub current_version: String,
    pub update: updater::UpdateView,
    pub status: Option<String>,
}

pub enum SettingsAction {
    Refresh,
    SetTheme(usize),
    ToggleSidebar,
    ToggleAutostart,
    ToggleAutoAttach,
    ToggleAutoCheckUpdate,
    CheckUpdate,
    StartUpdate,
    CancelUpdate,
    OpenReleasePage,
    OpenManage,
    OpenShortcuts,
    RequestExit,
}

pub enum ManageAction {
    Refresh,
    OpenAdd,
    BackSettings,
    Attach(u64),
    Detach(u64),
    Locate(u64),
    AttachAll(Vec<u64>),
}

pub enum AddAction {
    Launch(Kind),
    Attach(u64),
    Locate(u64),
    Refresh,
}

// =========================================================================
// 1. 通用 400 DIP 显式二次确认弹窗（用于退出应用、开启自启、授权自启自动接入）
// =========================================================================
struct ConfirmState {
    dark: bool,
    title: String,
    body: String,
    confirm_label: String,
    danger: bool,
    hover: i32,
    accepted: bool,
    done: bool,
    canvas: Canvas,
}

unsafe fn paint_confirm(w: HWND, dc: HDC, st: &mut ConfirmState, focus: i32) {
    let r = rect(w);
    let dpi = GetDpiForWindow(w).max(96);
    if !st.canvas.begin(dc, r, dpi) {
        return;
    }
    let s = 96.0 / dpi as f32;
    let (cw, ch) = (r.right as f32 * s, r.bottom as f32 * s);
    let p = palette(st.dark);
    st.canvas.clear(p.paper);
    if !p.dark || p.high_contrast {
        st.canvas.stroke(
            [0.5, 0.5, (cw - 1.0).max(0.0), (ch - 1.0).max(0.0)],
            16.0,
            1.0,
            p.divider,
        );
    }
    st.canvas
        .text(&st.title, [24.0, 20.0, 316.0, 28.0], F_HEAD, p.ink);
    if st.hover == 1 {
        st.canvas.fill([352.0, 18.0, 32.0, 32.0], 16.0, p.hover);
    }
    st.canvas
        .text("×", [352.0, 17.0, 32.0, 32.0], F_BTN, p.minor);
    let mut y = 62.0;
    for line in st.body.lines() {
        st.canvas
            .text(line, [24.0, y, cw - 48.0, 22.0], F_SUB, p.minor);
        y += 22.0;
    }
    st.canvas.fill(
        [194.0, 144.0, 84.0, 38.0],
        19.0,
        if st.hover == 2 { p.hover } else { p.muted },
    );
    st.canvas
        .text("取消", [194.0, 144.0, 84.0, 38.0], F_BTN, p.ink);
    let ok_bg = if p.high_contrast {
        p.accent
    } else if st.danger {
        if st.hover == 3 {
            0xD93654
        } else {
            p.badge
        }
    } else if st.hover == 3 {
        p.indicator
    } else {
        p.accent
    };
    let ok_fg = if st.danger && !p.high_contrast {
        0xFFFFFF
    } else {
        p.on_accent
    };
    st.canvas.fill([288.0, 144.0, 88.0, 38.0], 19.0, ok_bg);
    st.canvas
        .text(&st.confirm_label, [288.0, 144.0, 88.0, 38.0], F_BTN, ok_fg);
    focus_ring(st, &st.canvas, focus, p);
    st.canvas.finish(w);
}

pub unsafe fn show_confirm(
    owner: HWND,
    dark: bool,
    title: &str,
    body: &str,
    confirm_label: &str,
    danger: bool,
) -> bool {
    let Ok(canvas) = Canvas::new() else {
        return false;
    };
    let module = GetModuleHandleW(null());
    let cls = w!("WeDock.Confirm");
    let wc = WNDCLASSW {
        hInstance: module,
        lpfnWndProc: Some(Dialog::<ConfirmState>::proc),
        lpszClassName: cls,
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        ..Default::default()
    };
    RegisterClassW(&wc);
    let dpi = GetDpiForWindow(owner).max(96) as i32;
    let (dw, dh) = (scale(400, dpi), scale(206, dpi));
    let mut hr = RECT::default();
    GetWindowRect(owner, &mut hr);
    let (x, y) = clamp_to_monitor(
        (hr.left + hr.right - dw) / 2,
        (hr.top + hr.bottom - dh) / 2,
        dw,
        dh,
        POINT {
            x: (hr.left + hr.right) / 2,
            y: (hr.top + hr.bottom) / 2,
        },
    );
    let state = Dialog::new(ConfirmState {
        dark,
        title: title.to_owned(),
        body: body.to_owned(),
        confirm_label: confirm_label.to_owned(),
        danger,
        hover: 0,
        accepted: false,
        done: false,
        canvas,
    });
    let dlg = CreateWindowExW(
        0,
        cls,
        wide(title).as_ptr(),
        WS_POPUP | WS_CLIPCHILDREN,
        x,
        y,
        dw,
        dh,
        owner,
        null_mut(),
        module,
        null(),
    );
    if dlg.is_null() {
        return false;
    }
    state.bind(dlg);
    apply_rounded_window(dlg, dark, palette(dark));
    EnableWindow(owner, 0);
    ShowWindow(dlg, SW_SHOW);
    SetForegroundWindow(dlg);
    SetFocus(dlg);
    let mut msg = MSG::default();
    while state.running(|s| s.done) && IsWindow(dlg) != 0 && crate::modal_message(&mut msg) {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    EnableWindow(owner, 1);
    if IsWindow(dlg) != 0 {
        SetWindowLongPtrW(dlg, GWLP_USERDATA, 0);
        DestroyWindow(dlg);
    }
    SetForegroundWindow(owner);
    state.body.into_inner().accepted
}

// =========================================================================
// 2. 432 DIP 设置弹窗（对齐 orbit.html#settings，排除重置示例与模拟发送）
// =========================================================================
struct SettingsState<'a> {
    snap: SettingsSnap,
    hover: i32,
    done: bool,
    next: Option<SettingsAction>,
    canvas: Canvas,
    on_action: Option<&'a mut dyn FnMut(HWND, SettingsAction) -> SettingsSnap>,
}

unsafe fn draw_switch(c: &Canvas, x: f32, y: f32, on: bool, p: ui::Palette) {
    let (tw, th) = (38.0, 23.0);
    c.fill(
        [x, y, tw, th],
        th / 2.0,
        if on {
            p.accent
        } else if p.dark && !p.high_contrast {
            0x757575
        } else {
            p.minor
        },
    );
    let knob_x = if on { x + tw - 11.5 } else { x + 11.5 };
    let knob_rgb = if on {
        p.on_accent
    } else if p.dark && !p.high_contrast {
        0xE4E4E4
    } else {
        p.paper
    };
    c.dot(knob_x, y + th / 2.0, 8.5, knob_rgb);
}

// hit codes:
// 1=close, 2=done, 3=exit, 10=system, 11=light, 12=dark,
// 20=toggle sidebar, 21=toggle autostart, 22=toggle auto_attach, 23=toggle auto_check_update,
// 30=manage windows, 31=shortcuts,
// 40=check update, 41=start/retry download, 42=cancel download, 43=open release page
unsafe fn paint_settings(w: HWND, dc: HDC, st: &mut SettingsState<'_>, focus: i32) {
    let r = rect(w);
    let dpi = GetDpiForWindow(w).max(96);
    if !st.canvas.begin(dc, r, dpi) {
        return;
    }
    let s = 96.0 / dpi as f32;
    let (cw, ch) = (r.right as f32 * s, r.bottom as f32 * s);
    let p = palette(st.snap.dark);
    st.canvas.clear(p.paper);
    if !p.dark || p.high_contrast {
        st.canvas.stroke(
            [0.5, 0.5, (cw - 1.0).max(0.0), (ch - 1.0).max(0.0)],
            18.0,
            1.0,
            p.divider,
        );
    }
    st.canvas
        .text("设置", [24.0, 20.0, 240.0, 28.0], F_HEAD, p.ink);
    if st.hover == 1 {
        st.canvas.fill([380.0, 18.0, 32.0, 32.0], 16.0, p.hover);
    }
    st.canvas
        .text("×", [380.0, 17.0, 32.0, 32.0], F_BTN, p.minor);

    st.canvas
        .text("颜色模式", [24.0, 58.0, 120.0, 22.0], F_MENU, p.ink);
    for (hit, x, label, icon, active) in [
        (
            10,
            24.0,
            "跟随系统",
            PopoverIcon::ThemeSystem,
            !matches!(st.snap.theme, desktop::LIGHT | desktop::DARK),
        ),
        (
            11,
            154.0,
            "浅色",
            PopoverIcon::ThemeLight,
            st.snap.theme == desktop::LIGHT,
        ),
        (
            12,
            284.0,
            "深色",
            PopoverIcon::ThemeDark,
            st.snap.theme == desktop::DARK,
        ),
    ] {
        let box_ = [x, 86.0, 122.0, 66.0];
        let bg = if active && p.dark && !p.high_contrast {
            0x383C46
        } else if st.hover == hit {
            p.hover
        } else {
            p.muted
        };
        st.canvas.fill(box_, 16.0, bg);
        if active {
            st.canvas.stroke(
                [box_[0] + 0.75, box_[1] + 0.75, box_[2] - 1.5, box_[3] - 1.5],
                15.25,
                1.5,
                p.accent,
            );
        }
        let fg = if active { p.accent } else { p.ink };
        st.canvas.draw_menu_icon(icon, x + 61.0, 108.0, fg);
        st.canvas
            .text(label, [x + 4.0, 124.0, 114.0, 22.0], F_SUB_C, fg);
    }

    for (hit, y, title, desc, on) in [
        (
            20,
            168.0,
            "展开账号侧栏",
            "显示账号备注与窗口状态",
            !st.snap.collapsed,
        ),
        (
            21,
            226.0,
            "开机自动启动",
            "登录 Windows 时在后台启动 WeDock",
            st.snap.autostart,
        ),
        (
            22,
            284.0,
            "启动时自动接入候选窗口",
            "启动 WeDock 时接入已登录的微信窗口",
            st.snap.auto_attach,
        ),
        (
            23,
            342.0,
            "自动检查更新",
            "启动后静默检查并每 6 小时自动检测新版本",
            st.snap.auto_check_update,
        ),
    ] {
        if st.hover == hit {
            st.canvas
                .fill([18.0, y + 3.0, cw - 36.0, 52.0], 12.0, p.hover);
        }
        st.canvas
            .text(title, [24.0, y + 8.0, 326.0, 22.0], F_MENU, p.ink);
        st.canvas
            .text(desc, [24.0, y + 30.0, 326.0, 18.0], F_SUB, p.minor);
        draw_switch(&st.canvas, cw - 24.0 - 38.0, y + 17.0, on, p);
        st.canvas
            .fill([24.0, y + 57.0, cw - 48.0, 1.0], 0.0, p.divider);
    }

    // 版本与原地更新区块
    let card = [24.0, 410.0, cw - 48.0, 78.0];
    st.canvas.fill(card, 14.0, p.muted);
    if !p.dark || p.high_contrast {
        st.canvas.stroke(
            [card[0] + 0.5, card[1] + 0.5, card[2] - 1.0, card[3] - 1.0],
            13.5,
            1.0,
            p.divider,
        );
    }
    let ver_title = format!("WeDock v{}", st.snap.current_version);
    st.canvas
        .text(&ver_title, [36.0, 419.0, 198.0, 22.0], F_MENU, p.ink);

    match &st.snap.update {
        updater::UpdateView::Idle => {
            st.canvas.fill(
                [312.0, 416.0, 84.0, 28.0],
                14.0,
                if st.hover == 40 { p.hover } else { p.paper },
            );
            st.canvas
                .text("检查更新", [312.0, 416.0, 84.0, 28.0], F_SUB_C, p.ink);
            st.canvas.text(
                "更新来源：guobingke/WeDock（GitHub Releases）",
                [36.0, 449.0, 360.0, 20.0],
                F_SUB,
                p.minor,
            );
        }
        updater::UpdateView::Checking => {
            st.canvas
                .text("检查中…", [312.0, 416.0, 84.0, 28.0], F_SUB_C, p.minor);
            st.canvas
                .text("正在检查更新…", [36.0, 449.0, 360.0, 20.0], F_SUB, p.minor);
        }
        updater::UpdateView::UpToDate => {
            st.canvas.fill(
                [312.0, 416.0, 84.0, 28.0],
                14.0,
                if st.hover == 40 { p.hover } else { p.paper },
            );
            st.canvas
                .text("检查更新", [312.0, 416.0, 84.0, 28.0], F_SUB_C, p.ink);
            st.canvas.text(
                "guobingke/WeDock 暂无可用更新",
                [36.0, 449.0, 360.0, 20.0],
                F_SUB,
                p.accent,
            );
        }
        updater::UpdateView::Available { version, .. } => {
            if st.hover == 43 {
                st.canvas.fill([242.0, 416.0, 56.0, 28.0], 12.0, p.hover);
            }
            st.canvas
                .text("发布页", [242.0, 416.0, 56.0, 28.0], F_SUB_C, p.accent);
            st.canvas.fill(
                [304.0, 416.0, 92.0, 28.0],
                14.0,
                if st.hover == 41 {
                    p.indicator
                } else {
                    p.accent
                },
            );
            st.canvas
                .text("立即更新", [304.0, 416.0, 92.0, 28.0], F_SUB_C, p.on_accent);
            let msg = format!("发现新版本 v{version}，支持原地更新并自动恢复窗口");
            st.canvas
                .text(&msg, [36.0, 449.0, 360.0, 20.0], F_SUB, p.accent);
        }
        updater::UpdateView::Downloading {
            version,
            downloaded,
            total,
        } => {
            st.canvas.fill(
                [332.0, 416.0, 64.0, 28.0],
                14.0,
                if st.hover == 42 { p.hover } else { p.paper },
            );
            st.canvas
                .text("取消", [332.0, 416.0, 64.0, 28.0], F_SUB_C, p.ink);
            let d_mb = *downloaded as f64 / (1024.0 * 1024.0);
            let (msg, frac) = if *total > 0 {
                let t_mb = *total as f64 / (1024.0 * 1024.0);
                let ratio = (*downloaded as f32 / *total as f32).clamp(0.0, 1.0);
                let pct = (ratio * 100.0).round() as u32;
                (
                    format!("正在下载 v{version} · {pct}% ({d_mb:.1} / {t_mb:.1} MB)"),
                    ratio,
                )
            } else {
                (format!("正在下载 v{version} · {d_mb:.1} MB"), 0.25)
            };
            st.canvas
                .text(&msg, [36.0, 446.0, 360.0, 18.0], F_SUB, p.minor);
            st.canvas.fill([36.0, 471.0, 360.0, 6.0], 3.0, p.divider);
            let fill_w = (360.0 * frac).clamp(6.0, 360.0);
            st.canvas.fill([36.0, 471.0, fill_w, 6.0], 3.0, p.accent);
        }
        updater::UpdateView::Applying { version } => {
            st.canvas
                .text("重启中…", [312.0, 416.0, 84.0, 28.0], F_SUB_C, p.accent);
            let msg = format!("v{version} 校验通过，正在安全恢复窗口并重启…");
            st.canvas
                .text(&msg, [36.0, 449.0, 360.0, 20.0], F_SUB, p.accent);
        }
        updater::UpdateView::Error { message, .. } => {
            if st.hover == 43 {
                st.canvas.fill([242.0, 416.0, 56.0, 28.0], 12.0, p.hover);
            }
            st.canvas
                .text("下载页", [242.0, 416.0, 56.0, 28.0], F_SUB_C, p.accent);
            st.canvas.fill(
                [308.0, 416.0, 88.0, 28.0],
                14.0,
                if st.hover == 40 || st.hover == 41 {
                    p.hover
                } else {
                    p.paper
                },
            );
            st.canvas
                .text("重试", [308.0, 416.0, 88.0, 28.0], F_SUB_C, p.ink);
            st.canvas
                .text(message, [36.0, 449.0, 360.0, 24.0], F_SUB, p.danger);
        }
    }

    for (hit, x, w_, label) in [(30, 24.0, 88.0, "窗口管理"), (31, 156.0, 80.0, "快捷键")] {
        if st.hover == hit {
            st.canvas
                .fill([x - 8.0, 498.0, w_ + 16.0, 32.0], 14.0, p.hover);
        }
        st.canvas
            .text(label, [x, 498.0, w_, 32.0], F_MENU, p.accent);
    }

    if let Some(msg) = &st.snap.status {
        st.canvas
            .text(msg, [24.0, 534.0, cw - 48.0, 20.0], F_SUB, p.danger);
    } else {
        st.canvas.text(
            "配置保存于程序同目录 WeDock.json，不含聊天内容。",
            [24.0, 534.0, cw - 48.0, 20.0],
            F_SUB,
            p.minor,
        );
    }

    if st.hover == 3 {
        st.canvas.fill([18.0, 564.0, 96.0, 38.0], 19.0, p.hover);
    }
    st.canvas
        .text("退出应用", [24.0, 564.0, 84.0, 38.0], F_MENU, p.danger);
    st.canvas.fill(
        [324.0, 564.0, 84.0, 38.0],
        19.0,
        if st.hover == 2 { p.indicator } else { p.accent },
    );
    st.canvas
        .text("完成", [324.0, 564.0, 84.0, 38.0], F_BTN, p.on_accent);
    focus_ring(st, &st.canvas, focus, p);
    st.canvas.finish(w);
}

pub unsafe fn show_settings(
    host: HWND,
    init: SettingsSnap,
    on_hwnd: impl FnOnce(HWND),
    on_action: &mut dyn FnMut(HWND, SettingsAction) -> SettingsSnap,
) -> Option<SettingsAction> {
    let Ok(canvas) = Canvas::new() else {
        return None;
    };
    let module = GetModuleHandleW(null());
    let cls = w!("WeDock.Settings");
    let wc = WNDCLASSW {
        hInstance: module,
        lpfnWndProc: Some(Dialog::<SettingsState<'_>>::proc),
        lpszClassName: cls,
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        ..Default::default()
    };
    RegisterClassW(&wc);
    let dpi = GetDpiForWindow(host).max(96) as i32;
    let (dw, dh) = (scale(432, dpi), scale(622, dpi));
    let mut hr = RECT::default();
    GetWindowRect(host, &mut hr);
    let (x, y) = clamp_to_monitor(
        (hr.left + hr.right - dw) / 2,
        (hr.top + hr.bottom - dh) / 2,
        dw,
        dh,
        POINT {
            x: (hr.left + hr.right) / 2,
            y: (hr.top + hr.bottom) / 2,
        },
    );
    let dark = init.dark;
    let state = Dialog::new(SettingsState {
        snap: init,
        hover: 0,
        done: false,
        next: None,
        canvas,
        on_action: Some(on_action),
    });
    let dlg = CreateWindowExW(
        0,
        cls,
        w!("设置"),
        WS_POPUP | WS_CLIPCHILDREN,
        x,
        y,
        dw,
        dh,
        host,
        null_mut(),
        module,
        null(),
    );
    if dlg.is_null() {
        return None;
    }
    on_hwnd(dlg);
    state.bind(dlg);
    apply_rounded_window(dlg, dark, palette(dark));
    EnableWindow(host, 0);
    ShowWindow(dlg, SW_SHOW);
    SetForegroundWindow(dlg);
    SetFocus(dlg);
    let mut msg = MSG::default();
    while state.running(|s| s.done) && IsWindow(dlg) != 0 && crate::modal_message(&mut msg) {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    EnableWindow(host, 1);
    if IsWindow(dlg) != 0 {
        SetWindowLongPtrW(dlg, GWLP_USERDATA, 0);
        DestroyWindow(dlg);
    }
    SetForegroundWindow(host);
    state.body.into_inner().next
}

// =========================================================================
// 3. 400 DIP 窗口管理弹窗（对齐 orbit.html#manage，含 PID、实时刷新与批量防重入）
// =========================================================================
struct ManageState<'a> {
    dark: bool,
    rows: Vec<ManageRow>,
    status: String,
    scroll: f32,
    hover: i32,
    busy: bool,
    done: bool,
    next: Option<ManageAction>,
    canvas: Canvas,
    on_action: Option<&'a mut dyn FnMut(ManageAction) -> (Vec<ManageRow>, String)>,
}

// hit codes:
// 1=close, 2=refresh, 3=add, 4=back settings, 5=primary (attach all / done)
// 100 + i*2 = row primary (detach/attach/retry), 100 + i*2 + 1 = row locate
fn manage_hit(st: &ManageState<'_>, dx: f32, dy: f32) -> i32 {
    if (352.0..=384.0).contains(&dx) && (18.0..=50.0).contains(&dy) {
        return 1;
    }
    if (88.0..=334.0).contains(&dy) {
        for (i, row) in st.rows.iter().enumerate() {
            let y = 88.0 + i as f32 * 60.0 - st.scroll;
            if dy >= y && dy < y + 60.0 {
                if (312.0..=376.0).contains(&dx) && (y + 12.0..=y + 46.0).contains(&dy) {
                    return 100 + (i as i32) * 2;
                }
                if !row.embedded
                    && (246.0..=304.0).contains(&dx)
                    && (y + 12.0..=y + 46.0).contains(&dy)
                {
                    return 100 + (i as i32) * 2 + 1;
                }
            }
        }
    }
    if (348.0..=378.0).contains(&dy) {
        if (24.0..=114.0).contains(&dx) {
            return 2;
        }
        if (300.0..=376.0).contains(&dx) {
            return 3;
        }
    }
    if (398.0..=436.0).contains(&dy) {
        if (154.0..=244.0).contains(&dx) {
            return 4;
        }
        if (254.0..=376.0).contains(&dx) {
            return 5;
        }
    }
    0
}

unsafe fn paint_manage(w: HWND, dc: HDC, st: &mut ManageState<'_>, focus: i32) {
    let r = rect(w);
    let dpi = GetDpiForWindow(w).max(96);
    if !st.canvas.begin(dc, r, dpi) {
        return;
    }
    let s = 96.0 / dpi as f32;
    let (cw, ch) = (r.right as f32 * s, r.bottom as f32 * s);
    let p = palette(st.dark);
    st.canvas.clear(p.paper);
    if !p.dark || p.high_contrast {
        st.canvas.stroke(
            [0.5, 0.5, (cw - 1.0).max(0.0), (ch - 1.0).max(0.0)],
            18.0,
            1.0,
            p.divider,
        );
    }
    st.canvas
        .text("窗口管理", [24.0, 20.0, 280.0, 28.0], F_HEAD, p.ink);
    if st.hover == 1 {
        st.canvas.fill([352.0, 18.0, 32.0, 32.0], 16.0, p.hover);
    }
    st.canvas
        .text("×", [352.0, 17.0, 32.0, 32.0], F_BTN, p.minor);
    st.canvas
        .text(&st.status, [24.0, 56.0, cw - 48.0, 22.0], F_SUB, p.minor);

    if st.rows.is_empty() {
        st.canvas.text(
            "暂无微信窗口，请刷新列表或添加账号。",
            [24.0, 180.0, cw - 48.0, 28.0],
            F_SUB_C,
            p.minor,
        );
    } else {
        st.canvas.clip_rows(88., 334., cw);
        for (i, row) in st.rows.iter().enumerate() {
            let y = 88.0 + i as f32 * 60.0 - st.scroll;
            if y + 60.0 < 88.0 || y > 334.0 {
                continue;
            }
            st.canvas.draw_wechat_badge(24.0, y + 15.0, 28.0);
            let text_w = if row.embedded { 244.0 } else { 180.0 };
            st.canvas
                .text(&row.name, [62.0, y + 10.0, text_w, 22.0], F_ACC, p.ink);
            let state_str = if row.embedded {
                "已接入"
            } else if row.failed.is_some() {
                "接入失败"
            } else {
                "独立窗口"
            };
            let sub = format!("{} · {state_str} · PID {}", row.kind.label(), row.pid);
            st.canvas.text(
                &sub,
                [62.0, y + 32.0, text_w, 18.0],
                F_SUB,
                if row.failed.is_some() {
                    p.danger
                } else {
                    p.minor
                },
            );
            let pri_hit = 100 + (i as i32) * 2;
            let loc_hit = pri_hit + 1;
            if !row.embedded {
                st.canvas.fill(
                    [246.0, y + 13.0, 58.0, 32.0],
                    16.0,
                    if st.hover == loc_hit {
                        p.hover
                    } else {
                        p.muted
                    },
                );
                st.canvas
                    .text("定位", [246.0, y + 13.0, 58.0, 32.0], F_SUB_C, p.ink);
            }
            let lbl = if row.embedded {
                "弹出"
            } else if row.failed.is_some() {
                "重试"
            } else {
                "接入"
            };
            st.canvas.fill(
                [312.0, y + 13.0, 64.0, 32.0],
                16.0,
                if st.hover == pri_hit {
                    p.hover
                } else {
                    p.muted
                },
            );
            st.canvas
                .text(lbl, [312.0, y + 13.0, 64.0, 32.0], F_SUB_C, p.ink);
            st.canvas
                .fill([24.0, y + 59.0, cw - 48.0, 1.0], 0.0, p.divider);
        }
        st.canvas.unclip_rows();
    }
    if st.hover == 2 {
        st.canvas.fill([18.0, 348.0, 96.0, 30.0], 14.0, p.hover);
    }
    st.canvas
        .text("刷新列表", [24.0, 348.0, 84.0, 30.0], F_MENU, p.accent);
    if st.hover == 3 {
        st.canvas.fill([296.0, 348.0, 84.0, 30.0], 14.0, p.hover);
    }
    st.canvas
        .text("添加账号", [304.0, 348.0, 72.0, 30.0], F_MENU, p.accent);

    let pending: usize = st.rows.iter().filter(|r| !r.embedded).count();
    st.canvas.fill(
        [154.0, 398.0, 90.0, 38.0],
        19.0,
        if st.hover == 4 { p.hover } else { p.muted },
    );
    st.canvas
        .text("返回设置", [154.0, 398.0, 90.0, 38.0], F_BTN, p.ink);
    let ok_label = if pending > 0 {
        format!("一键接入 ({pending})")
    } else {
        "完成".to_owned()
    };
    st.canvas.fill(
        [254.0, 398.0, 122.0, 38.0],
        19.0,
        if st.busy {
            p.muted
        } else if st.hover == 5 {
            p.indicator
        } else {
            p.accent
        },
    );
    st.canvas.text(
        &ok_label,
        [254.0, 398.0, 122.0, 38.0],
        F_BTN,
        if st.busy { p.minor } else { p.on_accent },
    );
    focus_ring(st, &st.canvas, focus, p);
    st.canvas.finish(w);
}

pub unsafe fn show_manage(
    host: HWND,
    dark: bool,
    rows: Vec<ManageRow>,
    status: String,
    on_open: impl FnOnce(HWND),
    on_action: &mut dyn FnMut(ManageAction) -> (Vec<ManageRow>, String),
) -> Option<ManageAction> {
    let Ok(canvas) = Canvas::new() else {
        return None;
    };
    let module = GetModuleHandleW(null());
    let cls = w!("WeDock.Manage");
    let wc = WNDCLASSW {
        hInstance: module,
        lpfnWndProc: Some(Dialog::<ManageState<'_>>::proc),
        lpszClassName: cls,
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        ..Default::default()
    };
    RegisterClassW(&wc);
    let dpi = GetDpiForWindow(host).max(96) as i32;
    let (dw, dh) = (scale(400, dpi), scale(458, dpi));
    let mut hr = RECT::default();
    GetWindowRect(host, &mut hr);
    let (x, y) = clamp_to_monitor(
        (hr.left + hr.right - dw) / 2,
        (hr.top + hr.bottom - dh) / 2,
        dw,
        dh,
        POINT {
            x: (hr.left + hr.right) / 2,
            y: (hr.top + hr.bottom) / 2,
        },
    );
    let state = Dialog::new(ManageState {
        dark,
        rows,
        status,
        scroll: 0.0,
        hover: 0,
        busy: false,
        done: false,
        next: None,
        canvas,
        on_action: Some(on_action),
    });
    let dlg = CreateWindowExW(
        0,
        cls,
        w!("窗口管理"),
        WS_POPUP | WS_CLIPCHILDREN,
        x,
        y,
        dw,
        dh,
        host,
        null_mut(),
        module,
        null(),
    );
    if dlg.is_null() {
        return None;
    }
    on_open(dlg);
    state.bind(dlg);
    apply_rounded_window(dlg, dark, palette(dark));
    EnableWindow(host, 0);
    ShowWindow(dlg, SW_SHOW);
    SetForegroundWindow(dlg);
    SetFocus(dlg);
    let mut msg = MSG::default();
    while state.running(|s| s.done) && IsWindow(dlg) != 0 && crate::modal_message(&mut msg) {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    EnableWindow(host, 1);
    if IsWindow(dlg) != 0 {
        SetWindowLongPtrW(dlg, GWLP_USERDATA, 0);
        DestroyWindow(dlg);
    }
    SetForegroundWindow(host);
    state.body.into_inner().next
}

// =========================================================================
// 4. 400 DIP 添加账号与具体候选窗口选择弹窗（对齐 orbit.html#add）
// =========================================================================
struct AddState<'a> {
    scroll: f32,
    dark: bool,
    candidates: Vec<ManageRow>,
    hover: i32,
    done: bool,
    canvas: Canvas,
    on_action: Option<&'a mut dyn FnMut(AddAction) -> (Vec<ManageRow>, bool)>,
}

// 1=close, 2=launch wechat, 4=refresh, 5=done, 100+i*2=attach, 100+i*2+1=locate
fn add_hit(st: &AddState<'_>, dx: f32, dy: f32) -> i32 {
    if (352.0..=384.0).contains(&dx) && (18.0..=50.0).contains(&dy) {
        return 1;
    }
    if (92.0..=196.0).contains(&dy) && (24.0..=376.0).contains(&dx) {
        return 2;
    }
    if (238.0..394.0).contains(&dy) {
        let i = ((dy - 238. + st.scroll) / 52.).floor() as usize;
        if i >= st.candidates.len() {
            return 0;
        }
        let y = 238.0 + i as f32 * 52.0 - st.scroll;
        if dy >= y && dy < y + 52.0 {
            if (312.0..=376.0).contains(&dx) && (y + 10.0..=y + 42.0).contains(&dy) {
                return 100 + (i as i32) * 2;
            }
            if (246.0..=304.0).contains(&dx) && (y + 10.0..=y + 42.0).contains(&dy) {
                return 100 + (i as i32) * 2 + 1;
            }
        }
    }
    if (404.0..=442.0).contains(&dy) {
        if (24.0..=114.0).contains(&dx) {
            return 4;
        }
        if (292.0..=376.0).contains(&dx) {
            return 5;
        }
    }
    0
}

unsafe fn paint_add(w: HWND, dc: HDC, st: &mut AddState<'_>, focus: i32) {
    let r = rect(w);
    let dpi = GetDpiForWindow(w).max(96);
    if !st.canvas.begin(dc, r, dpi) {
        return;
    }
    let s = 96.0 / dpi as f32;
    let (cw, ch) = (r.right as f32 * s, r.bottom as f32 * s);
    let p = palette(st.dark);
    st.canvas.clear(p.paper);
    if !p.dark || p.high_contrast {
        st.canvas.stroke(
            [0.5, 0.5, (cw - 1.0).max(0.0), (ch - 1.0).max(0.0)],
            18.0,
            1.0,
            p.divider,
        );
    }
    st.canvas
        .text("添加账号", [24.0, 20.0, 280.0, 28.0], F_HEAD, p.ink);
    if st.hover == 1 {
        st.canvas.fill([352.0, 18.0, 32.0, 32.0], 16.0, p.hover);
    }
    st.canvas
        .text("×", [352.0, 17.0, 32.0, 32.0], F_BTN, p.minor);
    st.canvas.text(
        "启动微信，或选择已登录的独立窗口。",
        [24.0, 56.0, cw - 48.0, 22.0],
        F_SUB,
        p.minor,
    );

    st.canvas.fill(
        [24.0, 92.0, 352.0, 104.0],
        16.0,
        if st.hover == 2 { p.hover } else { p.muted },
    );
    st.canvas.draw_wechat_badge(44.0, 120.0, 48.0);
    st.canvas
        .text("启动微信", [104.0, 119.0, 216.0, 24.0], F_ACC, p.ink);
    st.canvas.text(
        "登录账号后，刷新下方列表",
        [104.0, 147.0, 216.0, 20.0],
        F_SUB,
        p.minor,
    );
    st.canvas
        .text("↗", [326.0, 128.0, 30.0, 32.0], F_BTN, p.accent);

    st.canvas.text(
        "已发现的独立窗口",
        [24.0, 212.0, 240.0, 20.0],
        F_MENU,
        p.ink,
    );
    if st.candidates.is_empty() {
        st.canvas.text(
            "暂无可接入的微信窗口",
            [24.0, 272.0, cw - 48.0, 24.0],
            F_SUB_C,
            p.minor,
        );
    } else {
        st.canvas.clip_rows(238., 394., cw);
        for (i, row) in st
            .candidates
            .iter()
            .enumerate()
            .skip((st.scroll / 52.) as usize)
            .take(4)
        {
            let y = 238.0 + i as f32 * 52.0 - st.scroll;
            st.canvas.draw_wechat_badge(24.0, y + 12.0, 26.0);
            st.canvas
                .text(&row.name, [58.0, y + 6.0, 180.0, 22.0], F_ACC, p.ink);
            st.canvas.text(
                &format!("{} · PID {}", row.kind.label(), row.pid),
                [58.0, y + 28.0, 180.0, 18.0],
                F_SUB,
                p.minor,
            );
            let att = 100 + (i as i32) * 2;
            let loc = att + 1;
            st.canvas.fill(
                [246.0, y + 10.0, 58.0, 30.0],
                15.0,
                if st.hover == loc { p.hover } else { p.muted },
            );
            st.canvas
                .text("定位", [246.0, y + 10.0, 58.0, 30.0], F_SUB_C, p.ink);
            st.canvas.fill(
                [312.0, y + 10.0, 64.0, 30.0],
                15.0,
                if st.hover == att {
                    p.indicator
                } else {
                    p.accent
                },
            );
            st.canvas
                .text("接入", [312.0, y + 10.0, 64.0, 30.0], F_SUB_C, p.on_accent);
            st.canvas
                .fill([24.0, y + 51.0, cw - 48.0, 1.0], 0.0, p.divider);
        }
        st.canvas.unclip_rows();
    }

    if st.hover == 4 {
        st.canvas.fill([18.0, 404.0, 96.0, 38.0], 19.0, p.hover);
    }
    st.canvas
        .text("刷新列表", [24.0, 404.0, 84.0, 38.0], F_MENU, p.accent);
    st.canvas.fill(
        [292.0, 404.0, 84.0, 38.0],
        19.0,
        if st.hover == 5 { p.hover } else { p.muted },
    );
    st.canvas
        .text("完成", [292.0, 404.0, 84.0, 38.0], F_BTN, p.ink);
    focus_ring(st, &st.canvas, focus, p);
    st.canvas.finish(w);
}

pub unsafe fn show_add(
    host: HWND,
    dark: bool,
    candidates: Vec<ManageRow>,
    on_open: impl FnOnce(HWND),
    on_action: &mut dyn FnMut(AddAction) -> (Vec<ManageRow>, bool),
) {
    let Ok(canvas) = Canvas::new() else { return };
    let module = GetModuleHandleW(null());
    let cls = w!("WeDock.Add");
    let wc = WNDCLASSW {
        hInstance: module,
        lpfnWndProc: Some(Dialog::<AddState<'_>>::proc),
        lpszClassName: cls,
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        ..Default::default()
    };
    RegisterClassW(&wc);
    let dpi = GetDpiForWindow(host).max(96) as i32;
    let (dw, dh) = (scale(400, dpi), scale(462, dpi));
    let mut hr = RECT::default();
    GetWindowRect(host, &mut hr);
    let (x, y) = clamp_to_monitor(
        (hr.left + hr.right - dw) / 2,
        (hr.top + hr.bottom - dh) / 2,
        dw,
        dh,
        POINT {
            x: (hr.left + hr.right) / 2,
            y: (hr.top + hr.bottom) / 2,
        },
    );
    let state = Dialog::new(AddState {
        scroll: 0.,
        dark,
        candidates,
        hover: 0,
        done: false,
        canvas,
        on_action: Some(on_action),
    });
    let dlg = CreateWindowExW(
        0,
        cls,
        w!("添加账号"),
        WS_POPUP | WS_CLIPCHILDREN,
        x,
        y,
        dw,
        dh,
        host,
        null_mut(),
        module,
        null(),
    );
    if dlg.is_null() {
        return;
    }
    on_open(dlg);
    state.bind(dlg);
    apply_rounded_window(dlg, dark, palette(dark));
    EnableWindow(host, 0);
    ShowWindow(dlg, SW_SHOW);
    SetForegroundWindow(dlg);
    SetFocus(dlg);
    let mut msg = MSG::default();
    while state.running(|s| s.done) && IsWindow(dlg) != 0 && crate::modal_message(&mut msg) {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    EnableWindow(host, 1);
    if IsWindow(dlg) != 0 {
        SetWindowLongPtrW(dlg, GWLP_USERDATA, 0);
        DestroyWindow(dlg);
    }
    SetForegroundWindow(host);
}

// =========================================================================
// 5. 400 DIP 快捷键说明弹窗（对齐 orbit.html#keys）
// =========================================================================
struct ShortcutsState {
    dark: bool,
    hover: i32,
    back_to_settings: bool,
    done: bool,
    canvas: Canvas,
}

const SHORTCUTS: [(&str, &str); 8] = [
    ("只看未读 / 显示全部", "Alt + U"),
    ("下一个未读", "Alt + ↓"),
    ("收展侧栏", "Alt + B"),
    ("打开账号菜单", "Shift + F10"),
    ("修改备注与标识", "F2"),
    ("移动账号顺序", "Ctrl + ↑ / ↓"),
    ("刷新发现窗口", "F5"),
    ("关闭浮层 / 取消", "Esc"),
];
unsafe fn paint_shortcuts(w: HWND, dc: HDC, st: &mut ShortcutsState, focus: i32) {
    let r = rect(w);
    let dpi = GetDpiForWindow(w).max(96);
    if !st.canvas.begin(dc, r, dpi) {
        return;
    }
    let s = 96.0 / dpi as f32;
    let (cw, ch) = (r.right as f32 * s, r.bottom as f32 * s);
    let p = palette(st.dark);
    st.canvas.clear(p.paper);
    if !p.dark || p.high_contrast {
        st.canvas.stroke(
            [0.5, 0.5, (cw - 1.0).max(0.0), (ch - 1.0).max(0.0)],
            18.0,
            1.0,
            p.divider,
        );
    }
    st.canvas
        .text("快捷键", [24.0, 20.0, 260.0, 28.0], F_HEAD, p.ink);
    if st.hover == 1 {
        st.canvas.fill([352.0, 18.0, 32.0, 32.0], 16.0, p.hover);
    }
    st.canvas
        .text("×", [352.0, 17.0, 32.0, 32.0], F_BTN, p.minor);
    st.canvas.text(
        "仅焦点在侧栏时生效，进入聊天后由客户端处理。",
        [24.0, 56.0, cw - 48.0, 20.0],
        F_SUB,
        p.minor,
    );

    for (i, (label, combo)) in SHORTCUTS.iter().enumerate() {
        let y = 90.0 + i as f32 * 39.0;
        st.canvas.text(label, [24.0, y, 220.0, 38.0], F_MENU, p.ink);
        let kw = (st.canvas.measure_text(combo, F_SUB) + 18.0).max(46.0);
        let kx = cw - 24.0 - kw;
        st.canvas.fill([kx, y + 7.0, kw, 24.0], 6.0, p.muted);
        st.canvas
            .stroke([kx, y + 7.0, kw, 24.0], 6.0, 1.0, p.divider);
        st.canvas
            .text(combo, [kx, y + 7.0, kw, 24.0], F_SUB_C, p.ink);
        st.canvas
            .fill([24.0, y + 38.0, cw - 48.0, 1.0], 0.0, p.divider);
    }

    st.canvas.fill(
        [188.0, 418.0, 90.0, 38.0],
        19.0,
        if st.hover == 2 { p.hover } else { p.muted },
    );
    st.canvas
        .text("返回设置", [188.0, 418.0, 90.0, 38.0], F_BTN, p.ink);
    st.canvas.fill(
        [288.0, 418.0, 88.0, 38.0],
        19.0,
        if st.hover == 3 { p.indicator } else { p.accent },
    );
    st.canvas
        .text("完成", [288.0, 418.0, 88.0, 38.0], F_BTN, p.on_accent);
    focus_ring(st, &st.canvas, focus, p);
    st.canvas.finish(w);
}

pub unsafe fn show_shortcuts(host: HWND, dark: bool) -> bool {
    let Ok(canvas) = Canvas::new() else {
        return false;
    };
    let module = GetModuleHandleW(null());
    let cls = w!("WeDock.Shortcuts");
    let wc = WNDCLASSW {
        hInstance: module,
        lpfnWndProc: Some(Dialog::<ShortcutsState>::proc),
        lpszClassName: cls,
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        ..Default::default()
    };
    RegisterClassW(&wc);
    let dpi = GetDpiForWindow(host).max(96) as i32;
    let (dw, dh) = (scale(400, dpi), scale(476, dpi));
    let mut hr = RECT::default();
    GetWindowRect(host, &mut hr);
    let (x, y) = clamp_to_monitor(
        (hr.left + hr.right - dw) / 2,
        (hr.top + hr.bottom - dh) / 2,
        dw,
        dh,
        POINT {
            x: (hr.left + hr.right) / 2,
            y: (hr.top + hr.bottom) / 2,
        },
    );
    let state = Dialog::new(ShortcutsState {
        dark,
        hover: 0,
        back_to_settings: false,
        done: false,
        canvas,
    });
    let dlg = CreateWindowExW(
        0,
        cls,
        w!("快捷键"),
        WS_POPUP | WS_CLIPCHILDREN,
        x,
        y,
        dw,
        dh,
        host,
        null_mut(),
        module,
        null(),
    );
    if dlg.is_null() {
        return false;
    }
    state.bind(dlg);
    apply_rounded_window(dlg, dark, palette(dark));
    EnableWindow(host, 0);
    ShowWindow(dlg, SW_SHOW);
    SetForegroundWindow(dlg);
    SetFocus(dlg);
    let mut msg = MSG::default();
    while state.running(|s| s.done) && IsWindow(dlg) != 0 && crate::modal_message(&mut msg) {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    EnableWindow(host, 1);
    if IsWindow(dlg) != 0 {
        SetWindowLongPtrW(dlg, GWLP_USERDATA, 0);
        DestroyWindow(dlg);
    }
    SetForegroundWindow(host);
    state.body.into_inner().back_to_settings
}
