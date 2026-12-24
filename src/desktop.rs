use super::*;
mod displays;
mod workers;
pub(super) use displays::{monitor_dpi, parking_origin};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io, path::PathBuf};
use windows_sys::Win32::{
    System::Registry::*,
    UI::{Controls::Dialogs::*, Shell::*},
};
pub(crate) use workers::{finish_workers, spawn_worker, stopping};

pub const TRAY: u32 = WM_APP + 1;
pub const OPEN: usize = 201;
pub const EXIT: usize = 202;
pub const AUTOSTART: usize = 203;
pub const SYSTEM: usize = 204;
pub const LIGHT: usize = 205;
pub const DARK: usize = 206;
pub const RESTORE_NORMAL: usize = 207;
pub const OPEN_UNREAD: usize = 208;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BadgeMode {
    #[default]
    Account,
    Initial,
    Local,
}

#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct AccountProfile {
    pub tone: Option<usize>,
    pub show_name: bool,
    pub mode: Option<BadgeMode>,
    pub avatar_path: Option<String>,
}

impl AccountProfile {
    pub fn resolved_mode(&self) -> BadgeMode {
        if let Some(m) = self.mode {
            return m;
        }
        if !self.show_name && self.avatar_path.is_some() {
            BadgeMode::Local
        } else if self.show_name {
            BadgeMode::Initial
        } else {
            BadgeMode::Account
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub wechat_compat: bool,
    pub background_badges: bool,
    pub theme: usize,
    pub collapsed: bool,
    pub window: Option<[i32; 4]>,
    pub maximized: bool,
    pub order: Vec<(String, String)>,
    pub notes: BTreeMap<String, String>,
    pub profiles: BTreeMap<String, AccountProfile>,
    pub auto_attach_authorized: Option<bool>,
    pub auto_check_update: bool,
    #[serde(skip)]
    write_blocked: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            wechat_compat: true,
            background_badges: true,
            theme: 0,
            collapsed: false,
            window: None,
            maximized: false,
            order: Vec::new(),
            notes: BTreeMap::new(),
            profiles: BTreeMap::new(),
            auto_attach_authorized: None,
            auto_check_update: false,
            write_blocked: false,
        }
    }
}

fn is_account_key(key: &str) -> bool {
    key.starts_with("wechat:account:")
}

fn live_process_key(key: &str, start_time: &impl Fn(u32) -> Option<u64>) -> bool {
    let Some((pid, timestamp)) = key.split_once('-') else {
        return false;
    };
    // Older releases appended the window handle to the process key.
    let timestamp = timestamp.split('-').next().unwrap_or_default();
    if timestamp.len() != 16 {
        return false;
    }
    matches!(
        (pid.parse::<u32>(), u64::from_str_radix(timestamp, 16)),
        (Ok(pid), Ok(start)) if pid != 0 && start_time(pid) == Some(start)
    )
}

fn file() -> io::Result<PathBuf> {
    Ok(std::env::current_exe()?.with_extension("json"))
}

impl Settings {
    pub fn low_interference(&self, kind: Kind) -> bool {
        self.wechat_compat && kind == Kind::WeChat
    }

