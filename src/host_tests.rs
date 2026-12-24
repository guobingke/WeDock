use super::*;
use updater::{CheckOutcome, ReleaseInfo, UpdateError, UpdateView, WorkerEvent};
use windows_sys::Win32::System::StationsAndDesktops::*;

#[test]
fn smooth_hover_and_press_start_at_the_last_painted_scale() {
    let mut view = ui::HostView {
        hover: ui::Hit::Account(0),
        ..Default::default()
    };
    assert_eq!(view.tile_scale(7), 1.0);
    view.pressed = ui::Hit::Account(0);
    assert_eq!(view.tile_scale(7), 1.0);
    view.tile_scales.insert(7, 1.025);
    assert_eq!(view.tile_scale(7), 1.025);
    assert_eq!(view.tile_scale(8), 1.0);
    view.reduced_motion = true;
    assert_eq!(view.tile_scale(7), 1.0);
}

#[test]
fn smooth_avatar_converges_without_overshoot_even_on_coarse_timers() {
    for (mut scale, goal) in [(1.0, 1.05), (1.05, 0.97), (0.97, 1.05), (1.05, 1.0)] {
        for _ in 0..5 {
            let next = advance_tile(scale, goal, 0.031);
            assert!((scale.min(goal)..=scale.max(goal)).contains(&next));
            scale = next;
        }
        assert_eq!(scale, goal);
    }
}

#[test]
fn smooth_rail_paint_preserves_full_updates_and_vacant_panes() {
    let client = RECT {
        right: 1920,
        bottom: 1080,
        ..Default::default()
    };
    for collapsed in [false, true] {
        for state in [None, Some((false, 1)), Some((true, 0))] {
            let l = ui::compute_layout((1920, 1080), 144, collapsed, 2, false, state, 0.0);
            let rail = l.paint_bounds(client, l.side_px);
            assert_eq!(rail.right, if l.show_vacant { 1920 } else { l.side_px });
            assert_eq!(rail.bottom, 1080);
            assert_eq!(l.paint_bounds(client, 1920).right, 1920);
        }
    }
}

#[test]
fn passive_tray_events_never_request_foreground() {
    for msg in [WM_MOUSEMOVE, WM_LBUTTONDOWN, WM_RBUTTONDOWN] {
        assert!(!tray_requests_foreground(msg));
    }
    for msg in [WM_LBUTTONUP, WM_RBUTTONUP, WM_CONTEXTMENU] {
        assert!(tray_requests_foreground(msg));
    }
}

#[test]
fn modal_loop_forwards_quit_to_the_outer_pump() {
    std::thread::spawn(|| unsafe {
        let mut msg = MSG::default();
        PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
        PostQuitMessage(32);
        assert!(!modal_message(&mut msg));
        assert_ne!(PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE), 0);
        assert_eq!((msg.message, msg.wParam), (WM_QUIT, 32));
    })
    .join()
    .unwrap();
}

#[test]
fn portrait_waits_for_switch_and_only_reads_selected_pane() {
    let now = Instant::now();
    let until = now + Duration::from_millis(SWITCH_QUIET_MS);
    assert!(!portrait_visible(false, true, Some(until), now));
    assert!(portrait_visible(false, true, Some(until), until));
    assert!(!portrait_visible(false, false, None, now));
    assert!(portrait_visible(true, false, Some(until), now));
}

#[test]
fn missing_navigation_is_not_a_read_receipt() {
    use badge::{Badge::*, Observation::*};
    let mut c = test_client(1);
    c.observe(Tab(Count(3)));
    for n in 1..=3 {
        c.observe(MissingTab);
        assert_eq!(c.tab_health.needs_surface(), n >= 2);
        assert_eq!(c.badge_count, 3);
    }
    // UIA went temporarily missing, but was the last positive source.
    c.observe(Tab(None));
    assert_eq!(c.badge_count, 0);
    c.observe(Print(Count(4)));
    c.observe(Tab(None));
    assert_eq!(c.badge_count, 4);
    c.observe(Rail(Count(5)));
    c.observe(Tab(None));
    assert_eq!(c.badge_count, 5);
    c.observe(Tab(Count(2)));
    assert!(!c.tab_health.needs_surface());
    assert_eq!(c.badge_count, 2);
    c.observe(Tab(None));
    assert_eq!(c.badge_count, 0);
}

