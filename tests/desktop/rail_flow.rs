use super::*;

unsafe fn point(w: HWND, x: i32, y: i32) -> isize {
    let dpi = GetDpiForWindow(w).max(96) as i32;
    let px = |dip| ((dip * dpi + 48) / 96) as isize;
    (px(y) << 16) | px(x)
}

unsafe fn menu_for(host: HWND, index: isize) -> HWND {
    let pt = hit_pt(host, 1, index);
    assert!(pt >= 0);
    PostMessageW(host, WM_RBUTTONUP, 0, pt);
    let mut menu = null_mut();
    wait_for("visible account actions", || {
        menu = FindWindowW(w!("WeDock.Popover"), w!("账号菜单"));
        !menu.is_null() && IsWindowVisible(menu) != 0
    });
    menu
}

#[test]
fn rail_pin_edit_filter_and_theme_keep_the_correct_account() {
    test_desktop("rail-flow", |exe, mock, label| unsafe {
        let a = spawn(mock, "--exact mock_window", label);
        let wa = find(&a, w!("Qt51514QWindowIcon"));
        let b = spawn(mock, "--exact mock_window", label);
        let wb = find(&b, w!("Qt51514QWindowIcon"));
        send(wa, MOCK_ACCOUNT, 1, 0x1818ed);
        send(wb, MOCK_ACCOUNT, 2, 0xed1818);
        let app = spawn(exe, "", label);
        let host = find(&app, w!("WeDock.Host"));
        wait_for("two numbered guests", || {
            list_count(host) == 2
                && GetAncestor(wa, GA_ROOT) == host
                && GetAncestor(wb, GA_ROOT) == host
                && (0..2).all(|i| item_name(host, i).starts_with("微信 "))
        });
        let guest = |i| send(host, QUERY_STATE, 7, i) as HWND;
        let original = guest(active_idx(host));
        let pinned = guest(1);
        let name = item_name(host, 1);
        let menu = menu_for(host, 1);
        // Third action after the 56 DIP identity header: move to front.
        send(menu, WM_LBUTTONDOWN, 0, point(menu, 90, 152));
        send(menu, WM_LBUTTONUP, 0, point(menu, 90, 152));
        wait_for("pin without switching accounts", || {
            IsWindow(menu) == 0 && guest(0) == pinned && guest(active_idx(host)) == original
        });
        assert_eq!(item_name(host, 0), name);

        let menu = menu_for(host, 0);
        // Start above the actions so a previous pointer hover cannot pick a row.
        send(menu, WM_MOUSEMOVE, 0, point(menu, 80, 20));
        for vk in [VK_DOWN, VK_DOWN, VK_SPACE] {
            send(menu, WM_KEYDOWN, vk as usize, 0);
        }
        let mut dlg = null_mut();
        wait_for("edit pinned account via keyboard", || {
            dlg = FindWindowW(w!("WeDock.Rename"), w!("修改备注"));
            !dlg.is_null() && !GetDlgItem(dlg, 103).is_null()
        });
        send(GetDlgItem(dlg, 103), WM_SETTEXT, 0, w!("项目组") as _);
        // Account portrait, initial, then the fourth color swatch.
        for (x, y) in [(70, 194), (180, 194), (145, 236)] {
            let pt = point(dlg, x, y);
            send(dlg, WM_MOUSEMOVE, 0, pt);
            send(dlg, WM_LBUTTONDOWN, 0, pt);
            send(dlg, WM_LBUTTONUP, 0, pt);
        }
        send(dlg, WM_LBUTTONDOWN, 0, point(dlg, 330, 332));
        send(dlg, WM_LBUTTONUP, 0, point(dlg, 330, 332));
        wait_for("initial saved on pinned guest", || {
            IsWindow(dlg) == 0 && item_name(host, 0) == "项目组"
        });
        let config: serde_json::Value =
            serde_json::from_slice(&fs::read(exe.with_extension("json")).unwrap()).unwrap();
        let account = config["order"][0][0].as_str().unwrap();
        let profile = &config["profiles"][account];
        assert_eq!(profile["mode"], "initial");
        assert_eq!(profile["tone"], 3);
        assert_eq!(config["order"][0][1], "项目组");
        assert_eq!(config["auto_check_update"], false);

        send(host, WM_COMMAND, 112, 0);
        wait_for("empty unread filter", || list_count(host) == 0);
        send(host, WM_KEYDOWN, VK_UP as usize, 0);
        send(host, WM_COMMAND, 119, 0); // Pin is disabled while filtered.
        send(pinned, WM_SETTEXT, 0, w!("微信 (3)") as _);
        wait_for("filter shows only the renamed guest", || {
            list_count(host) == 1 && item_name(host, 0) == "项目组"
        });
        for (theme, dark) in [(206, true), (205, false)] {
            send(host, WM_COMMAND, theme, 0);
            let flags = send(host, QUERY_STATE, 4, 0);
            assert_eq!(flags & 4 != 0, dark);
            assert_ne!(flags & 2, 0);
            assert_eq!(item_name(host, 0), "项目组");
        }
        send(host, WM_COMMAND, 112, 0);
        assert_eq!(list_count(host), 2);
        assert_eq!(guest(0), pinned);
        assert_eq!(guest(active_idx(host)), original);
        send(host, WM_COMMAND, 202, 0);
        assert_eq!(WaitForSingleObject(app.0.hProcess, 4000), WAIT_OBJECT_0);
        assert!(GetParent(wa).is_null() && GetParent(wb).is_null());
        drop((a, b));
    });
}