    pub fn auto_attach_enabled(&self) -> bool {
        self.auto_attach_authorized != Some(false)
    }
    pub fn load() -> io::Result<Self> {
        match fs::read(file()?) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(err),
        }
    }
    pub fn unsaved_defaults() -> Self {
        Self {
            write_blocked: true,
            ..Self::default()
        }
    }
    pub fn save(&self) -> io::Result<()> {
        self.save_to(&file()?)
    }
    fn save_to(&self, path: &std::path::Path) -> io::Result<()> {
        if self.write_blocked {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "原配置未能加载，已暂停写入，请修复配置后重启。",
            ));
        }
        let temp = path.with_extension("json.tmp");
        let bytes = serde_json::to_vec_pretty(self)?;
        // 同目录临时文件先落盘；只重试短暂的共享/锁冲突，不覆盖损坏配置。
        let write = || -> io::Result<()> {
            use std::io::Write;
            let mut out = fs::File::create(&temp)?;
            out.write_all(&bytes)?;
            out.sync_all()?;
            drop(out);
            fs::rename(&temp, path)
        };
        let mut result = write();
        for delay in [10, 25, 50] {
            if !matches!(
                result.as_ref().err().and_then(io::Error::raw_os_error),
                Some(32 | 33)
            ) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(delay));
            result = write();
        }
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }
    pub fn set_note(&mut self, c: &client::Client, note: &str) {
        if let Some(account) = &c.account {
            if note.is_empty() {
                self.notes.remove(account);
            } else {
                self.notes.insert(account.clone(), note.to_string());
            }
        }
    }
    pub fn set_profile(&mut self, c: &client::Client, profile: AccountProfile) {
        let key = c.account.as_ref().unwrap_or(&c.key);
        self.profiles.insert(key.clone(), profile);
    }
    pub fn profile_for(&self, c: &client::Client) -> Option<AccountProfile> {
        let current = c.account.as_ref().unwrap_or(&c.key);
        self.profiles
            .get(current)
            .or_else(|| {
                if c.account.is_some() || c.ambiguous {
                    return None;
                }
                let prefix = format!("{}-0x", c.key);
                let mut matches = self.profiles.iter().filter(|(key, _)| {
                    key.strip_prefix(&prefix).is_some_and(|suffix| {
                        !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_hexdigit())
                    })
                });
                let (_, profile) = matches.next()?;
                matches.next().is_none().then_some(profile)
            })
            .cloned()
    }
    pub fn note_for(&self, c: &client::Client) -> Option<String> {
        if let Some(account) = &c.account {
            if let Some(note) = self.notes.get(account) {
                if !note.is_empty() {
                    return Some(note.clone());
                }
            }
            if let Some((_, note)) = self.order.iter().find(|(k, _)| k == account) {
                if !note.is_empty() {
                    return Some(note.clone());
                }
            }
            return None;
        }
        let prefix = format!("{}-", c.key);
        self.order
            .iter()
            .find(|(key, _)| key == &c.key || key.starts_with(&prefix))
            .map(|(_, note)| note.clone())
            .filter(|n| !n.is_empty())
    }
    pub fn remember(&mut self, clients: &[client::Client]) {
        self.remember_with(clients, |pid| {
            // Only query the image path and creation time of missing windows.
            unsafe { client::identity(Kind::WeChat, pid) }.map(|(_, start)| start)
        });
    }
    fn remember_with(
        &mut self,
        clients: &[client::Client],
        start_time: impl Fn(u32) -> Option<u64>,
    ) {
        if clients.is_empty() {
            return;
        }
        let mut next: Vec<(String, String)> =
            Vec::with_capacity(self.order.len().max(clients.len()));
        for c in clients {
            if c.ambiguous {
                continue;
            }
            let key = c.account.as_deref().unwrap_or(&c.key).to_string();
            if !self.profiles.contains_key(&key) {
                if let Some(profile) = self.profile_for(c) {
                    self.profiles.insert(key.clone(), profile);
                }
            }
            if let Some(account) = &c.account {
                if !c.note.is_empty() {
                    self.notes.insert(account.clone(), c.note.clone());
                }
            }
            if !next.iter().any(|(k, _)| k == &key) {
                next.push((key, c.note.clone()));
            }
        }
        // A detached WeChat window can disappear into its own tray without exiting.
        // Preserve live process keys before filling spare slots with legacy names.
        let missing = self.order.iter().take(64);
        for (key, note) in missing.clone().filter(|(k, _)| !is_account_key(k)) {
            if next.len() >= 64 {
                break;
            }
            if !next.iter().any(|(k, _)| k == key) && live_process_key(key, &start_time) {
                next.push((key.clone(), note.clone()));
            }
        }
        for (key, note) in missing {
            if next.len() >= 64 {
                break;
            }
            if is_account_key(key) && !next.iter().any(|(k, _)| k == key) {
                let kept = self.notes.get(key).cloned().unwrap_or_else(|| note.clone());
                next.push((key.clone(), kept));
            }
        }
        self.order = next;
        self.profiles
            .retain(|k, _| is_account_key(k) || self.order.iter().any(|(key, _)| key == k));
    }
    pub fn rank(&self, c: &client::Client) -> usize {
        if c.ambiguous {
            return usize::MAX;
        }
        if let Some(account) = &c.account {
            if let Some(pos) = self.order.iter().position(|(key, _)| key == account) {
                return pos;
            }
        }
        let prefix = format!("{}-", c.key);
        self.order
            .iter()
            .position(|(key, _)| key == &c.key || key.starts_with(&prefix))
            .unwrap_or(usize::MAX)
    }
    pub unsafe fn dark(&self) -> bool {
        match self.theme {
            DARK => true,
            LIGHT => false,
            _ => {
                let mut value = 1u32;
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
                    w!("AppsUseLightTheme"),
                    RRF_RT_REG_DWORD,
                    null_mut(),
                    (&mut value as *mut u32).cast(),
                    &mut 4,
                );
                value == 0
            }
        }
    }
}

