use super::*;

unsafe fn owned_dialog(host: HWND, class: *const u16) -> HWND {
    let mut dialog = null_mut();
    wait_for("visible owned dialog", || {
        dialog = FindWindowW(class, null());
        !dialog.is_null() && GetWindow(dialog, GW_OWNER) == host && IsWindowVisible(dialog) != 0
    });
    dialog
}

unsafe fn click_dip(dialog: HWND, x: i32, y: i32) {
    let dpi = GetDpiForWindow(dialog).max(96) as i32;
    let px = |v| ((v * dpi + 48) / 96) as isize;
    let point = px(x) | (px(y) << 16);
    send(dialog, WM_MOUSEMOVE, 0, point);
    send(dialog, WM_LBUTTONDOWN, 0, point);
    send(dialog, WM_LBUTTONUP, 0, point);
}

unsafe fn open_add(host: HWND) -> HWND {
    PostMessageW(host, WM_COMMAND, 102, 0);
    let dialog = owned_dialog(host, w!("WeDock.Add"));
    let dpi = GetDpiForWindow(dialog).max(96) as i32;
    let bounds = rect(dialog);
    assert_eq!(bounds.right - bounds.left, (400 * dpi + 48) / 96);
    assert_eq!(bounds.bottom - bounds.top, (462 * dpi + 48) / 96);
    dialog
}

#[test]
fn empty_add_refresh_discovers_and_attaches_only_the_mock_window() {
    test_desktop("add-refresh", |exe, mock, label| unsafe {
        write_auto_attach_disabled(exe);
        let app = spawn(exe, "", label);
        let host = find(&app, w!("WeDock.Host"));
        let add = open_add(host);
        // All clicks in this dialog stay below the launch card (92..196 DIP).
        click_dip(add, 64, 423);
        assert_eq!(list_count(host), 0);
        click_dip(add, 344, 264);
        assert_ne!(IsWindow(add), 0);
        frame(add, "add_empty");

        let guest = spawn(mock, "--exact mock_window", label);
        let wx = find(&guest, w!("Qt51514QWindowIcon"));
        click_dip(add, 64, 423);
        wait_for("candidate appeared", || list_count(host) == 1);
        assert!(GetParent(wx).is_null());
        frame(add, "add_candidate");
        click_dip(add, 275, 264); // locate, not attach
        assert_ne!(IsWindow(add), 0);
        assert!(GetParent(wx).is_null());
        click_dip(add, 344, 264);
        wait_for("selected candidate attached and dialog closed", || {
            IsWindow(add) == 0 && GetAncestor(wx, GA_ROOT) == host && in_host(host, wx)
        });

        // An already attached guest must not appear again as a candidate.
        let again = open_add(host);
        click_dip(again, 344, 264);
        assert_ne!(IsWindow(again), 0);
        click_dip(again, 334, 423);
        wait_for("add dismissed", || IsWindow(again) == 0);
        assert_eq!(GetAncestor(wx, GA_ROOT), host);
        send(host, WM_COMMAND, 202, 0);
        assert_eq!(WaitForSingleObject(app.0.hProcess, 4000), WAIT_OBJECT_0);
        assert!(GetParent(wx).is_null());
        drop(guest);
    });
}

#[test]
fn settings_manage_round_trip_and_batch_attach() {
    test_desktop("manage-add", |exe, mock, label| unsafe {
        write_auto_attach_disabled(exe);
        let first = spawn(mock, "--exact mock_window", label);
        let a = find(&first, w!("Qt51514QWindowIcon"));
        let second = spawn(mock, "--exact mock_window", label);
        let b = find(&second, w!("Qt51514QWindowIcon"));
        let app = spawn(exe, "", label);
        let host = find(&app, w!("WeDock.Host"));
        wait_for("two independent windows", || list_count(host) == 2);
        PostMessageW(host, WM_COMMAND, 104, 0);
        let settings = owned_dialog(host, w!("WeDock.Settings"));
        // Theme and rail preferences apply to the temporary test app only.
        click_dip(settings, 340, 118);
        wait_for("dark theme", || send(host, QUERY_STATE, 4, 0) & 4 != 0);
        click_dip(settings, 212, 118);
        wait_for("light theme", || send(host, QUERY_STATE, 4, 0) & 4 == 0);
        click_dip(settings, 380, 198);
        wait_for("compact rail", || send(host, QUERY_STATE, 4, 0) & 1 != 0);
        click_dip(settings, 380, 198);
        wait_for("expanded rail", || send(host, QUERY_STATE, 4, 0) & 1 == 0);
        click_dip(settings, 68, 514);

        let manage = owned_dialog(host, w!("WeDock.Manage"));
        click_dip(manage, 64, 363); // refresh
        click_dip(manage, 275, 117); // locate
        assert!(GetParent(a).is_null() && GetParent(b).is_null());
        click_dip(manage, 344, 117);
        wait_for("one attached", || {
            (GetAncestor(a, GA_ROOT) == host) ^ (GetAncestor(b, GA_ROOT) == host)
        });
        wait_for("manage keeps keyboard focus after attach", || {
            focus(manage) == manage
        });
        click_dip(manage, 340, 363);
        let add = owned_dialog(host, w!("WeDock.Add"));
        send(add, WM_KEYDOWN, VK_ESCAPE as usize, 0);
        wait_for("cancelled add", || IsWindow(add) == 0);

        PostMessageW(host, WM_COMMAND, 114, 0);
        let manage = owned_dialog(host, w!("WeDock.Manage"));
        click_dip(manage, 310, 417);
        wait_for("remaining candidates attached", || {
            GetAncestor(a, GA_ROOT) == host && GetAncestor(b, GA_ROOT) == host
        });
        wait_for("manage keeps keyboard focus after batch attach", || {
            focus(manage) == manage
        });
        click_dip(manage, 200, 417);
        let settings = owned_dialog(host, w!("WeDock.Settings"));
        click_dip(settings, 366, 582);
        wait_for("finished settings", || IsWindow(settings) == 0);
        send(host, WM_COMMAND, 202, 0);
        assert_eq!(WaitForSingleObject(app.0.hProcess, 4000), WAIT_OBJECT_0);
        assert!(GetParent(a).is_null() && GetParent(b).is_null());
        drop((first, second));
    });
}
