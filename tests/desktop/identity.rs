use super::*;

// No production hooks. avatars.ps1 builds a separate copy with a synthetic
// display source; UIA, ownership checks, extraction and rendering are real.
#[test]
#[ignore = "use tests/desktop/avatars.ps1 for a private display source"]
fn sidebar_uses_each_visible_accounts_own_avatar() {
    test_desktop("avatars", |exe, mock, label| unsafe {
        let a = spawn(mock, "--exact mock_window", label);
        let wa = find(&a, w!("Qt51514QWindowIcon"));
        let b = spawn(mock, "--exact mock_window", label);
        let wb = find(&b, w!("Qt51514QWindowIcon"));
        send(wa, MOCK_ACCOUNT, 1, 0x1818ed);
        send(wb, MOCK_ACCOUNT, 2, 0xed1818);
        let app = spawn(exe, "", label);
        let host = find(&app, w!("WeDock.Host"));
        wait_for("attached and named", || {
            list_count(host) == 2
                && GetAncestor(wa, GA_ROOT) == host
                && GetAncestor(wb, GA_ROOT) == host
                && (0..2).all(|i| matches!(item_name(host, i).as_str(), "Alice" | "Bob"))
        });
        for guest in [wa, wb] {
            let idx = usize::from(send(host, QUERY_STATE, 7, 0) != guest as usize);
            click_account(host, idx);
            wait_for("selected and rendered", || {
                in_host(host, guest) && avatar_matches(host, idx, wa)
            });
        }
        drag_account(host, 1, 0);
        wait_for("avatars follow accounts after reorder", || {
            avatar_matches(host, 0, wa) && avatar_matches(host, 1, wa)
        });
        send(host, WM_COMMAND, 202, 0);
        assert_eq!(WaitForSingleObject(app.0.hProcess, 4000), WAIT_OBJECT_0);
        drop((a, b));
    });
}

unsafe fn avatar_matches(host: HWND, idx: usize, alice: HWND) -> bool {
    let (name, color, wrong) = if send(host, QUERY_STATE, 7, idx as _) == alice as usize {
        ("Alice", 0xed1818, 0x1818ed)
    } else {
        ("Bob", 0x1818ed, 0xed1818)
    };
    let (width, _, pixels) = capture_client(host);
    let side = send(host, QUERY_STATE, 5, 0);
    let y = (hit_pt(host, 1, idx as _) >> 16) as usize;
    let count = |rgb| {
        pixels
            .chunks_exact(width as usize)
            .skip(y.saturating_sub(12))
            .take(24)
            .flat_map(|row| &row[..side])
            .filter(|&&p| near_rgb(p, rgb, 5))
            .count()
    };
    let correct = count(color);
    let other = count(wrong);
    if item_name(host, idx) != name || correct < 100 || other > 0 {
        return false;
    }
    println!("row {idx}: {name}, matching pixels={correct}, wrong pixels={other}");
    true
}

// Two different UIA providers on a private desktop; WeDock must not consult
// the active user's desktop, nor confuse a nickname with a conversation.
#[test]
fn profile_names_are_read_while_attached_and_follow_rail_order() {
    test_desktop("identity", |exe, mock, label| unsafe {
        let a = spawn(mock, "--exact mock_window", label);
        let wa = find(&a, w!("Qt51514QWindowIcon"));
        let b = spawn(mock, "--exact mock_window", label);
        let wb = find(&b, w!("Qt51514QWindowIcon"));
        let app = spawn(exe, "", label);
        let host = find(&app, w!("WeDock.Host"));
        wait_for("both clients attached", || {
            list_count(host) == 2
                && GetAncestor(wa, GA_ROOT) == host
                && GetAncestor(wb, GA_ROOT) == host
        });
        let original = active_idx(host);
        send(wa, MOCK_ACCOUNT, 1, 0x1818ed);
        send(wb, MOCK_ACCOUNT, 2, 0xed1818);
        let names_match = || {
            (0..2).all(|idx| {
                let w = send(host, QUERY_STATE, 7, idx as isize) as HWND;
                let name = if w == wa { "Alice" } else { "Bob" };
                item_name(host, idx) == name
            })
        };
        wait_for(
            "nickname providers discovered after initial docking",
            names_match,
        );
        assert_eq!(
            active_idx(host),
            original,
            "profile capture must never activate a client"
        );
        let old = item_name(host, 0);
        drag_account(host, 1, 0);
        wait_for("metadata follows reorder", || {
            item_name(host, 0) != old && names_match()
        });
        let idx = usize::from(send(host, QUERY_STATE, 7, 0) != wa as usize);
        send(host, WM_APP + 4, idx, 0);
        wait_for("first account selected", || in_host(host, wa));
        for (note, expected) in [("工作", "工作"), ("   ", "Alice")] {
            PostMessageW(host, WM_COMMAND, 105, 0);
            let mut dialog = null_mut();
            wait_for("rename dialog", || {
                dialog = FindWindowW(w!("WeDock.Rename"), w!("修改备注"));
                !dialog.is_null() && !GetDlgItem(dialog, 103).is_null()
            });
            send(
                GetDlgItem(dialog, 103),
                WM_SETTEXT,
                0,
                utf(note).as_ptr() as _,
            );
            send(dialog, WM_COMMAND, IDOK as usize, 0);
            wait_for("manual note overrides nickname unless blank", || {
                IsWindow(dialog) == 0 && item_name(host, idx) == expected
            });
            assert_eq!(item_name(host, 1 - idx), "Bob");
            let settings: serde_json::Value =
                serde_json::from_slice(&fs::read(exe.with_extension("json")).unwrap()).unwrap();
            let saved = &settings["notes"]["wechat:account:Alice"];
            assert_eq!(saved.as_str(), (expected == "工作").then_some(expected));
        }
        send(host, WM_COMMAND, 202, 0);
        assert_eq!(WaitForSingleObject(app.0.hProcess, 4000), WAIT_OBJECT_0);
        assert!(GetParent(wa).is_null() && GetParent(wb).is_null());
        drop((a, b));
        let _ = fs::remove_file(exe.with_extension("json"));
    });
}