unsafe fn string_value(root: HKEY, key: *const u16, name: *const u16) -> Option<String> {
    let mut buf = [0u16; 2048];
    let mut bytes = size_of_val(&buf) as u32;
    if RegGetValueW(
        root,
        key,
        name,
        RRF_RT_REG_SZ,
        null_mut(),
        buf.as_mut_ptr().cast(),
        &mut bytes,
    ) != 0
    {
        return None;
    }
    Some(String::from_utf16_lossy(
        &buf[..buf.iter().position(|&n| n == 0)?],
    ))
}
#[cfg(not(test))]
const RUN: *const u16 = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
#[cfg(test)]
const RUN: *const u16 = w!("Software\\WeDock.TestStartup");
const APP: *const u16 = w!("WeDock");
fn startup_command() -> io::Result<String> {
    Ok(format!(
        "\"{}\" --startup",
        std::env::current_exe()?.display()
    ))
}
pub unsafe fn autostart() -> bool {
    string_value(HKEY_CURRENT_USER, RUN, APP).is_some_and(|v| Some(v) == startup_command().ok())
}

// Only replace our own command pointing to a missing local portable install.
// Never treat an inaccessible path, unplugged network share or arbitrary Run command as stale.
fn stale_startup(command: &str) -> bool {
    let Some(name) = command
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix("\" --startup"))
    else {
        return false;
    };
    let path = std::path::Path::new(name);
    path.is_absolute()
        && !name.starts_with("\\\\")
        && !name.contains('"')
        && path
            .file_name()
            .is_some_and(|s| s.eq_ignore_ascii_case("WeDock.exe"))
        && matches!(path.try_exists(), Ok(false))
}

pub unsafe fn toggle_startup() -> io::Result<()> {
    let command = startup_command()?;
    let result = match string_value(HKEY_CURRENT_USER, RUN, APP) {
        Some(s) if s == command => RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, APP),
        Some(s) if !stale_startup(&s) => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "已有其他路径的同名启动项，请先在原程序关闭自启。",
            ))
        }
        _ => {
            let data = wide(&command);
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN,
                APP,
                REG_SZ,
                data.as_ptr().cast(),
                (data.len() * 2) as u32,
            )
        }
    };
    if result != 0 {
        return Err(io::Error::from_raw_os_error(result as i32));
    }
    Ok(())
}