#[test]
fn pure_dots_never_create_an_alert() {
    use badge::{Badge::*, Observation::*};
    let mut c = test_client(1);
    for dot in [Tab(Dot), Rail(Dot), Print(Dot)] {
        c.observe(Rail(Count(1)));
        c.observe(dot);
        if !matches!(dot, Tab(_)) {
            assert_eq!(c.badge_count, 1, "ignore one ambiguous OCR frame");
            c.observe(dot);
        }
        assert_eq!(c.badge_count, 0);
        assert!(c.pending.is_none());
    }
}

#[test]
fn bare_tab_is_not_proof_that_a_renderer_can_be_ignored() {
    use badge::{Badge::*, Observation::*};
    let mut c = test_client(1);
    c.observe(Tab(None));
    assert!(c.tab_health.needs_surface(), "never seen a number from UIA");
    c.observe(Rail(Count(2)));
    c.observe(Rail(None));
    c.observe(Tab(None));
    assert!(
        c.tab_health.needs_surface(),
        "bare label stayed unreliable after read"
    );
    assert_eq!(c.badge_count, 0);
    c.observe(Tab(Count(4)));
    assert!(!c.tab_health.needs_surface());
}

// Run the native host logic on a disposable desktop. No message pump, real
// account discovery, network worker, installer, or persisted configuration.
#[test]
fn private_host_tracks_update_events_and_rail_focus() {
    std::thread::spawn(|| unsafe {
        let label = wide(&format!("WeDockState-{}", std::process::id()));
        let desktop = CreateDesktopW(label.as_ptr(), null(), null(), 0, GENERIC_ALL, null());
        assert!(!desktop.is_null());
        let old = GetThreadDesktop(windows_sys::Win32::System::Threading::GetCurrentThreadId());
        assert_ne!(SetThreadDesktop(desktop), 0);
        let host = CreateWindowExW(
            0,
            w!("STATIC"),
            null(),
            WS_POPUP,
            0,
            0,
            1200,
            800,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        assert!(!host.is_null());
        let mut app = App::new(
            host,
            ui::Canvas::new().unwrap(),
            Settings::default(),
            Default::default(),
        );
        assert_eq!(app.sampler.source, badge::Source::Navigation);
        focus_and_filter(&mut app);
        check_notifications(&mut app);
        download_events(&mut app);
        if app.tray {
            desktop::tray(host, NIM_DELETE, 0, app.pulse.icon());
        }
        drop(app);
        RENDER.with(|r| *r.borrow_mut() = None);
        DestroyWindow(host);
        SetThreadDesktop(old);
        CloseDesktop(desktop);
    })
    .join()
    .unwrap();
}

unsafe fn check_rail_motion(app: &mut App) -> isize {
    let layout = app.current_layout();
    let [x, y, w, h] = layout.account_rows[0];
    let px = |dip: f32| (dip * layout.dpi as f32 / 96.0).round() as isize;
    let pt = px(x + w / 2.0) | (px(y + h / 2.0) << 16);
    app.sync_render();
    for _ in 0..1000 {
        assert_eq!(app.hit_at_lparam(pt), ui::Hit::Account(0));
    }
    let settle = |app: &mut App| {
        for _ in 0..6 {
            if !app.anim_running {
                break;
            }
            app.anim_last = Instant::now() - Duration::from_millis(32);
            app.tick_anim();
        }
        assert!(!app.anim_running);
    };
    let scale = || {
        RENDER.with(|r| {
            let state = r.borrow();
            let view = &state.as_ref().unwrap().view;
            view.tile_scale(view.visible_items[0].id)
        })
    };
    app.event(WM_MOUSEMOVE, 0, pt);
    assert_eq!(scale(), 1.0);
    for cancel in [WM_CAPTURECHANGED, WM_KEYDOWN, WM_LBUTTONUP] {
        app.event(WM_LBUTTONDOWN, 1, pt);
        settle(app);
        assert_eq!(scale(), if ui::reduced_motion() { 1.0 } else { 0.97 });
        // Release outside the row to avoid activating the mock client.
        app.event(cancel, VK_ESCAPE as usize, -1);
        settle(app);
        assert_eq!(scale(), if ui::reduced_motion() { 1.0 } else { 1.05 });
    }
    app.event(WM_MOUSELEAVE, 0, 0);
    settle(app);
    assert_eq!(scale(), 1.0);
    pt
}

unsafe fn focus_and_filter(app: &mut App) {
    use ui::Hit;
    assert!(app.tab_stops().contains(&Hit::HeroSecondary));
    assert!(!app.tab_stops().contains(&Hit::HeroLink));
    app.activate_hit(Hit::HeroPrimary);
    assert!(matches!(
        app.pending_modal.take(),
        Some(PendingModal::AddDialog)
    ));
    app.clients = vec![test_client(1), test_client(2)];
    app.active_id = Some(app.clients[1].id);
    app.focused_id = app.active_id;
    assert!(app.tab_stops().contains(&Hit::Account(1)));
    assert!(app.tab_stops().contains(&Hit::HeroLink));
    let first_row = check_rail_motion(app);
    app.activate_hit(Hit::Filter);
    assert_ne!(app.hit_at_lparam(first_row), Hit::Account(0));
    assert!(app.only_unread && app.tab_stops().contains(&Hit::NoUnreadReset));
    assert!(
        !app.handle_keydown(VK_F2),
        "empty filter must not edit a hidden account"
    );
    assert!(app.pending_modal.is_none());
    assert!(app.best_unread().is_none());
    app.activate_hit(Hit::NoUnreadReset);
    assert_eq!(app.hit_at_lparam(first_row), Hit::Account(0));
    assert_eq!(app.visible_indices(), [0, 1]);
    app.focus = Hit::Fold;
    assert!(app.handle_keydown(VK_TAB));
    assert!(app.keyboard_focus);
    assert!(app.handle_keydown(VK_F2));
    assert!(matches!(app.pending_modal.take(),
        Some(PendingModal::RenameAccount(id)) if Some(id) == app.active_id));
    assert!(app.handle_keydown(VK_ESCAPE));
    assert!(!app.keyboard_focus);
    app.activate_hit(Hit::Settings);
    assert!(matches!(
        app.pending_modal.take(),
        Some(PendingModal::SettingsDialog)
    ));
    app.clients.clear();
    app.redraw_host();
    assert!(app.current().is_none());
}

fn offer() -> ReleaseInfo {
    ReleaseInfo {
        tag: "v1.1.0".into(),
        version: "1.1.0".into(),
        html_url: "https://example.invalid/tag".into(),
        body: String::new(),
        download_url: String::new(),
        asset_size: 1024,
        sha256: None,
    }
}

unsafe fn check_notifications(app: &mut App) {
    let check = |a: &mut App, manual, result| {
        a.update_state = UpdateState::Checking {
            manual,
            had_available: a.last_available.is_some(),
        };
        assert_eq!(matches!(a.update_view(), UpdateView::Checking), manual);
        assert_eq!(a.has_available_update(), a.last_available.is_some());
        a.update_tx
            .send(WorkerEvent::CheckDone { manual, result })
            .unwrap();
        a.handle_update_events();
    };
    assert_eq!(app.current_release_url(), updater::DEFAULT_RELEASE_PAGE);
    assert!(matches!(app.update_view(), UpdateView::Idle));
    check(app, false, Err(UpdateError::Timeout));
    assert!(!app.has_available_update());
    check(app, true, Err(UpdateError::RateLimited));
    assert!(matches!(
        app.update_view(),
        UpdateView::Error {
            can_retry_download: false,
            ..
        }
    ));
    check(app, true, Ok(CheckOutcome::NotModified));
    assert!(matches!(app.update_view(), UpdateView::UpToDate));
    check(
        app,
        false,
        Ok(CheckOutcome::UpdateAvailable {
            info: offer(),
            etag: Some("v2".into()),
        }),
    );
    assert_eq!(app.update_etag.as_deref(), Some("v2"));
    check(app, false, Ok(CheckOutcome::NotModified));
    check(app, false, Err(UpdateError::Timeout));
    assert!(matches!(app.update_view(), UpdateView::Available { .. }));
    assert_eq!(app.current_release_url(), offer().html_url);
    for manual in [false, true] {
        check(
            app,
            manual,
            Ok(CheckOutcome::UpToDate {
                latest_tag: "v1.0.0".into(),
                etag: Some("v3".into()),
            }),
        );
        assert_eq!(matches!(app.update_view(), UpdateView::UpToDate), manual);
        assert!(!app.has_available_update());
        assert_eq!(app.update_etag.as_deref(), Some("v3"));
    }
}

unsafe fn download_events(app: &mut App) {
    app.update_state = UpdateState::Downloading {
        info: offer(),
        downloaded: 0,
        total: 0,
    };
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    app.download_cancel = Some(cancel.clone());
    app.cancel_update_download();
    assert!(cancel.load(Ordering::Relaxed));
    for (downloaded, total) in [(10, 70), (16, 0)] {
        app.update_tx
            .send(WorkerEvent::DownloadProgress { downloaded, total })
            .unwrap();
        app.handle_update_events();
    }
    assert!(matches!(
        app.update_view(),
        UpdateView::Downloading {
            downloaded: 16,
            total: 70,
            ..
        }
    ));
    for (error, retry) in [
        (UpdateError::Cancelled, None),
        (UpdateError::Timeout, Some(true)),
        (UpdateError::ReadOnlyDir("test".into()), Some(false)),
    ] {
        app.update_tx
            .send(WorkerEvent::DownloadDone {
                info: offer(),
                result: Err(error),
            })
            .unwrap();
        app.handle_update_events();
        assert!(app.download_cancel.is_none());
        assert_eq!(app.current_release_url(), offer().html_url);
        match app.update_view() {
            UpdateView::Available { .. } => assert_eq!(retry, None),
            UpdateView::Error {
                can_retry_download, ..
            } => assert_eq!(retry, Some(can_retry_download)),
            _ => panic!("unexpected download state"),
        }
    }
    // A modal window must defer applying the file. Never invoke the installer.
    app.modal_open = true;
    app.update_tx
        .send(WorkerEvent::DownloadDone {
            info: offer(),
            result: Ok("not-installed".into()),
        })
        .unwrap();
    app.handle_update_events();
    assert!(matches!(app.update_view(), UpdateView::Applying { .. }));
    assert!(app.pending_apply.take().is_some());
}

#[test]
fn versions_sort_numeric_preview_segments_before_stable() {
    let mut versions = [
        "1.0.0",
        "1.0.0-rc.3",
        "1.0.0-rc.11",
        "1.0.0-rc",
        "1.0.0-rc.a",
        "1.0.0-beta",
    ]
    .map(|s| updater::Version::parse(s).unwrap());
    versions.sort();
    assert_eq!(
        versions.map(|v| v.normalized()),
        [
            "1.0.0-beta",
            "1.0.0-rc",
            "1.0.0-rc.3",
            "1.0.0-rc.11",
            "1.0.0-rc.a",
            "1.0.0"
        ]
    );
}