#[test]
fn startup_round_trip() {
    unsafe {
        let mut scratch = null_mut();
        let mut disposition = 0;
        assert_eq!(
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                RUN,
                0,
                null(),
                REG_OPTION_VOLATILE,
                KEY_ALL_ACCESS,
                null(),
                &mut scratch,
                &mut disposition
            ),
            0
        );
        RegCloseKey(scratch);
        assert_eq!(
            disposition, REG_CREATED_NEW_KEY,
            "Refusing to touch an existing key"
        );
        assert!(!autostart());
        toggle_startup().unwrap();
        assert!(autostart());
        assert!(string_value(HKEY_CURRENT_USER, RUN, APP)
            .unwrap()
            .ends_with("\" --startup"));
        toggle_startup().unwrap();
        assert!(!autostart());
        let write = |command: &str| {
            let data = wide(command);
            assert_eq!(
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    RUN,
                    APP,
                    REG_SZ,
                    data.as_ptr().cast(),
                    (data.len() * 2) as u32
                ),
                0
            );
        };
        write("other-program.exe");
        assert_eq!(
            toggle_startup().unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        let stale =
            std::env::temp_dir().join(format!("wedock-deleted-{}/WeDock.exe", std::process::id()));
        assert!(!stale.exists());
        write(&format!("\"{}\" --startup", stale.display()));
        let updated = toggle_startup().is_ok() && autostart();
        assert_eq!(RegDeleteKeyW(HKEY_CURRENT_USER, RUN), 0);
        assert!(
            updated,
            "missing previous portable install prevented autostart"
        );
    }
}

unsafe fn installed_path() -> Option<PathBuf> {
    [
        (HKEY_CURRENT_USER, "Software"),
        (HKEY_LOCAL_MACHINE, "Software"),
        (HKEY_LOCAL_MACHINE, "Software\\WOW6432Node"),
    ]
    .into_iter()
    .find_map(|(root, base)| {
        ["Weixin", "WeChat"].into_iter().find_map(|name| {
            let key = wide(&format!("{base}\\Tencent\\{name}"));
            let dir = string_value(root, key.as_ptr(), w!("InstallPath"))?;
            let path = PathBuf::from(dir.trim_matches('"')).join(format!("{name}.exe"));
            (path.is_absolute() && path.is_file()).then_some(path)
        })
    })
}

fn dialog_failure(code: u32) -> io::Result<bool> {
    if code == 0 {
        return Ok(false);
    }
    Err(io::Error::other(format!(
        "无法选择微信主程序（错误 {code:#x}）"
    )))
}

pub unsafe fn launch(host: HWND, kind: Kind) -> io::Result<bool> {
    let mut path = installed_path();
    if path.is_none() {
        let mut buf = [0u16; 1024];
        let filter = wide("微信主程序\0Weixin.exe;WeChat.exe\0");
        let title = wide(&format!("选择{}安装目录中的主程序", kind.label()));
        let mut ofn = OPENFILENAMEW {
            lStructSize: size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: host,
            lpstrFilter: filter.as_ptr(),
            lpstrFile: buf.as_mut_ptr(),
            nMaxFile: buf.len() as u32,
            lpstrTitle: title.as_ptr(),
            Flags: OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR,
            ..Default::default()
        };
        if GetOpenFileNameW(&mut ofn) == 0 {
            return dialog_failure(CommDlgExtendedError());
        }
        let len = buf.iter().position(|&x| x == 0).unwrap_or(buf.len());
        path = Some(PathBuf::from(String::from_utf16_lossy(&buf[..len])));
    }
    let path = path.unwrap();
    if !path.is_absolute() || !kind.matches_path(&path) {
        return Err(io::Error::other("请选择 Weixin.exe 或 WeChat.exe"));
    }
    std::process::Command::new(&path)
        .current_dir(path.parent().unwrap())
        .spawn()?;
    Ok(true)
}

pub unsafe fn tray(host: HWND, op: u32, unread_windows: usize, icon: HICON) -> bool {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as _,
        hWnd: host,
        uID: 1,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: TRAY,
        hIcon: icon,
        ..Default::default()
    };
    let tip = if unread_windows == 0 {
        "WeDock".to_string()
    } else {
        format!("WeDock · {unread_windows} 个窗口有未读消息")
    };
    for (slot, c) in data.szTip.iter_mut().zip(tip.encode_utf16()) {
        *slot = c;
    }
    Shell_NotifyIconW(op, &data) != 0
}

// 隔离桌面通常没有 Explorer。在交互桌面仅使用本测试的隐藏窗口验证托盘 API。
#[test]
fn tray_lifecycle() {
    unsafe {
        if FindWindowW(w!("Shell_TrayWnd"), null()).is_null() {
            eprintln!("No Explorer taskbar on this desktop; skipping shell-only tray check.");
            return;
        }
        let w = CreateWindowExW(
            0,
            w!("STATIC"),
            null(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        assert!(!w.is_null());
        let mut pulse = notify::Pulse::new();
        let base = pulse.icon();
        let added = tray(w, NIM_ADD, 0, base);
        pulse.sync(w, true);
        let blank = pulse.icon();
        let changed = added && tray(w, NIM_MODIFY, 2, blank);
        pulse.tick();
        let normal = pulse.icon();
        pulse.sync(w, false);
        let removed = added && tray(w, NIM_DELETE, 0, base);
        DestroyWindow(w);
        assert!(!blank.is_null() && base != blank);
        assert_eq!(normal, base);
        assert!(
            added && changed && removed,
            "interactive Windows taskbar required"
        );
    }
}

pub unsafe fn menu(host: HWND, theme: usize, dark: bool, unread_total: u32, anchor: Option<RECT>) {
    let mut rows = Vec::new();
    if anchor.is_none() {
        rows.push(ui::PopoverRow::Action {
            id: RESTORE_NORMAL,
            label: "恢复窗口",
            icon: ui::PopoverIcon::Restore,
            checked: false,
            toggle: None,
            danger: false,
        });
        if unread_total > 0 {
            // Popover rows borrow static strings. Reuse a bounded table, not leaked labels.
            static LABELS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
            let label = if unread_total > 99 {
                "查看未读 (99+)"
            } else {
                &LABELS.get_or_init(|| (0..=99).map(|n| format!("查看未读 ({n})")).collect())
                    [unread_total as usize]
            };
            rows.push(ui::PopoverRow::Action {
                id: OPEN_UNREAD,
                label,
                icon: ui::PopoverIcon::Unread,
                checked: false,
                toggle: None,
                danger: false,
            });
        }
        rows.push(ui::PopoverRow::Divider);
    }
    rows.push(ui::PopoverRow::Header("颜色模式"));
    for (id, label, icon, checked) in [
        (
            SYSTEM,
            "跟随系统",
            ui::PopoverIcon::ThemeSystem,
            !matches!(theme, LIGHT | DARK),
        ),
        (LIGHT, "浅色", ui::PopoverIcon::ThemeLight, theme == LIGHT),
        (DARK, "深色", ui::PopoverIcon::ThemeDark, theme == DARK),
    ] {
        rows.push(ui::PopoverRow::Action {
            id,
            label,
            icon,
            checked,
            toggle: None,
            danger: false,
        });
    }
    rows.push(ui::PopoverRow::Divider);
    rows.push(ui::PopoverRow::Action {
        id: AUTOSTART,
        label: "开机自动启动",
        icon: ui::PopoverIcon::None,
        checked: false,
        toggle: Some(autostart()),
        danger: false,
    });
    rows.push(ui::PopoverRow::Divider);
    rows.push(ui::PopoverRow::Action {
        id: EXIT,
        label: "退出并恢复所有窗口",
        icon: ui::PopoverIcon::Exit,
        checked: false,
        toggle: None,
        danger: true,
    });
    if let Some(choice) = ui::show_popover(host, dark, "设置", rows, anchor) {
        PostMessageW(host, WM_COMMAND, choice, 0);
    }
}

pub unsafe fn title_style(w: HWND, dark: bool) {
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
    let v = dark as i32;
    DwmSetWindowAttribute(w, 20, (&v as *const i32).cast(), 4);
    let corner = 2i32; // DWMWCP_ROUND
    DwmSetWindowAttribute(w, 33, (&corner as *const i32).cast(), 4);
    // DWMWA_COLOR_NONE (0xFFFFFFFE)：关闭系统默认 1px 外边框，彻底杜绝深色模式白边。
    let border = 0xFFFF_FFFEu32;
    DwmSetWindowAttribute(w, 34, (&border as *const u32).cast(), 4);
}

pub unsafe fn pick_avatar_file(owner: HWND) -> Option<String> {
    let mut buf = [0u16; 1024];
    let filter = wide("图片文件 (*.png;*.jpg;*.jpeg;*.bmp;*.gif)\0*.png;*.jpg;*.jpeg;*.bmp;*.gif\0所有文件 (*.*)\0*.*\0");
    let title = wide("选择本地账号头像");
    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: filter.as_ptr(),
        lpstrFile: buf.as_mut_ptr(),
        nMaxFile: buf.len() as u32,
        lpstrTitle: title.as_ptr(),
        Flags: OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    if GetOpenFileNameW(&mut ofn) == 0 {
        return None;
    }
    let len = buf.iter().position(|&x| x == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

pub unsafe fn rename(
    host: HWND,
    value: &str,
    tone: usize,
    mode: BadgeMode,
    has_account_avatar: bool,
    avatar_path: Option<&str>,
    dark: bool,
) -> Option<ui::EditResult> {
    ui::show_edit_account(
        host,
        value,
        tone,
        mode,
        has_account_avatar,
        avatar_path,
        dark,
    )
}

#[test]
fn account_notes_persist_across_offline_and_restart() {
    let make = |kind, key: &str, account: Option<&str>, note: &str| client::Client {
        id: client::next_client_id(),
        generation: client::next_generation(),
        kind,
        hwnd: null_mut(),
        pid: 1,
        start_time: 1,
        key: key.into(),
        account: account.map(str::to_string),
        edited: false,
        ambiguous: false,
        account_probes: 0,
        number: 1,
        note: note.into(),
        tone: None,
        badge_mode: BadgeMode::Account,
        avatar_path: None,
        account_avatar: None,
        avatar_probe_at: None,
        focus: null_mut(),
        badge_count: 0,
        tab_health: Default::default(),
        count: 0,
        pending: None,
        failed: None,
        embedded: None,
    };
    let mut s = Settings::default();
    let wx = make(
        client::Kind::WeChat,
        "100-aaa",
        Some("wechat:account:Alice"),
        "小绿",
    );
    let wx2 = make(
        client::Kind::WeChat,
        "200-bbb-0x1",
        Some("wechat:account:Bob"),
        "工作号",
    );
    s.set_note(&wx, &wx.note);
    s.set_note(&wx2, &wx2.note);
    s.remember(&[wx, wx2]);

    // 第二个微信离线后，仅对在线微信调用 remember 也不能丢失离线账号的备注与顺序。
    let wx_online = make(
        client::Kind::WeChat,
        "100-aaa",
        Some("wechat:account:Alice"),
        "小绿",
    );
    s.remember(&[wx_online]);
    assert_eq!(
        s.notes.get("wechat:account:Bob").map(String::as_str),
        Some("工作号")
    );
    assert!(s.order.iter().any(|(k, _)| k == "wechat:account:Bob"));

    // 使用新 PID 与 HWND 重登后，账号键应能恢复各自的备注和排序。
    let wx2_relogged = make(
        client::Kind::WeChat,
        "999-zzz-0x99",
        Some("wechat:account:Bob"),
        "",
    );
    let wx_relogged = make(
        client::Kind::WeChat,
        "888-yyy",
        Some("wechat:account:Alice"),
        "",
    );
    assert_eq!(s.note_for(&wx2_relogged).as_deref(), Some("工作号"));
    assert_eq!(s.note_for(&wx_relogged).as_deref(), Some("小绿"));
    assert!(s.rank(&wx_relogged) < s.rank(&wx2_relogged));

    // 用户主动清空备注后移除该账号的持久化记忆。
    s.set_note(&wx2_relogged, "");
    s.remember(&[wx_relogged, wx2_relogged]);
    let wx2_again = make(
        client::Kind::WeChat,
        "777-xxx-0x77",
        Some("wechat:account:Bob"),
        "",
    );
    assert_eq!(s.note_for(&wx2_again), None);
}

#[test]
fn legacy_settings_json_preserves_long_notes_and_falls_back_unknown_theme() {
    let raw = r#"{
        "theme": 999,
        "collapsed": true,
        "window": [100, 80, 1260, 850],
        "maximized": false,
        "order": [["wechat:account:Legacy", "这是一个超过十六个字符的旧版超长备注名称"]],
        "notes": {"wechat:account:Legacy": "这是一个超过十六个字符的旧版超长备注名称"}
    }"#;
    let parsed: Settings = serde_json::from_str(raw).unwrap();
    assert!(parsed.collapsed);
    assert!(!parsed.auto_check_update);
    assert!(!Settings::default().auto_check_update);
    let enabled: Settings = serde_json::from_str(r#"{"auto_check_update": true}"#).unwrap();
    assert!(enabled.auto_check_update);
    assert_eq!(parsed.window, Some([100, 80, 1260, 850]));
    assert!(!matches!(parsed.theme, LIGHT | DARK));
    assert_eq!(
        parsed
            .notes
            .get("wechat:account:Legacy")
            .map(String::as_str),
        Some("这是一个超过十六个字符的旧版超长备注名称")
    );
    let disabled: Settings = serde_json::from_str(r#"{"auto_check_update": false}"#).unwrap();
    assert!(!disabled.auto_check_update);
}

#[test]
fn compatibility_and_account_avatar_default_on() {
    let compat: Settings = serde_json::from_str("{}").unwrap();
    assert!(compat.background_badges);
    let strict: Settings = serde_json::from_str(r#"{"background_badges":false}"#).unwrap();
    assert!(!strict.background_badges && strict.wechat_compat);
    assert!(compat.low_interference(Kind::WeChat));
    assert!(Settings::default().low_interference(Kind::WeChat));
    let disabled: Settings = serde_json::from_str(r#"{"wechat_compat":false}"#).unwrap();
    assert!(!disabled.low_interference(Kind::WeChat));
    assert_eq!(BadgeMode::default(), BadgeMode::Account);
    assert_eq!(
        AccountProfile::default().resolved_mode(),
        BadgeMode::Account
    );
    assert!(is_account_key("wechat:account:Alice"));
    assert!(!is_account_key("other:account:Alice"));
}

#[test]
fn auto_attach_enabled_defaults_true_and_respects_explicit_false() {
    let mut s = Settings::default();
    assert_eq!(s.auto_attach_authorized, None);
    assert!(s.auto_attach_enabled());

    s.auto_attach_authorized = Some(true);
    assert!(s.auto_attach_enabled());

    s.auto_attach_authorized = Some(false);
    assert!(!s.auto_attach_enabled());

    let legacy: Settings = serde_json::from_str(r#"{"theme": 206}"#).unwrap();
    assert_eq!(legacy.auto_attach_authorized, None);
    assert!(legacy.auto_attach_enabled());

    let enabled: Settings = serde_json::from_str(r#"{"auto_attach_authorized": true}"#).unwrap();
    assert!(enabled.auto_attach_enabled());

    let disabled: Settings = serde_json::from_str(r#"{"auto_attach_authorized": false}"#).unwrap();
    assert!(!disabled.auto_attach_enabled());
}

#[cfg(test)]
mod recovery_tests;
