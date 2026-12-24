#![windows_subsystem = "windows"]

use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::size_of;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{LibraryLoader::GetModuleHandleW, SystemInformation::GetTickCount64},
        UI::{
            Accessibility::*,
            Controls::WM_MOUSELEAVE,
            HiDpi::*,
            Input::KeyboardAndMouse::*,
            Shell::{NIM_ADD, NIM_DELETE, NIM_MODIFY},
            WindowsAndMessaging::*,
        },
    },
};

mod badge;
mod client;
mod desktop;
mod dialogs;
#[cfg(test)]
mod host_tests;
mod identity;
mod notify;
mod ui;
mod updater;
mod wechat_close;
mod wechat_escape;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

use client::{Client, Kind};
use desktop::Settings;

const CLASS: *const u16 = w!("WeDock.Host");
const CLIENT_EVENT: u32 = WM_APP + 5;
const RESIZE: u32 = WM_APP + 6;
const MODAL_TRIGGER: u32 = WM_APP + 13;
const SCAN_TIMER: usize = 1;
const BADGE_TIMER: usize = 2;
const UNREAD_TIMER: usize = 4;
const UNREAD_HINT_TIMER: usize = 15;
const UNREAD_IDLE_MS: u32 = 640;
const UNREAD_BURST_MS: u32 = 150;
const HINT_COALESCE_MS: u32 = 32;
const FIT_TIMER: usize = 6;
const TOAST_TIMER: usize = 8;
const ANIM_TIMER: usize = 9;
const CLIENT_DRAG_TIMER: usize = 10;
const PARK_TIMER: usize = 11;
const DBLCLK_MAX_TIMER: usize = 12;
const UPDATE_DELAY_TIMER: usize = 13;
const UPDATE_PERIOD_TIMER: usize = 14;
const UPDATE_DELAY_MS: u32 = 30_000;
const UPDATE_PERIOD_MS: u32 = 6 * 60 * 60 * 1000;
const FIT_RETRY_MS: u32 = 120;
const FIT_MAX_RETRIES: u8 = 10;
const SWITCH_QUIET_MS: u64 = 750;
static SHELL_MSG: AtomicU32 = AtomicU32::new(0);

fn next_fit_retry(current: u8, max: u8, need_retry: bool) -> Option<u8> {
    if !need_retry || current >= max {
        None
    } else {
        Some(current + 1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeferredWork {
    SyncOnly,
    Switch { activate: bool },
}

#[derive(Clone, Copy, Default)]
struct SyncOutcome {
    restored: bool,
    deferred: bool,
}

fn profile_retry(attempts: u8) -> Duration {
    Duration::from_secs(2 << attempts.min(4))
}

fn tray_requests_foreground(message: u32) -> bool {
    matches!(
        message,
        WM_LBUTTONUP | WM_RBUTTONUP | WM_CONTEXTMENU | WM_LBUTTONDBLCLK
    )
}

fn profile_due(c: &Client, now: Instant, allow_screen: bool) -> bool {
    allow_screen
        && c.badge_mode == desktop::BadgeMode::Account
        && c.avatar_probe_at
            .map_or(c.account_avatar.is_none(), |at| now >= at)
}

// Screen pixels can still belong to the old pane just after a Z-order change.
fn portrait_visible(
    independent: bool,
    active: bool,
    quiet_until: Option<Instant>,
    now: Instant,
) -> bool {
    independent || (active && quiet_until.is_none_or(|until| now >= until))
}

unsafe fn primary_mouse_down() -> bool {
    let btn = if GetSystemMetrics(SM_SWAPBUTTON) != 0 {
        VK_RBUTTON
    } else {
        VK_LBUTTON
    };
    GetAsyncKeyState(btn as i32) < 0
}

struct ClientDrag {
    hwnd: HWND,
    start_cursor: POINT,
    start_host: POINT,
    last_host: POINT,
}

enum PendingModal {
    TrayMenu,
    ConfirmStartup,
    SettingsDialog,
    ManageDialog,
    AddDialog,
    ShortcutsDialog,
    RenameAccount(u64),
    AccountMenu(u64, Option<RECT>),
}

enum UpdateState {
    Idle,
    Checking {
        manual: bool,
        had_available: bool,
    },
    UpToDate,
    Available(updater::ReleaseInfo),
    Downloading {
        info: updater::ReleaseInfo,
        downloaded: u64,
        total: u64,
    },
    Applying(updater::ReleaseInfo),
    Error {
        message: String,
        release_url: String,
        retry_info: Option<updater::ReleaseInfo>,
    },
}

struct Render {
    canvas: ui::Canvas,
    view: ui::HostView,
    layout: ui::Layout,
    pane_brush_light: HBRUSH,
    pane_brush_dark: HBRUSH,
    active_idx: isize,
    focused_vis: isize,
    total_clients: usize,
    vis_hwnds: Vec<usize>,
    toast_active: bool,
    pulse_bits: isize,
}

impl Render {
    unsafe fn new(dark: bool, collapsed: bool, canvas: ui::Canvas) -> Self {
        let view = ui::HostView {
            dark,
            collapsed,
            ..Default::default()
        };
        Self {
            canvas,
            view,
            layout: ui::Layout::default(),
            pane_brush_light: CreateSolidBrush(ui::colorref(0xF0F4FB)),
            pane_brush_dark: CreateSolidBrush(ui::colorref(0x141414)),
            active_idx: -1,
            focused_vis: -1,
            total_clients: 0,
            vis_hwnds: Vec::new(),
            toast_active: false,
            pulse_bits: 0,
        }
    }
}

impl Drop for Render {
    fn drop(&mut self) {
        unsafe {
            if !self.pane_brush_light.is_null() {
                DeleteObject(self.pane_brush_light as _);
            }
            if !self.pane_brush_dark.is_null() {
                DeleteObject(self.pane_brush_dark as _);
            }
        }
    }
}

struct App {
    host: HWND,
    clients: Vec<Client>,
    active_id: Option<u64>,
    focused_id: Option<u64>,
    only_unread: bool,
    scroll_y: f32,
    hover: ui::Hit,
    pressed: ui::Hit,
    focus: ui::Hit,
    keyboard_focus: bool,
    drag_start: Option<(u64, POINT, usize)>,
    drag_active: Option<(u64, usize)>,
    toast: Option<(String, Instant)>,
    toast_win: ui::ToastWindow,
    hover_card: ui::HoverCard,
    tile_scales: HashMap<u64, f32>,
    text_alpha: f32,
    anim_last: Instant,
    anim_running: bool,
    pending_modal: Option<PendingModal>,
    modal_open: bool,
    settings: Settings,
    dark: bool,
    tray: bool,
    pulse: notify::Pulse,
    taskbar_badge: notify::TaskbarBadge,
    native_click: notify::NativeClick,
    tray_targets: notify::TrayTargets,
    startup: bool,
    startup_auto_attach: bool,
    shell: u32,
    taskbar: u32,
    taskbar_btn: u32,
    sampler: badge::Sampler,
    unread_hints: Vec<u64>,
    unread_burst_until: Option<Instant>,
    last_unread_hint: Option<Instant>,
    client_hooks: client::EventHooks,
    next_tray_retry: Instant,
    account_tx: std::sync::mpsc::SyncSender<client::UiaRequest>,
    account_rx: std::sync::mpsc::Receiver<client::AccountResult>,
    control_guard: Option<Instant>,
    client_drag: Option<ClientDrag>,
    last_pane_click: Option<(HWND, POINT, u64)>,
    last_pane_input: Option<Instant>,
    switch_quiet_until: Option<Instant>,
    fit_retries: u8,
    deferred_work: Option<DeferredWork>,
    resizing: bool,
    pending_reattach: Vec<updater::ReattachTarget>,
    update_tx: std::sync::mpsc::Sender<updater::WorkerEvent>,
    update_rx: std::sync::mpsc::Receiver<updater::WorkerEvent>,
    update_state: UpdateState,
    update_etag: Option<String>,
    last_available: Option<updater::ReleaseInfo>,
    download_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    pending_apply: Option<(updater::ReleaseInfo, std::path::PathBuf)>,
    updating: bool,
}

thread_local! {
    // Win32 可在 ShowWindow / SetParent 内重入：绘制状态独立存放，永不因业务逻辑重入丢帧。
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static RENDER: RefCell<Option<Render>> = const { RefCell::new(None) };
    static ACTIVE_DLG: std::cell::Cell<HWND> = const { std::cell::Cell::new(null_mut()) };
}

unsafe fn alert(w: HWND, s: &str) {
    MessageBoxW(w, wide(s).as_ptr(), w!("WeDock"), MB_ICONWARNING);
}

fn advance_tile(cur: f32, target: f32, dt: f32) -> f32 {
    // Integrate elapsed time, not timer ticks: Windows may coalesce WM_TIMER.
    let next = target + (cur - target) * (-dt / 0.035).exp();
    if (next - target).abs() <= 0.002 {
        target
    } else {
        next
    }
}

impl App {
    unsafe fn new(
        host: HWND,
        canvas: ui::Canvas,
        settings: Settings,
        startup_args: updater::StartupArgs,
    ) -> Self {
        let dark = settings.dark();
        client::set_pane_theme(dark);
        let collapsed = settings.collapsed;
        RENDER.with(|cell| *cell.borrow_mut() = Some(Render::new(dark, collapsed, canvas)));
        desktop::title_style(host, dark);
        RegisterShellHookWindow(host);
        let pulse = notify::Pulse::new();
        let taskbar_badge = notify::TaskbarBadge::new();
        let sampler = badge::worker(
            host,
            if settings.wechat_compat {
                badge::Source::Navigation
            } else {
                badge::Source::WindowPrint
            },
        );
        let (account_tx, account_rx) = client::account_worker(host);
        let (update_tx, update_rx) = std::sync::mpsc::channel();
        let tray_targets = notify::TrayTargets::start(host);
        let tray = desktop::tray(host, NIM_ADD, 0, pulse.icon());
        let hidden_startup = startup_args.startup && tray && startup_args.updated_from.is_none();
        let startup_auto_attach = hidden_startup && settings.auto_attach_enabled();
        Self {
            host,
            clients: vec![],
            active_id: None,
            focused_id: None,
            only_unread: false,
            scroll_y: 0.0,
            hover: ui::Hit::None,
            pressed: ui::Hit::None,
            focus: ui::Hit::Fold,
            keyboard_focus: false,
            drag_start: None,
            drag_active: None,
            toast: None,
            toast_win: ui::ToastWindow::new(),
            hover_card: ui::HoverCard::new(),
            tile_scales: HashMap::new(),
            text_alpha: 1.0,
            anim_last: Instant::now(),
            anim_running: false,
            pending_modal: None,
            modal_open: false,
            settings,
            dark,
            tray,
            pulse,
            taskbar_badge,
            native_click: notify::NativeClick::default(),
            tray_targets,
            startup: startup_args.startup,
            startup_auto_attach,
            shell: {
                let s = RegisterWindowMessageW(w!("SHELLHOOK"));
                SHELL_MSG.store(s, Ordering::Relaxed);
                s
            },
            taskbar: RegisterWindowMessageW(w!("TaskbarCreated")),
            taskbar_btn: RegisterWindowMessageW(w!("TaskbarButtonCreated")),
            sampler,
            unread_hints: Vec::new(),
            unread_burst_until: None,
            last_unread_hint: None,
            client_hooks: client::EventHooks::default(),
            next_tray_retry: Instant::now() + Duration::from_secs(5),
            account_tx,
            account_rx,
            control_guard: None,
            client_drag: None,
            last_pane_click: None,
            last_pane_input: None,
            switch_quiet_until: None,
            fit_retries: 0,
            deferred_work: None,
            resizing: false,
            pending_reattach: startup_args.reattach,
            update_tx,
            update_rx,
            update_state: UpdateState::Idle,
            update_etag: None,
            last_available: None,
            download_cancel: None,
            pending_apply: None,
            updating: false,
        }
    }

    fn has_available_update(&self) -> bool {
        match &self.update_state {
            UpdateState::Available(_)
            | UpdateState::Downloading { .. }
            | UpdateState::Applying(_) => true,
            UpdateState::Checking { had_available, .. } => *had_available,
            UpdateState::Error { retry_info, .. } => retry_info.is_some(),
            UpdateState::Idle | UpdateState::UpToDate => false,
        }
    }

    fn update_view(&self) -> updater::UpdateView {
        match &self.update_state {
            UpdateState::Idle => updater::UpdateView::Idle,
            UpdateState::Checking { manual: true, .. } => updater::UpdateView::Checking,
            UpdateState::Checking { manual: false, .. } => {
                if let Some(info) = &self.last_available {
                    updater::UpdateView::Available {
                        version: info.version.clone(),
                        html_url: info.html_url.clone(),
                    }
                } else {
                    updater::UpdateView::Idle
                }
            }
            UpdateState::UpToDate => updater::UpdateView::UpToDate,
            UpdateState::Available(info) => updater::UpdateView::Available {
                version: info.version.clone(),
                html_url: info.html_url.clone(),
            },
            UpdateState::Downloading {
                info,
                downloaded,
                total,
            } => updater::UpdateView::Downloading {
                version: info.version.clone(),
                downloaded: *downloaded,
                total: *total,
            },
            UpdateState::Applying(info) => updater::UpdateView::Applying {
                version: info.version.clone(),
            },
            UpdateState::Error {
                message,
                release_url,
                retry_info,
            } => updater::UpdateView::Error {
                message: message.clone(),
                release_url: release_url.clone(),
                can_retry_download: retry_info.is_some(),
            },
        }
    }

    unsafe fn settings_snap(&self, status: Option<String>) -> dialogs::SettingsSnap {
        dialogs::SettingsSnap {
            theme: self.settings.theme,
            dark: self.dark,
            collapsed: self.settings.collapsed,
            autostart: desktop::autostart(),
            auto_attach: self.settings.auto_attach_enabled(),
            auto_check_update: self.settings.auto_check_update,
            current_version: updater::CURRENT_VERSION.to_owned(),
            update: self.update_view(),
            status,
        }
    }

    unsafe fn sync_update_timers(&self, initial: bool) {
        if self.settings.auto_check_update {
            if initial {
                SetTimer(self.host, UPDATE_DELAY_TIMER, UPDATE_DELAY_MS, None);
            }
            SetTimer(self.host, UPDATE_PERIOD_TIMER, UPDATE_PERIOD_MS, None);
        } else {
            KillTimer(self.host, UPDATE_DELAY_TIMER);
            KillTimer(self.host, UPDATE_PERIOD_TIMER);
        }
    }

    unsafe fn start_update_check(&mut self, manual: bool) {
        if self.updating
            || matches!(
                self.update_state,
                UpdateState::Checking { .. }
                    | UpdateState::Downloading { .. }
                    | UpdateState::Applying(_)
            )
        {
            return;
        }
        let had_available = self.last_available.is_some();
        self.update_state = UpdateState::Checking {
            manual,
            had_available,
        };
        updater::spawn_check(
            self.host,
            self.update_tx.clone(),
            updater::DEFAULT_RELEASE_PAGE.to_owned(),
            self.update_etag.clone(),
            manual,
        );
        if manual {
            self.redraw_host();
        }
    }

    unsafe fn start_update_download(&mut self) {
        if self.updating
            || matches!(
                self.update_state,
                UpdateState::Downloading { .. } | UpdateState::Applying(_)
            )
        {
            return;
        }
        let target = match &self.update_state {
            UpdateState::Available(info) => Some(info.clone()),
            UpdateState::Error {
                retry_info: Some(info),
                ..
            } => Some(info.clone()),
            _ => self.last_available.clone(),
        };
        let Some(info) = target else {
            return;
        };
        if let Err(e) = updater::required_digest(&info) {
            self.update_state = UpdateState::Error {
                message: e.to_string(),
                release_url: info.html_url,
                retry_info: None,
            };
            self.redraw_host();
            return;
        }
        let Some(exe_dir) = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(std::path::Path::to_path_buf))
        else {
            self.update_state = UpdateState::Error {
                message: "无法定位当前程序目录".into(),
                release_url: info.html_url,
                retry_info: None,
            };
            return;
        };
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.download_cancel = Some(cancel.clone());
        self.update_state = UpdateState::Downloading {
            total: info.asset_size,
            downloaded: 0,
            info: info.clone(),
        };
        updater::spawn_download(self.host, self.update_tx.clone(), info, exe_dir, cancel);
        self.redraw_host();
    }

    fn cancel_update_download(&mut self) {
        if let Some(flag) = &self.download_cancel {
            flag.store(true, Ordering::Relaxed);
        }
    }

    fn current_release_url(&self) -> String {
        match &self.update_state {
            UpdateState::Available(info)
            | UpdateState::Downloading { info, .. }
            | UpdateState::Applying(info) => info.html_url.clone(),
            UpdateState::Error { release_url, .. } => release_url.clone(),
            _ => self.last_available.as_ref().map_or_else(
                || updater::DEFAULT_RELEASE_PAGE.to_owned(),
                |i| i.html_url.clone(),
            ),
        }
    }

    unsafe fn handle_update_events(&mut self) {
        let mut changed = false;
        while let Ok(ev) = self.update_rx.try_recv() {
            changed = true;
            match ev {
                updater::WorkerEvent::CheckDone { manual, result } => match result {
                    Ok(updater::CheckOutcome::UpdateAvailable { info, etag }) => {
                        if etag.is_some() {
                            self.update_etag = etag;
                        }
                        self.last_available = Some(info.clone());
                        self.update_state = UpdateState::Available(info);
                    }
                    Ok(updater::CheckOutcome::UpToDate { etag, .. }) => {
                        if etag.is_some() {
                            self.update_etag = etag;
                        }
                        self.last_available = None;
                        self.update_state = if manual {
                            UpdateState::UpToDate
                        } else {
                            UpdateState::Idle
                        };
                    }
                    Ok(updater::CheckOutcome::NotModified) => {
                        self.update_state = if let Some(info) = self.last_available.clone() {
                            UpdateState::Available(info)
                        } else if manual {
                            UpdateState::UpToDate
                        } else {
                            UpdateState::Idle
                        };
                    }
                    Err(e) => {
                        if manual {
                            self.update_state = UpdateState::Error {
                                message: e.to_string(),
                                release_url: updater::DEFAULT_RELEASE_PAGE.to_owned(),
                                retry_info: None,
                            };
                        } else {
                            // 定时静默检查失败时静默忽略，保留先前已知状态。
                            self.update_state = if let Some(info) = self.last_available.clone() {
                                UpdateState::Available(info)
                            } else {
                                UpdateState::Idle
                            };
                        }
                    }
                },
                updater::WorkerEvent::DownloadProgress { downloaded, total } => {
                    if let UpdateState::Downloading {
                        downloaded: d,
                        total: t,
                        ..
                    } = &mut self.update_state
                    {
                        *d = downloaded;
                        if total > 0 {
                            *t = total;
                        }
                    }
                }
                updater::WorkerEvent::DownloadDone { info, result } => {
                    self.download_cancel = None;
                    match result {
                        Ok(staged_path) => {
                            if !self.updating {
                                self.update_state = UpdateState::Applying(info.clone());
                                self.pending_apply = Some((info, staged_path));
                            }
                        }
                        Err(updater::UpdateError::Cancelled) => {
                            self.update_state = UpdateState::Available(info);
                        }
                        Err(e) => {
                            let retry_info = (!matches!(e, updater::UpdateError::ReadOnlyDir(_)))
                                .then_some(info.clone());
                            self.update_state = UpdateState::Error {
                                message: e.to_string(),
                                release_url: info.html_url,
                                retry_info,
                            };
                        }
                    }
                }
            }
        }
        if !changed {
            return;
        }
        self.redraw_host();
        let dlg = ACTIVE_DLG.get();
        if !dlg.is_null() && IsWindow(dlg) != 0 {
            PostMessageW(dlg, ui::DIALOG_REFRESH, 0, 0);
        }
        if self.pending_apply.is_some() && !self.modal_open {
            self.apply_staged_update();
        }
    }

    unsafe fn restore_after_failed_update(&mut self, targets: &[updater::ReattachTarget]) {
        self.updating = false;
        for c in &mut self.clients {
            if c.embedded.is_none()
                && c.valid()
                && targets
                    .iter()
                    .any(|t| t.matches(c.hwnd as usize, c.pid, c.start_time))
                && c.attach(self.host).is_ok()
            {
                identity::recheck(c, Instant::now());
            }
        }
        self.refresh_list();
        self.layout();
    }

    unsafe fn apply_staged_update(&mut self) {
        if self.updating {
            return;
        }
        let Some((info, staged_path)) = self.pending_apply.take() else {
            return;
        };
        // Staging is disposable on all failure paths, including configuration errors.
        let _cleanup = updater::Staged(&staged_path);
        let Ok(current_exe) = std::env::current_exe() else {
            self.update_state = UpdateState::Error {
                message: "无法获取当前程序路径".into(),
                release_url: info.html_url,
                retry_info: None,
            };
            self.redraw_host();
            return;
        };
        self.updating = true;
        let reattach: Vec<updater::ReattachTarget> = self
            .clients
            .iter()
            .filter(|c| c.embedded.is_some() && c.valid())
            .map(|c| updater::ReattachTarget {
                hwnd: c.hwnd as usize,
                pid: c.pid,
                start_time: c.start_time,
            })
            .collect();
        self.save_window_rect();
        self.settings.remember(&self.clients);
        if let Err(e) = self.settings.save() {
            self.updating = false;
            self.update_state = UpdateState::Error {
                message: format!("配置保存失败，未执行更新：{e}"),
                release_url: info.html_url.clone(),
                retry_info: Some(info),
            };
            self.redraw_host();
            return;
        }
        if !self.release() {
            self.restore_after_failed_update(&reattach);
            self.update_state = UpdateState::Error {
                message: "有已嵌入窗口未能恢复，已取消原地更新。".into(),
                release_url: info.html_url.clone(),
                retry_info: Some(info),
            };
            self.redraw_host();
            return;
        }
        let old_exe = match updater::replace_exe_files(&current_exe, &staged_path) {
            Ok(old) => old,
            Err(e) => {
                self.restore_after_failed_update(&reattach);
                self.update_state = UpdateState::Error {
                    message: e.to_string(),
                    release_url: info.html_url.clone(),
                    retry_info: Some(info),
                };
                self.show_toast(e.to_string());
                return;
            }
        };
        let old_pid = windows_sys::Win32::System::Threading::GetCurrentProcessId();
        let launched = updater::verify_installed(&current_exe, &info)
            .and_then(|_file_guard| updater::launch_updated_exe(&current_exe, old_pid, &reattach));
        if let Err(e) = launched {
            let e = updater::rollback_exe_files(&current_exe, &staged_path, &old_exe)
                .err()
                .unwrap_or(e);
            self.restore_after_failed_update(&reattach);
            self.update_state = UpdateState::Error {
                message: e.to_string(),
                release_url: info.html_url.clone(),
                retry_info: Some(info),
            };
            self.show_toast(e.to_string());
            return;
        }
        let host = self.host;
        KillTimer(host, UPDATE_DELAY_TIMER);
        KillTimer(host, UPDATE_PERIOD_TIMER);
        DeregisterShellHookWindow(host);
        self.pulse.sync(host, false);
        self.pulse.sync_attention(host, false);
        self.taskbar_badge.sync(host, 0);
        if self.tray {
            desktop::tray(host, NIM_DELETE, 0, self.pulse.icon());
        }
        DestroyWindow(host);
    }

    fn index_of(&self, id: u64) -> Option<usize> {
        self.clients.iter().position(|c| c.id == id)
    }

    fn active_index(&self) -> Option<usize> {
        self.active_id.and_then(|id| self.index_of(id))
    }

    fn ensure_active(&mut self) {
        if self.active_index().is_none() {
            self.active_id = self.clients.first().map(|c| c.id);
        }
        if self.focused_id.and_then(|id| self.index_of(id)).is_none() {
            self.focused_id = self.active_id;
        }
    }

    fn visible_indices(&self) -> Vec<usize> {
        self.clients
            .iter()
            .enumerate()
            .filter(|(_, c)| !self.only_unread || c.unread())
            .map(|(i, _)| i)
            .collect()
    }

    fn visible_note_target(&self) -> Option<u64> {
        let id = self.focused_id.or(self.active_id)?;
        self.clients
            .iter()
            .find(|c| c.id == id && (!self.only_unread || c.unread()))
            .map(|c| c.id)
    }

    fn current(&self) -> Option<&Client> {
        self.active_index().and_then(|i| self.clients.get(i))
    }

    fn unread(&self) -> usize {
        self.clients.iter().filter(|c| c.unread()).count()
    }

    fn total_unread(&self) -> u32 {
        self.clients
            .iter()
            .map(Client::unread_count)
            .fold(0, u32::saturating_add)
    }

    fn sync_toast_render(&self) {
        let active = self.toast.is_some();
        RENDER.with(|cell| {
            if let Ok(mut s) = cell.try_borrow_mut() {
                if let Some(r) = s.as_mut() {
                    r.toast_active = active;
                }
            }
        });
    }

    unsafe fn clear_toast(&mut self) {
        KillTimer(self.host, TOAST_TIMER);
        self.toast = None;
        self.toast_win.hide();
        self.sync_toast_render();
    }

    unsafe fn expire_toast_if_due(&mut self) {
        if self
            .toast
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() >= Duration::from_millis(2400))
        {
            self.clear_toast();
        } else if self.toast.is_none() && self.toast_win.is_visible() {
            self.toast_win.hide();
        }
    }

    unsafe fn show_toast(&mut self, msg: impl Into<String>) {
        if IsWindowVisible(self.host) == 0 || IsIconic(self.host) != 0 {
            self.clear_toast();
            return;
        }
        let text = msg.into();
        self.toast_win.show(self.host, self.dark, &text);
        self.toast = Some((text, Instant::now()));
        self.sync_toast_render();
        SetTimer(self.host, TOAST_TIMER, 2400, None);
    }

    unsafe fn queue_modal(&mut self, modal: PendingModal) {
        if self.modal_open {
            return;
        }
        self.hover_card.hide();
        wechat_escape::release(self.host);
        self.pending_modal = Some(modal);
        PostMessageW(self.host, MODAL_TRIGGER, 0, 0);
    }

    unsafe fn start_anim(&mut self) {
        if ui::reduced_motion() {
            self.tile_scales.clear();
            self.text_alpha = 1.0;
            if self.anim_running {
                KillTimer(self.host, ANIM_TIMER);
                self.anim_running = false;
            }
            return;
        }
        if !self.anim_running {
            self.anim_last = Instant::now();
            self.anim_running = true;
            SetTimer(self.host, ANIM_TIMER, 15, None);
        }
    }

    unsafe fn tick_anim(&mut self) {
        let now = Instant::now();
        let dt = now
            .duration_since(self.anim_last)
            .as_secs_f32()
            .clamp(0.001, 0.05);
        self.anim_last = now;
        if ui::reduced_motion() {
            self.tile_scales.clear();
            self.text_alpha = 1.0;
            KillTimer(self.host, ANIM_TIMER);
            self.anim_running = false;
            self.redraw_host();
            return;
        }
        let mut active = false;
        let mut next_scales = HashMap::new();
        let visible = self
            .clients
            .iter()
            .filter(|c| !self.only_unread || c.unread());
        for (vis_i, client) in visible.enumerate() {
            let id = client.id;
            let target = if self.pressed == ui::Hit::Account(vis_i) {
                0.97f32
            } else if self.hover == ui::Hit::Account(vis_i) {
                1.05f32
            } else {
                1.0f32
            };
            let cur = self.tile_scales.get(&id).copied().unwrap_or(1.0);
            if cur == target && target == 1.0 {
                continue;
            }
            let next = advance_tile(cur, target, dt);
            active |= next != target;
            if next != 1.0 {
                next_scales.insert(id, next);
            }
        }
        self.tile_scales = next_scales;
        if !self.settings.collapsed && self.text_alpha < 0.995 {
            self.text_alpha = (self.text_alpha + dt / 0.18).min(1.0);
            if self.text_alpha < 0.995 {
                active = true;
            }
        } else {
            self.text_alpha = 1.0;
        }
        if !active {
            KillTimer(self.host, ANIM_TIMER);
            self.anim_running = false;
        }
        self.redraw_feedback();
    }

    // Hover and animation frames do not change account data or geometry.
    unsafe fn redraw_feedback(&self) {
        let bounds = RENDER.with(|cell| {
            let mut state = cell.borrow_mut();
            let r = state.as_mut()?;
            r.view.hover = self.hover;
            r.view.pressed = self.pressed;
            r.view.drag = self.drag_active;
            r.view.keyboard_focus = self.keyboard_focus;
            r.view.tile_scales.clone_from(&self.tile_scales);
            r.view.text_alpha = self.text_alpha;
            Some((r.layout.side_px, r.layout.show_vacant))
        });
        let mut dirty = ui::rect(self.host);
        if let Some((width, false)) = bounds {
            dirty.right = width;
        }
        InvalidateRect(self.host, &dirty, 0);
    }

    unsafe fn release_press(&mut self) -> ui::Hit {
        let pressed = std::mem::replace(&mut self.pressed, ui::Hit::None);
        if matches!(pressed, ui::Hit::Account(_)) {
            // A long press can outlive the timer which shrank the avatar.
            self.start_anim();
        }
        pressed
    }

    unsafe fn update_hover_card(&mut self) {
        if !self.settings.collapsed
            || self.modal_open
            || self.drag_active.is_some()
            || IsWindowVisible(self.host) == 0
            || IsIconic(self.host) != 0
        {
            self.hover_card.hide();
            return;
        }
        let target_vis = match self.hover {
            ui::Hit::Account(i) => Some(i),
            _ if self.keyboard_focus => match self.focus {
                ui::Hit::Account(i) => Some(i),
                _ => None,
            },
            _ => None,
        };
        let Some(vis_i) = target_vis else {
            self.hover_card.hide();
            return;
        };
        let vis = self.visible_indices();
        let Some(&idx) = vis.get(vis_i) else {
            self.hover_card.hide();
            return;
        };
        let Some(anchor) = self.screen_rect_for(ui::Hit::Account(vis_i)) else {
            self.hover_card.hide();
            return;
        };
        let c = &self.clients[idx];
        let title = c.name();
        let subtitle = ui::account_status(c);
        self.hover_card
            .show(self.host, self.dark, c.id, &title, &subtitle, anchor);
    }

    unsafe fn ensure_visible_row(&mut self, vis_i: usize) {
        let l = self.current_layout();
        let Some(&row) = l.account_rows.get(vis_i) else {
            return;
        };
        let clip_top = l.account_clip[1];
        let clip_bot = clip_top + l.account_clip[3];
        if row[1] < clip_top {
            self.scroll_y = (self.scroll_y - (clip_top - row[1]) - 4.0).clamp(0.0, l.max_scroll);
        } else if row[1] + row[3] > clip_bot {
            self.scroll_y =
                (self.scroll_y + (row[1] + row[3] - clip_bot) + 4.0).clamp(0.0, l.max_scroll);
        }
    }

    unsafe fn current_layout(&self) -> ui::Layout {
        let r = ui::rect(self.host);
        let dpi = GetDpiForWindow(self.host).max(96) as i32;
        let vis = self.visible_indices();
        let pending_free = self.clients.iter().filter(|c| c.embedded.is_none()).count();
        let cur_state = self.current().map(|c| (c.embedded.is_some(), pending_free));
        ui::compute_layout(
            (r.right, r.bottom),
            dpi,
            self.settings.collapsed,
            vis.len(),
            self.only_unread,
            cur_state,
            self.scroll_y,
        )
    }

    unsafe fn screen_rect_for(&self, hit: ui::Hit) -> Option<RECT> {
        let l = self.current_layout();
        let dip_r = l.hit_rect(hit)?;
        let mut r = ui::dip_to_px_rect(dip_r, l.dpi);
        let mut tl = POINT {
            x: r.left,
            y: r.top,
        };
        let mut br = POINT {
            x: r.right,
            y: r.bottom,
        };
        ClientToScreen(self.host, &mut tl);
        ClientToScreen(self.host, &mut br);
        r.left = tl.x;
        r.top = tl.y;
        r.right = br.x;
        r.bottom = br.y;
        Some(r)
    }

    unsafe fn sync_render(&mut self) {
        self.ensure_active();
        let vis = self.visible_indices();
        if self.only_unread && self.visible_note_target().is_none() {
            self.focused_id = vis.first().map(|&i| self.clients[i].id);
        }
        // Filter changes and asynchronous badge updates can remove or move a row.
        // Resolve keyboard focus by stable client id, not a stale list offset.
        if self.keyboard_focus && matches!(self.focus, ui::Hit::Account(_)) {
            let row = vis
                .iter()
                .position(|&i| self.focused_id == Some(self.clients[i].id))
                .unwrap_or(0);
            if let Some(&i) = vis.get(row) {
                self.focused_id = Some(self.clients[i].id);
                self.focus = ui::Hit::Account(row);
            } else {
                self.focus = ui::Hit::Filter;
            }
        }
        let layout = self.current_layout();
        self.scroll_y = self.scroll_y.clamp(0.0, layout.max_scroll);
        let visible_items: Vec<ui::ItemView> = vis
            .iter()
            .map(|&i| ui::ItemView::from(&self.clients[i]))
            .collect();
        let active_item = self.current().map(ui::ItemView::from);
        let pending_free = self.clients.iter().filter(|c| c.embedded.is_none()).count();
        let view = ui::HostView {
            dark: self.dark,
            collapsed: self.settings.collapsed,
            only_unread: self.only_unread,
            maximized: IsZoomed(self.host) != 0,
            visible_items,
            active_id: self.active_id,
            active_item,
            pending_free,
            hover: self.hover,
            pressed: self.pressed,
            focus: self.focus,
            keyboard_focus: self.keyboard_focus,
            drag: self.drag_active,
            tile_scales: self.tile_scales.clone(),
            text_alpha: self.text_alpha,
            reduced_motion: ui::reduced_motion(),
            update_available: self.has_available_update(),
        };
        let active_idx = self.active_index().map_or(-1, |i| i as isize);
        let focused_vis = self
            .focused_id
            .and_then(|fid| vis.iter().position(|&i| self.clients[i].id == fid))
            .map_or(-1, |i| i as isize);
        let total_clients = self.clients.len();
        let vis_hwnds: Vec<usize> = vis.iter().map(|&i| self.clients[i].hwnd as usize).collect();
        let toast_active = self.toast.is_some();
        let pulse_bits = self.pulse.state_bits() | ((self.total_unread() as isize) << 8);
        RENDER.with(|cell| {
            if let Some(r) = cell.borrow_mut().as_mut() {
                r.view = view;
                r.layout = layout;
                r.active_idx = active_idx;
                r.focused_vis = focused_vis;
                r.total_clients = total_clients;
                r.vis_hwnds = vis_hwnds;
                r.toast_active = toast_active;
                r.pulse_bits = pulse_bits;
            }
        });
    }

    unsafe fn redraw_host(&mut self) {
        self.sync_render();
        InvalidateRect(self.host, null(), 0);
    }

    unsafe fn save_window_rect(&mut self) {
        if IsWindow(self.host) == 0 {
            return;
        }
        let mut wp = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        if GetWindowPlacement(self.host, &mut wp) == 0 {
            return;
        }
        let r = wp.rcNormalPosition;
        if r.right - r.left < 300 || r.bottom - r.top < 200 {
            return;
        }
        let next_rect = Some([r.left, r.top, r.right, r.bottom]);
        let next_max = wp.showCmd == SW_SHOWMAXIMIZED as u32 || IsZoomed(self.host) != 0;
        if self.settings.window != next_rect || self.settings.maximized != next_max {
            self.settings.window = next_rect;
            self.settings.maximized = next_max;
            self.save();
        }
    }

    unsafe fn deactivate_all(&self) {
        for c in &self.clients {
            c.deactivate();
        }
    }

    unsafe fn focus_current_client(&self, notify_activate: bool) -> bool {
        if self.modal_open
            || self.keyboard_focus
            || self.client_drag.is_some()
            || IsWindowVisible(self.host) == 0
            || IsIconic(self.host) != 0
        {
            return false;
        }
        let Some(c) = self
            .current()
            .filter(|c| c.embedded.is_some() && !c.parked())
        else {
            return false;
        };
        let focused = c.focus_embedded();
        if notify_activate && focused {
            PostMessageW(c.hwnd, WM_NCACTIVATE, 1, 0);
            PostMessageW(c.hwnd, WM_ACTIVATE, WA_ACTIVE as usize, 0);
        }
        focused
    }

    unsafe fn save(&mut self) -> bool {
        if let Err(e) = self.settings.save() {
            self.show_toast(format!("配置保存失败，本次设置可能无法保留：{e}"));
            return false;
        }
        true
    }

    unsafe fn pending(&self) -> Option<usize> {
        // 按实际未读数降序，同数按侧栏顺序优先。
        let candidates: Vec<(usize, u32)> = self
            .clients
            .iter()
            .enumerate()
            .filter(|(_, c)| c.pending.is_some() && c.unread() && c.valid())
            .map(|(i, c)| (i, c.unread_count()))
            .collect();
        pick_unread_target(&candidates)
    }

    unsafe fn best_unread(&self) -> Option<usize> {
        let candidates: Vec<(usize, u32)> = self
            .clients
            .iter()
            .enumerate()
            .filter(|(_, c)| c.unread() && c.embedded.is_some() && c.valid())
            .map(|(i, c)| (i, c.unread_count()))
            .collect();
        pick_unread_target(&candidates)
    }

    unsafe fn update_tray(&mut self) {
        if !self.tray && Instant::now() < self.next_tray_retry {
            return;
        }
        let unread = self.unread();
        self.tray = desktop::tray(self.host, NIM_MODIFY, unread, self.pulse.icon())
            || desktop::tray(self.host, NIM_ADD, unread, self.pulse.icon());
        if !self.tray {
            self.next_tray_retry = Instant::now() + Duration::from_secs(10);
        }
    }

    unsafe fn update_badges(&mut self) {
        let pending = self.pending().is_some();
        self.pulse.sync(self.host, pending);
        self.pulse.sync_attention(self.host, pending);
        self.sync_render();
        let unread = self.unread();
        let title = if unread > 0 {
            format!("WeDock · {unread} 个窗口有未读消息")
        } else {
            "WeDock".into()
        };
        SetWindowTextW(self.host, wide(&title).as_ptr());
        self.taskbar_badge.sync(self.host, self.total_unread());
        self.update_tray();
        InvalidateRect(self.host, null(), 0);
    }

    unsafe fn refresh_list(&mut self) {
        self.ensure_active();
        self.client_hooks.sync(&self.clients);
        if self.clients.iter().any(|c| c.embedded.is_some()) {
            self.arm_unread_burst();
        } else {
            KillTimer(self.host, UNREAD_TIMER);
            KillTimer(self.host, UNREAD_HINT_TIMER);
            self.unread_hints.clear();
            self.unread_burst_until = None;
        }
        self.tray_targets.sync_clients(&self.clients);
        self.sync_tray_input();
        self.update_badges();
    }

    unsafe fn sync_tray_input(&mut self) {
        if self.tray_targets.has_targets() {
            SetTimer(self.host, notify::TRAY_INPUT, 40, None);
        } else {
            KillTimer(self.host, notify::TRAY_INPUT);
            self.native_click = notify::NativeClick::default();
        }
    }

    unsafe fn layout(&mut self) {
        self.layout_inner(true);
    }

    unsafe fn schedule_fit_retry(&mut self, reset: bool) {
        let base = if reset { 0 } else { self.fit_retries };
        if let Some(next) = next_fit_retry(base, FIT_MAX_RETRIES, true) {
            self.fit_retries = next;
            SetTimer(self.host, FIT_TIMER, FIT_RETRY_MS, None);
        } else {
            KillTimer(self.host, FIT_TIMER);
        }
    }

    unsafe fn sync_surfaces(&mut self) -> SyncOutcome {
        use client::SurfaceMode;
        let live = IsWindowVisible(self.host) != 0
            && IsIconic(self.host) == 0
            && self.current().is_some_and(|c| c.embedded.is_some());
        let mut outcome = SyncOutcome::default();
        let active_idx = self.active_index();
        let multiple = self
            .clients
            .iter()
            .filter(|c| c.embedded.is_some())
            .nth(1)
            .is_some();
        for (i, c) in self.clients.iter_mut().enumerate() {
            let selected = active_idx == Some(i);
            let compat = self.settings.low_interference(c.kind);
            // A bare “微信” tab can stay unchanged while the hardware
            // renderer shows a number. Give it a private surface before the
            // first message; never capture the overlapping foreground pane.
            let mode = if compat {
                if !self.settings.background_badges || !multiple || (selected && live) {
                    SurfaceMode::Attached
                } else if !live || c.tab_health.needs_surface() {
                    SurfaceMode::AnyRenderer
                } else {
                    SurfaceMode::HardwareOnly
                }
            } else if !live {
                SurfaceMode::AnyRenderer
            } else if !selected {
                SurfaceMode::HardwareOnly
            } else {
                SurfaceMode::Attached
            };
            if mode == SurfaceMode::Attached && !c.parked() {
                continue;
            }
            if c.embedded.is_some() && c.valid() {
                match c.sync_surface(self.host, mode) {
                    client::SurfaceSync::Restored => outcome.restored = true,
                    client::SurfaceSync::Deferred => {
                        outcome.deferred = true;
                        // PrintWindow 未排空时立即中止，避免对后续客户端重复等待超时。
                        break;
                    }
                    client::SurfaceSync::Unchanged => {}
                }
            }
        }
        outcome
    }

    unsafe fn finish_deferred_work(&mut self, work: DeferredWork) {
        self.layout_inner(matches!(work, DeferredWork::Switch { .. }));
        if self.deferred_work == Some(DeferredWork::SyncOnly) {
            self.deferred_work = Some(work);
            return;
        }
        if let DeferredWork::Switch { activate: true } = work {
            if let Some(i) = self.active_index() {
                if self.clients[i].embedded.is_some()
                    && !self.clients[i].parked()
                    && IsWindowVisible(self.host) != 0
                    && IsIconic(self.host) == 0
                    && !self.modal_open
                    && !self.keyboard_focus
                    && GetForegroundWindow() == self.host
                {
                    self.clients[i].activate();
                }
            }
        }
    }

    unsafe fn layout_inner(&mut self, reorder: bool) -> bool {
        let sync = if self.resizing {
            SyncOutcome::default()
        } else {
            self.sync_surfaces()
        };
        if sync.deferred {
            self.deferred_work.get_or_insert(DeferredWork::SyncOnly);
            self.sync_render();
            self.schedule_fit_retry(false);
            return false;
        }
        if self.deferred_work == Some(DeferredWork::SyncOnly) {
            self.deferred_work = None;
        }
        let reorder = reorder || sync.restored;
        self.sync_render();
        if IsIconic(self.host) != 0 {
            return sync.restored;
        }
        let area = ui::embed_area(self.host, self.settings.collapsed);
        self.position_clients(area, reorder);
        if self.current().is_some_and(|c| c.embedded.is_some()) {
            // 有已嵌入活动客户端时仅刷新左侧悬浮栏，避免整窗重绘引发客户端闪屏。
            InvalidateRect(
                self.host,
                &RECT {
                    left: 0,
                    top: 0,
                    right: area.left,
                    bottom: area.bottom,
                },
                0,
            );
        } else {
            InvalidateRect(self.host, null(), 0);
        }
        sync.restored
    }

    unsafe fn position_clients(&mut self, area: RECT, reorder: bool) {
        let visible = self.current().is_some_and(|c| c.embedded.is_some());
        let active_idx = self.active_index();
        if let Some(c) = self.current() {
            c.place(area, true, visible, self.resizing, reorder);
        }
        for (i, c) in self.clients.iter().enumerate() {
            if active_idx != Some(i) {
                c.place(area, false, visible, self.resizing, reorder);
            }
        }
        // 微信自身的 × 会收起 Qt 界面，仅用 ShowWindow 恢复外框无法唤醒内容。
        let host_close = visible
            && self.current().is_some_and(|c| {
                self.settings.low_interference(c.kind) && !c.parked() && wechat_close::is_qt(c.hwnd)
            });
        wechat_close::place(self.host, area, host_close);
        if visible && !self.resizing {
            self.schedule_fit_retry(true);
        } else {
            self.fit_retries = 0;
            KillTimer(self.host, FIT_TIMER);
        }
    }

    unsafe fn sync_client_positions(&self) {
        if IsIconic(self.host) != 0 || IsWindowVisible(self.host) == 0 {
            return;
        }
        for c in &self.clients {
            c.sync_screen_pos();
        }
    }

    unsafe fn refit_embedded(&mut self) {
        KillTimer(self.host, FIT_TIMER);
        if self.resizing || IsIconic(self.host) != 0 {
            return;
        }
        let mut need_retry = false;
        if let Some(work) = self.deferred_work {
            let pause = badge::pause_guard(Duration::ZERO);
            if pause.is_drained() {
                self.deferred_work = None;
                self.finish_deferred_work(work);
            } else {
                need_retry = true;
            }
        }
        if self.deferred_work.is_none() {
            for i in 0..self.clients.len() {
                if self.clients[i].embedded.is_some() {
                    self.sync_client_control(i);
                }
            }
            if IsIconic(self.host) != 0 {
                return;
            }
            for c in &self.clients {
                if c.embedded.is_some() && !c.fit_child() {
                    need_retry = true;
                }
            }
            self.probe_accounts();
        } else {
            need_retry = true;
        }
        if need_retry {
            self.schedule_fit_retry(false);
        } else {
            self.fit_retries = 0;
            KillTimer(self.host, FIT_TIMER);
        }
    }

    unsafe fn sync_client_control(&mut self, i: usize) {
        if self.client_drag.is_some() {
            return;
        }
        if self.clients.get(i).is_some_and(|c| {
            c.embedded
                .as_ref()
                .is_some_and(|e| GetTickCount64().saturating_sub(e.attached_at) < 300)
        }) {
            return;
        }
        let Some(action) = self
            .clients
            .get(i)
            .and_then(|c| c.inspect_control(self.resizing))
        else {
            return;
        };
        let host_active = IsWindowVisible(self.host) != 0 && IsIconic(self.host) == 0;
        let is_current = self.active_index() == Some(i);
        let guarded = self
            .control_guard
            .is_some_and(|t| t.elapsed() < Duration::from_millis(250));
        if action == client::ControlAction::Refit && IsIconic(self.host) == 0 {
            if let Some(c) = self.clients.get(i) {
                c.fit_child();
            }
            return;
        }
        if !host_active || !is_current || guarded || self.modal_open {
            if let Some(c) = self.clients.get(i) {
                if IsIconic(c.hwnd) != 0 || IsZoomed(c.hwnd) != 0 {
                    ShowWindowAsync(c.hwnd, SW_RESTORE);
                }
                if GetWindowLongW(c.hwnd, GWL_STYLE) as u32 & WS_VISIBLE == 0 {
                    ShowWindowAsync(c.hwnd, SW_SHOWNOACTIVATE);
                }
            }
            return;
        }
        match action {
            client::ControlAction::Minimize => {
                // 先让宿主在首帧立即最小化进任务栏，再后台静默恢复子窗正常态，彻底消除最小化瞬间的左下角小黑条和空白容器闪现。
                self.control_guard = Some(Instant::now());
                ShowWindow(self.host, SW_MINIMIZE);
                if let Some(c) = self.clients.get(i) {
                    if IsIconic(c.hwnd) != 0 {
                        ShowWindowAsync(c.hwnd, SW_RESTORE);
                    }
                }
            }
            client::ControlAction::Maximize => {
                // 绝不先 fit_child 把子窗缩回旧尺寸；直接一次性切换宿主最大化/还原，由 WM_SIZE 单步贴合最终目标尺寸。
                self.control_guard = Some(Instant::now());
                ShowWindow(
                    self.host,
                    if IsZoomed(self.host) != 0 {
                        SW_RESTORE
                    } else {
                        SW_MAXIMIZE
                    },
                );
            }
            client::ControlAction::Close => {
                if let Some(c) = self.clients.get(i) {
                    if IsWindow(c.hwnd) != 0 {
                        if GetWindowLongW(c.hwnd, GWL_STYLE) as u32 & WS_VISIBLE == 0 {
                            ShowWindowAsync(c.hwnd, SW_SHOWNOACTIVATE);
                        }
                        self.control_guard = Some(Instant::now());
                        PostMessageW(self.host, WM_CLOSE, 0, 0);
                    }
                }
            }
            client::ControlAction::Refit => {}
        }
    }

    unsafe fn deactivate_client_to_host(&self, old: &Client) {
        let cur = GetFocus();
        if !cur.is_null() && (cur == old.hwnd || IsChild(old.hwnd, cur) != 0) {
            SetFocus(self.host);
        }
        old.deactivate();
    }

    unsafe fn select(&mut self, i: usize, activate: bool) {
        if i >= self.clients.len() {
            return;
        }
        // A disabled owner must not steal keyboard focus or acknowledge a chat.
        let activate = activate && !self.modal_open;
        let target_id = self.clients[i].id;
        let prev_idx = self.active_index();
        let same_account = prev_idx == Some(i);
        let switching = !same_account
            && self.current().is_some_and(|c| c.embedded.is_some())
            && self.clients[i].embedded.is_some()
            && IsIconic(self.host) == 0;
        if !same_account || activate {
            client::cancel_focus_unread();
        }
        if !same_account {
            if let Some(old) = prev_idx.and_then(|p| self.clients.get(p)) {
                // 切离旧账号前先将焦点归还宿主，对齐最小化/托盘隐藏语义。
                self.deactivate_client_to_host(old);
            }
            if self.clients[i].account_avatar.is_none() && self.clients[i].account_probes > 1 {
                self.clients[i].account_probes = 0;
                self.clients[i].avatar_probe_at = None;
            }
            self.switch_quiet_until = Some(Instant::now() + Duration::from_millis(SWITCH_QUIET_MS));
        }
        self.active_id = Some(target_id);
        self.focused_id = Some(target_id);
        let acknowledge = activate && self.clients[i].embedded.is_some();
        let badge_changed =
            acknowledge && (self.clients[i].unread() || self.clients[i].pending.is_some());
        if acknowledge {
            self.clients[i].acknowledge();
        }
        // 普通切号只需重绘侧栏。未读未变时，不重复通知 Explorer、更新标题或整窗重绘。
        if switching && !badge_changed {
            self.sync_render();
        } else {
            self.update_badges();
        }
        let already_laid_out = same_account
            && self.deferred_work.is_none()
            && self.clients[i]
                .embedded
                .as_ref()
                .is_none_or(|e| IsWindowVisible(e.pane) != 0 && !self.clients[i].parked());
        if switching {
            let pause = badge::pause_guard(badge::PAUSE_WAIT_TIMEOUT);
            if !pause.is_drained() {
                self.deferred_work = Some(DeferredWork::Switch { activate });
                self.sync_render();
                let area = ui::embed_area(self.host, self.settings.collapsed);
                InvalidateRect(
                    self.host,
                    &RECT {
                        left: 0,
                        top: 0,
                        right: area.left,
                        bottom: area.bottom,
                    },
                    0,
                );
                self.schedule_fit_retry(true);
                return;
            }
            self.deferred_work = None;
            if self.sync_surfaces().deferred {
                self.deferred_work = Some(DeferredWork::Switch { activate });
                self.sync_render();
                let area = ui::embed_area(self.host, self.settings.collapsed);
                InvalidateRect(
                    self.host,
                    &RECT {
                        left: 0,
                        top: 0,
                        right: area.left,
                        bottom: area.bottom,
                    },
                    0,
                );
                self.schedule_fit_retry(true);
                return;
            }
            let area = ui::embed_area(self.host, self.settings.collapsed);
            self.position_clients(area, true);
            // 只重绘左侧悬浮栏区域，绝不闪右侧已嵌入客户端。
            InvalidateRect(
                self.host,
                &RECT {
                    left: 0,
                    top: 0,
                    right: area.left,
                    bottom: area.bottom,
                },
                0,
            );
        } else if !already_laid_out {
            let pause = badge::pause_guard(badge::PAUSE_WAIT_TIMEOUT);
            if !pause.is_drained() {
                self.deferred_work = Some(DeferredWork::Switch { activate });
                self.sync_render();
                if IsIconic(self.host) == 0 {
                    let area = ui::embed_area(self.host, self.settings.collapsed);
                    InvalidateRect(
                        self.host,
                        &RECT {
                            left: 0,
                            top: 0,
                            right: area.left,
                            bottom: area.bottom,
                        },
                        0,
                    );
                }
                self.schedule_fit_retry(true);
                return;
            }
            self.deferred_work = None;
            self.layout();
        }
        if activate && self.clients[i].embedded.is_some() {
            if IsWindowVisible(self.host) != 0
                && IsIconic(self.host) == 0
                && GetForegroundWindow() != self.host
            {
                SetForegroundWindow(self.host);
            }
            // Enter and Alt+Down switch panes but leave the sidebar usable
            // until Escape or a click explicitly moves focus into the chat.
            if self.keyboard_focus {
                SetFocus(self.host);
            } else {
                self.clients[i].activate();
            }
            // FIT_TIMER 在切号稳定后采集个人资料。不要覆盖在途请求或重置失败退避。
            self.schedule_fit_retry(true);
        }
    }

    unsafe fn select_account(&mut self, i: usize) {
        let should_focus = self
            .clients
            .get(i)
            .is_some_and(|c| c.embedded.is_some() && (c.unread() || c.pending.is_some()));
        self.select(i, true);
        if should_focus {
            self.focus_unread(i, false);
        }
    }

    unsafe fn toggle_sidebar(&mut self) {
        let want_collapsed = !self.settings.collapsed;
        if !want_collapsed && IsZoomed(self.host) == 0 {
            let dpi = GetDpiForWindow(self.host).max(96) as i32;
            let need_client_w = ui::scale(ui::min_host_width(false), dpi);
            let cr = ui::rect(self.host);
            if cr.right < need_client_w {
                let mut wr = RECT::default();
                GetWindowRect(self.host, &mut wr);
                let extra_w = (wr.right - wr.left) - cr.right;
                let need_outer_w = need_client_w + extra_w;
                let mon = MonitorFromWindow(self.host, MONITOR_DEFAULTTONEAREST);
                let mut info = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if GetMonitorInfoW(mon, &mut info) != 0 {
                    let work = info.rcWork;
                    if work.right - work.left < need_outer_w {
                        self.show_toast("窗口过窄，请拉宽后展开");
                        return;
                    }
                    let new_x = wr
                        .left
                        .clamp(work.left, (work.right - need_outer_w).max(work.left));
                    SetWindowPos(
                        self.host,
                        null_mut(),
                        new_x,
                        wr.top,
                        need_outer_w,
                        wr.bottom - wr.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
        }
        self.settings.collapsed = want_collapsed;
        self.hover_card.hide();
        self.hover = ui::Hit::None;
        if !want_collapsed && !ui::reduced_motion() {
            self.text_alpha = 0.0;
            self.start_anim();
        } else {
            self.text_alpha = 1.0;
        }
        self.save();
        self.layout_inner(false);
        self.focus_current_client(false);
    }

    unsafe fn scan(&mut self) {
        if self.resizing || self.drag_start.is_some() {
            return;
        }
        let before = self.current().map(|c| c.hwnd);
        let n = self.clients.len();
        self.clients.retain_mut(|c| {
            let keep = c.valid() || !c.detach();
            if !keep {
                self.tray_targets.forget(c.number);
                self.native_click.forget(c.number);
            }
            keep
        });
        let reattach = std::mem::take(&mut self.pending_reattach);
        let startup_auto_attach = std::mem::take(&mut self.startup_auto_attach);
        let mut changed = self.clients.len() != n;
        for mut c in client::discover() {
            if self.clients.iter().any(|old| old.hwnd == c.hwnd) {
                continue;
            }
            if let Some(name) = self.settings.note_for(&c) {
                c.note = name;
            }
            if let Some(profile) = self.settings.profile_for(&c) {
                c.tone = profile.tone;
                c.badge_mode = profile.resolved_mode();
                c.avatar_path = profile.avatar_path;
            }
            let exact_reattach = reattach
                .iter()
                .any(|t| t.matches(c.hwnd as usize, c.pid, c.start_time));
            if (exact_reattach || startup_auto_attach) && c.attach(self.host).is_ok() {
                c.deactivate();
                self.switch_quiet_until =
                    Some(Instant::now() + Duration::from_millis(SWITCH_QUIET_MS));
            }
            self.clients.push(c);
            changed = true;
        }
        if changed {
            self.clients
                .sort_by_key(|c| (self.settings.rank(c), c.start_time, c.pid, c.hwnd));
            for i in 0..self.clients.len() {
                if self.clients[i].number == 0 {
                    let num = next_free_number(&self.clients);
                    self.clients[i].number = num;
                }
            }
            if self.settings.order.is_empty() && !self.clients.is_empty() {
                self.settings.remember(&self.clients);
                self.save();
            }
            self.active_id = before
                .and_then(|h| self.clients.iter().find(|c| c.hwnd == h).map(|c| c.id))
                .or_else(|| self.clients.first().map(|c| c.id));
            self.ensure_active();
            self.tray_targets.refresh_ids();
            self.refresh_list();
            self.layout();
            let dlg = ACTIVE_DLG.get();
            if !dlg.is_null() && IsWindow(dlg) != 0 {
                PostMessageW(dlg, ui::DIALOG_REFRESH, 0, 0);
            }
        }
        self.probe_accounts();
    }

    unsafe fn probe_accounts(&mut self) {
        if self.modal_open || self.pending_modal.is_some() {
            return;
        }
        let now = Instant::now();
        for c in &mut self.clients {
            let allow_screen = portrait_visible(
                c.embedded.is_none(),
                self.active_id == Some(c.id) && !c.parked(),
                self.switch_quiet_until,
                now,
            );
            if !profile_due(c, now, allow_screen)
                || !wechat_close::is_qt(c.hwnd)
                || !c.valid()
                || IsIconic(c.hwnd) != 0
                || IsWindowVisible(c.hwnd) == 0
                || IsIconic(GetAncestor(c.hwnd, GA_ROOT)) != 0
            {
                continue;
            }
            // 不激活后台账号，只有前台微信的本人头像小区域允许读取像素。
            let need_avatar = allow_screen && c.badge_mode == desktop::BadgeMode::Account;
            let retry = now + profile_retry(c.account_probes);
            // 下次允许重试的时间也标识本次请求。失败或没有回包时，保留重试。
            let avatar_at = need_avatar.then_some(retry);
            if self
                .account_tx
                .try_send(client::UiaRequest::ProbeAccount {
                    id: c.id,
                    generation: c.generation,
                    avatar_at,
                    allow_screen,
                    hwnd: c.hwnd as usize,
                    pid: c.pid,
                    kind: c.kind,
                })
                .is_ok()
            {
                c.account_probes = c.account_probes.saturating_add(1);
                if need_avatar {
                    c.avatar_probe_at = avatar_at;
                }
            }
        }
    }

    unsafe fn apply_accounts(&mut self) {
        let before = self.current().map(|c| c.hwnd);
        let mut ui_changed = false;
        let mut sort_needed = false;
        let mut save_needed = false;
        while let Ok(res) = self.account_rx.try_recv() {
            // id 跨接入保持不变，销毁后即使 HWND 和 PID 被复用也不会串号。
            let Some(i) = self.clients.iter().position(|c| res.matches(c)) else {
                continue;
            };
            let c = &self.clients[i];
            if res.avatar.is_some()
                && !portrait_visible(
                    c.embedded.is_none(),
                    self.active_id == Some(c.id) && !c.parked(),
                    self.switch_quiet_until,
                    Instant::now(),
                )
            {
                continue;
            }
            let change = identity::apply(
                &mut self.clients,
                i,
                &mut self.settings,
                res.account,
                res.avatar,
                Instant::now(),
            );
            ui_changed |= change.identity || change.avatar;
            save_needed |= change.save;
            sort_needed |= change.identity && self.settings.rank(&self.clients[i]) != usize::MAX;
        }
        if sort_needed {
            self.clients
                .sort_by_key(|c| (self.settings.rank(c), c.start_time, c.pid, c.hwnd));
            if let Some(h) = before {
                if let Some(c) = self.clients.iter().find(|c| c.hwnd == h) {
                    self.active_id = Some(c.id);
                }
            }
        }
        if ui_changed {
            self.refresh_list();
            if sort_needed {
                self.layout();
            } else {
                self.redraw_host();
            }
        }
        if save_needed {
            self.settings.remember(&self.clients);
            self.save();
        }
    }

    fn manage_rows(&self) -> Vec<dialogs::ManageRow> {
        self.clients
            .iter()
            .map(|c| dialogs::ManageRow {
                id: c.id,
                kind: c.kind,
                name: c.name(),
                pid: c.pid,
                embedded: c.embedded.is_some(),
                failed: c.failed,
            })
            .collect()
    }

    fn manage_summary(&self) -> String {
        let attached = self.clients.iter().filter(|c| c.embedded.is_some()).count();
        let free = self.clients.len().saturating_sub(attached);
        format!("已接入 {attached} 个，独立运行 {free} 个")
    }

    unsafe fn dock_ids(&mut self, ids: &[u64]) -> (usize, usize) {
        let host = self.host;
        let mut first_new = None;
        let mut first_failed = None;
        let mut ok_count = 0usize;
        let mut fail_count = 0usize;
        for &cid in ids {
            let Some(i) = self.index_of(cid) else {
                continue;
            };
            if self.clients[i].embedded.is_some() {
                continue;
            }
            match self.clients[i].attach(host) {
                Ok(()) => {
                    identity::recheck(&mut self.clients[i], Instant::now());
                    ok_count += 1;
                    if first_new.is_none() {
                        first_new = Some(i);
                    }
                }
                Err(_) => {
                    fail_count += 1;
                    if first_failed.is_none() {
                        first_failed = Some(i);
                    }
                }
            }
        }
        if let Some(first) = first_new {
            self.switch_quiet_until = Some(Instant::now() + Duration::from_millis(SWITCH_QUIET_MS));
            self.settings.remember(&self.clients);
            self.save();
            let target = if self.current().is_some_and(|c| c.embedded.is_some()) {
                self.active_index().unwrap_or(first)
            } else {
                first
            };
            for (i, c) in self.clients.iter().enumerate() {
                if i != target {
                    c.deactivate();
                }
            }
            self.tray_targets.refresh_ids();
            self.refresh_list();
            // 保留已接入的当前账号时，select 会跳过布局。先排好新增容器，
            // 否则 FIT_TIMER 会按创建时的 1×1 占位尺寸缩放后台客户端。
            if target != first {
                self.layout();
            }
            self.select(target, true);
        } else if let Some(failed_i) = first_failed {
            self.refresh_list();
            self.select(failed_i, false);
        } else if fail_count > 0 {
            self.refresh_list();
            self.layout();
        }
        if fail_count > 0 && ok_count > 0 {
            self.show_toast(format!("已接入 {ok_count} 个，{fail_count} 个需要重试"));
        } else if fail_count > 0 {
            self.show_toast(format!("{fail_count} 个窗口接入失败，请确认可用后重试"));
        } else if ok_count == 1 {
            if let Some(name) = first_new
                .and_then(|i| self.clients.get(i))
                .map(Client::name)
            {
                self.show_toast(format!("已接入 {name}"));
            }
        } else if ok_count > 1 {
            self.show_toast(format!("已接入 {ok_count} 个窗口"));
        }
        (ok_count, fail_count)
    }

    unsafe fn dock_all(&mut self) {
        self.scan();
        let ids: Vec<u64> = self
            .clients
            .iter()
            .filter(|c| c.embedded.is_none())
            .map(|c| c.id)
            .collect();
        self.dock_ids(&ids);
    }

    unsafe fn dock_by_id(&mut self, id: u64) -> bool {
        let host = self.host;
        let Some(idx) = self.index_of(id) else {
            return false;
        };
        if let Err(msg) = self.clients[idx].attach(host) {
            self.refresh_list();
            self.layout();
            self.show_toast(msg);
            return false;
        }
        identity::recheck(&mut self.clients[idx], Instant::now());
        self.switch_quiet_until = Some(Instant::now() + Duration::from_millis(SWITCH_QUIET_MS));
        self.settings.remember(&self.clients);
        self.save();
        self.refresh_list();
        self.select(idx, true);
        true
    }

    unsafe fn pop_by_id(&mut self, id: u64) -> bool {
        let Some(idx) = self.index_of(id) else {
            return false;
        };
        client::cancel_focus_unread();
        if !self.clients[idx].detach() {
            self.show_toast("窗口未能弹出，请稍后重试");
            return false;
        }
        let name = self.clients[idx].name();
        if !self.modal_open && self.clients[idx].valid() {
            SetForegroundWindow(self.clients[idx].hwnd);
        }
        self.settings.remember(&self.clients);
        self.save();
        self.refresh_list();
        self.layout();
        self.show_toast(format!("已弹出 {name}"));
        true
    }

    unsafe fn locate_by_id(&mut self, id: u64) {
        if let Some(idx) = self.index_of(id) {
            self.clients[idx].activate();
        }
    }

    unsafe fn pin_first_by_id(&mut self, id: u64) {
        if self.only_unread {
            return;
        }
        let Some(idx) = self.index_of(id) else {
            return;
        };
        if idx > 0 {
            let item = self.clients.remove(idx);
            self.clients.insert(0, item);
            self.settings.remember(&self.clients);
            self.save();
            self.refresh_list();
            self.layout();
            self.show_toast("已移到首位");
        }
    }

    unsafe fn sample(&mut self) {
        if self.resizing || self.clients.is_empty() {
            return;
        }
        if let Some(work) = self.deferred_work {
            let pause = badge::pause_guard(Duration::ZERO);
            if pause.is_drained() {
                self.deferred_work = None;
                self.finish_deferred_work(work);
            }
        } else {
            let sync = self.sync_surfaces();
            if sync.deferred {
                self.deferred_work.get_or_insert(DeferredWork::SyncOnly);
                self.schedule_fit_retry(false);
            } else if sync.restored {
                self.layout();
            }
        }
        for i in 0..self.clients.len() {
            self.sync_client_control(i);
        }
        let mut changed = false;
        for c in &mut self.clients {
            if c.embedded.is_none() || !c.valid() {
                continue;
            }
            c.sync_pending_screen_pos();
            if let Some(n) = c.title_count() {
                if c.set_count(n) {
                    changed = true;
                }
            }
        }
        if changed {
            self.update_badges();
        } else {
            self.taskbar_badge.sync(self.host, self.total_unread());
        }
    }

    // Keep a fast, bounded follow-up window for bursts of messages and OCR
    // confirmation. A silent desktop does not need constant DWM readbacks.
    unsafe fn arm_unread_burst(&mut self) {
        if self.unread_burst_until.is_none() {
            SetTimer(self.host, UNREAD_TIMER, UNREAD_BURST_MS, None);
        }
        self.unread_burst_until = Some(Instant::now() + Duration::from_millis(1500));
    }

    // Let the WeChat frame settle. Never restart an armed timer: a stream
    // of accessibility events must not postpone delivery indefinitely.
    unsafe fn hint_unread(&mut self, generation: u64) {
        let delay = self.last_unread_hint.map_or(HINT_COALESCE_MS, |last| {
            HINT_COALESCE_MS.max(120u32.saturating_sub(last.elapsed().as_millis().min(120) as u32))
        });
        if self.unread_hints.is_empty() && SetTimer(self.host, UNREAD_HINT_TIMER, delay, None) == 0
        {
            return; // periodic polling remains available
        }
        if !self.unread_hints.contains(&generation) {
            self.unread_hints.push(generation);
        }
    }

    // Keep the fast path independent of window management, title scans and
    // taskbar updates. One outstanding job per pane is enough.
    unsafe fn request_unread(&self, hinted_only: bool) {
        if self.resizing || self.deferred_work.is_some() {
            return;
        }
        let host_live = IsWindowVisible(self.host) != 0 && IsIconic(self.host) == 0;
        let active_idx = self.active_index();
        let active_input_quiet = self
            .last_pane_input
            .is_some_and(|t| t.elapsed() < Duration::from_millis(900));
        let navigation = self.sampler.source == badge::Source::Navigation;
        let switching = self
            .switch_quiet_until
            .is_some_and(|until| Instant::now() < until);
        for (i, c) in self.clients.iter().enumerate() {
            let Some(e) = &c.embedded else { continue };
            if (hinted_only && !self.unread_hints.contains(&c.generation)) || !c.valid() {
                continue;
            }
            // 用户正在与当前活跃前台窗口交互的 900ms 静默期内跳过其 PrintWindow，后台窗口照常采样。
            if !navigation
                && active_idx == Some(i)
                && host_live
                && !c.parked()
                && active_input_quiet
            {
                continue;
            }
            let is_parked = c.parked();
            if switching && !navigation {
                continue;
            }
            self.sampler.sender.send(badge::Request {
                kind: c.kind,
                hwnd: c.hwnd as usize,
                pid: c.pid,
                pane: e.pane as usize,
                generation: c.generation,
                root: if is_parked { e.surface } else { self.host } as usize,
                allow_rail: navigation
                    && !switching
                    && host_live
                    && !is_parked
                    && active_idx == Some(i),
                tab_health: c.tab_health,
                hinted: hinted_only,
                // A parked surface is isolated from the foreground pane.
                // Keep the switch guard for all on-screen pixel reads.
                allow_full: is_parked || (!navigation && active_idx == Some(i) && host_live),
            });
        }
    }

    unsafe fn client_event(&mut self, event: u32, hwnd: HWND) {
        if hwnd.is_null() {
            return;
        }
        let matched = self.clients.iter().position(|c| {
            c.embedded.is_some() && (c.hwnd == hwnd || IsChild(c.hwnd, hwnd) != 0) && c.valid()
        });
        let Some(i) = matched.or_else(|| {
            if event == self.shell {
                notify::tray_owner(&self.clients, hwnd)
            } else {
                None
            }
        }) else {
            return;
        };
        let c = &mut self.clients[i];
        // 兼容模式下两个微信仍是宿主的子窗。宿主隐藏时，Windows 可能把前台
        // 和焦点交给另一个不可见的微信。这不是用户还原；保留显式的还原事件。
        if matches!(event, EVENT_SYSTEM_FOREGROUND | EVENT_OBJECT_FOCUS)
            && self.settings.low_interference(c.kind)
            && IsWindowVisible(self.host) == 0
        {
            return;
        }
        if event == self.shell || event == EVENT_OBJECT_NAMECHANGE {
            // Hints never count as messages or activate a conversation.
            let generation = c.generation;
            if event == EVENT_OBJECT_NAMECHANGE && c.hwnd == hwnd {
                if let Some(n) = c.title_count() {
                    if c.set_count(n) {
                        self.update_badges();
                    }
                }
            }
            self.hint_unread(generation);
            return;
        }
        if self.modal_open {
            return;
        }
        if matches!(
            event,
            EVENT_SYSTEM_MOVESIZESTART | EVENT_OBJECT_LOCATIONCHANGE
        ) {
            if c.hwnd == hwnd {
                // 0ms 即时响应客户端最大化/最小化按钮，绝不等待 450ms 定时器轮询。
                if IsIconic(c.hwnd) != 0 || IsZoomed(c.hwnd) != 0 {
                    self.sync_client_control(i);
                } else {
                    self.handle_client_drag_event(i, event);
                }
            }
            return;
        }
        if matches!(event, EVENT_SYSTEM_MINIMIZESTART | EVENT_OBJECT_HIDE) {
            if c.hwnd == hwnd {
                self.sync_client_control(i);
            }
            return;
        }
        let self_triggered = self
            .control_guard
            .is_some_and(|t| t.elapsed() < Duration::from_millis(400));
        if event == EVENT_OBJECT_SHOW {
            if c.hwnd != hwnd || self_triggered || c.parked() {
                return;
            }
            if IsWindowVisible(self.host) == 0 || IsIconic(self.host) != 0 {
                let had_pending = self.clients[i].pending.is_some();
                self.show(Some(i));
                if had_pending {
                    self.focus_unread(i, false);
                }
            }
            return;
        }
        if event == EVENT_OBJECT_FOCUS {
            if c.parked() {
                return;
            }
            // 宿主可见且未最小化时，丢弃已隐藏旧账号的滞后焦点事件，防止切到失败/独立页或切号后被旧窗口抢回。
            if IsWindowVisible(self.host) != 0
                && IsIconic(self.host) == 0
                && c.embedded
                    .as_ref()
                    .is_some_and(|e| IsWindowVisible(e.pane) == 0)
            {
                return;
            }
            let mut gui = GUITHREADINFO {
                cbSize: size_of::<GUITHREADINFO>() as _,
                ..Default::default()
            };
            if GetGUIThreadInfo(GetWindowThreadProcessId(hwnd, null_mut()), &mut gui) == 0
                || (gui.hwndFocus != hwnd && IsChild(hwnd, gui.hwndFocus) == 0)
            {
                return;
            }
            if hwnd != c.hwnd {
                c.focus = hwnd;
            }
            if self.active_index() == Some(i)
                && IsIconic(self.host) == 0
                && IsWindowVisible(self.host) != 0
            {
                self.last_pane_input = Some(Instant::now());
                return;
            }
        }
        if self_triggered {
            return;
        }
        let host_hidden_or_min = IsWindowVisible(self.host) == 0 || IsIconic(self.host) != 0;
        if host_hidden_or_min || self.active_index() != Some(i) {
            let had_pending = self.clients[i].pending.is_some();
            self.show(Some(i));
            if had_pending {
                self.focus_unread(i, false);
            }
        }
    }

    unsafe fn handle_client_drag_event(&mut self, i: usize, event: u32) {
        if self.resizing
            || self.modal_open
            || IsWindowVisible(self.host) == 0
            || IsIconic(self.host) != 0
            || self.active_index() != Some(i)
        {
            return;
        }
        if self.client_drag.is_some() {
            if let Some(c) = self.clients.get(i) {
                c.cancel_drag_and_fit();
            }
            return;
        }
        let Some(c) = self.clients.get(i) else {
            return;
        };
        if c.parked() {
            return;
        }
        let down = primary_mouse_down();
        if !down {
            return;
        }
        if self
            .control_guard
            .is_some_and(|t| t.elapsed() < Duration::from_millis(300))
        {
            return;
        }
        let mut pt = POINT::default();
        GetCursorPos(&mut pt);
        let mut hr = RECT::default();
        GetWindowRect(self.host, &mut hr);
        let dpi = GetDpiForWindow(self.host).max(96) as i32;
        let offset = c.move_offset();
        // 仅当客户端已产生真实平移（>= 3px）才接管为宿主整体移动，避免双击顶部栏时微抖被拦截吞掉第二次点击。
        let triggered = match event {
            EVENT_OBJECT_LOCATIONCHANGE => {
                offset.is_some_and(|(dx, dy)| dx.abs() >= 3 || dy.abs() >= 3)
                    && c.embedded.as_ref().is_some_and(|e| {
                        let mut pr = RECT::default();
                        GetWindowRect(e.pane, &mut pr) != 0 && PtInRect(&pr, pt) != 0
                    })
            }
            EVENT_SYSTEM_MOVESIZESTART => {
                let edge = ui::scale(8, dpi);
                let on_resize_edge = IsZoomed(self.host) == 0
                    && (pt.x <= hr.left + edge
                        || pt.x >= hr.right - edge
                        || pt.y <= hr.top + edge
                        || pt.y >= hr.bottom - edge);
                !on_resize_edge && offset.is_some_and(|(dx, dy)| dx.abs() >= 3 || dy.abs() >= 3)
            }
            _ => false,
        };
        if !triggered {
            return;
        }
        let hwnd = c.hwnd;
        c.cancel_drag_and_fit();

        if IsZoomed(self.host) != 0 {
            let ratio =
                ((pt.x - hr.left) as f32 / (hr.right - hr.left).max(1) as f32).clamp(0.1, 0.9);
            ShowWindow(self.host, SW_RESTORE);
            let mut rr = RECT::default();
            GetWindowRect(self.host, &mut rr);
            let rw = rr.right - rr.left;
            let nx = pt.x - (rw as f32 * ratio).round() as i32;
            let ny = pt.y - ui::scale(18, dpi);
            SetWindowPos(
                self.host,
                null_mut(),
                nx,
                ny,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            self.layout_inner(false);
            GetWindowRect(self.host, &mut hr);
        } else if let Some((dx, dy)) = offset {
            let nx = hr.left + dx;
            let ny = hr.top + dy;
            SetWindowPos(
                self.host,
                null_mut(),
                nx,
                ny,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            hr.left = nx;
            hr.top = ny;
        }

        let start_host = POINT {
            x: hr.left,
            y: hr.top,
        };
        self.client_drag = Some(ClientDrag {
            hwnd,
            start_cursor: pt,
            start_host,
            last_host: start_host,
        });
        client::set_pane_client_drag(true);
        badge::set_paused(true);
        SetCapture(self.host);
        SetTimer(self.host, CLIENT_DRAG_TIMER, 8, None);
    }

    unsafe fn finish_client_drag(&mut self) {
        let Some(drag) = self.client_drag.take() else {
            return;
        };
        KillTimer(self.host, CLIENT_DRAG_TIMER);
        if GetCapture() == self.host {
            ReleaseCapture();
        }
        client::set_pane_client_drag(false);
        badge::set_paused(false);
        if let Some(c) = self.clients.iter().find(|c| c.hwnd == drag.hwnd) {
            c.fit_child();
        }
        self.sync_client_positions();
        self.save_window_rect();
    }

    unsafe fn tick_client_drag(&mut self) {
        let Some(mut drag) = self.client_drag.take() else {
            KillTimer(self.host, CLIENT_DRAG_TIMER);
            return;
        };
        if !primary_mouse_down()
            || IsWindowVisible(self.host) == 0
            || IsIconic(self.host) != 0
            || self.modal_open
        {
            self.client_drag = Some(drag);
            self.finish_client_drag();
            return;
        }
        if GetCapture() != self.host {
            SetCapture(self.host);
        }
        let mut pt = POINT::default();
        GetCursorPos(&mut pt);
        let nx = drag.start_host.x + (pt.x - drag.start_cursor.x);
        let ny = drag.start_host.y + (pt.y - drag.start_cursor.y);
        if nx != drag.last_host.x || ny != drag.last_host.y {
            SetWindowPos(
                self.host,
                null_mut(),
                nx,
                ny,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            drag.last_host = POINT { x: nx, y: ny };
        }
        if let Some(c) = self.clients.iter().find(|c| c.hwnd == drag.hwnd) {
            if c.move_offset().is_some() {
                c.cancel_drag_and_fit();
            }
        }
        self.client_drag = Some(drag);
    }

    unsafe fn focus_clicked_pane(&mut self, pane: HWND) {
        if self.modal_open || IsIconic(self.host) != 0 || IsWindowVisible(self.host) == 0 {
            return;
        }
        let Some(i) = self.active_index() else { return };
        let c = &mut self.clients[i];
        if !c.embedded.as_ref().is_some_and(|e| e.pane == pane)
            || c.parked()
            || IsWindowVisible(pane) == 0
        {
            return;
        }
        let had_focus = std::mem::take(&mut self.keyboard_focus);
        // Interaction acknowledges the alert, not any conversation. Keep
        // source badges and alerts belonging to other accounts intact.
        if c.pending.take().is_some() {
            self.update_badges();
        } else if had_focus {
            self.redraw_host();
        }
        self.focus_current_client(false);
    }

    unsafe fn handle_pane_input(&mut self, pane: HWND) {
        client::cancel_focus_unread();
        self.last_pane_input = Some(Instant::now());
        self.last_pane_click = None;
        self.focus_clicked_pane(pane);
    }

    unsafe fn handle_pane_click(&mut self, pane: HWND, lp: isize) {
        // 第一时间取消挂起中的 UIA FocusUnread 并刷新前台交互静默期，绝不抢点或阻塞用户对话点击。
        client::cancel_focus_unread();
        self.last_pane_input = Some(Instant::now());
        self.focus_clicked_pane(pane);
        if self.resizing
            || self.modal_open
            || self.client_drag.is_some()
            || IsWindowVisible(self.host) == 0
            || IsIconic(self.host) != 0
        {
            return;
        }
        let Some(target_hwnd) = self
            .current()
            .filter(|c| {
                c.embedded.as_ref().is_some_and(|e| e.pane == pane) && c.valid() && !c.parked()
            })
            .map(|c| c.hwnd)
        else {
            return;
        };
        let pt = POINT {
            x: (lp & 0xffff) as i16 as i32,
            y: ((lp >> 16) & 0xffff) as i16 as i32,
        };
        let dpi = GetDpiForWindow(pane).max(96) as i32;
        if pt.y < 0 || pt.y > ui::scale(64, dpi) {
            self.last_pane_click = None;
            return;
        }
        let now = GetTickCount64();
        let is_dbl = self
            .last_pane_click
            .is_some_and(|(prev_pane, prev_pt, prev_t)| {
                prev_pane == pane
                    && now.saturating_sub(prev_t) <= GetDoubleClickTime().max(200) as u64
                    && (pt.x - prev_pt.x).abs() <= (GetSystemMetrics(SM_CXDOUBLECLK) / 2).max(4)
                    && (pt.y - prev_pt.y).abs() <= (GetSystemMetrics(SM_CYDOUBLECLK) / 2).max(4)
            });
        if !is_dbl {
            self.last_pane_click = Some((pane, pt, now));
            return;
        }
        self.last_pane_click = None;
        let mut screen_pt = pt;
        if ClientToScreen(pane, &mut screen_pt) == 0 {
            return;
        }
        let screen_lp =
            ((screen_pt.y as u16 as usize) << 16 | (screen_pt.x as u16 as usize)) as isize;
        let mut ht = 0usize;
        let ok = SendMessageTimeoutW(
            target_hwnd,
            WM_NCHITTEST,
            0,
            screen_lp,
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            30,
            &mut ht,
        ) != 0;
        if ok && ht == HTCAPTION as usize {
            SetTimer(self.host, DBLCLK_MAX_TIMER, 45, None);
        }
    }

    unsafe fn finish_pane_dblclk_maximize(&mut self) {
        KillTimer(self.host, DBLCLK_MAX_TIMER);
        if self.resizing
            || self.modal_open
            || self.client_drag.is_some()
            || IsWindowVisible(self.host) == 0
            || IsIconic(self.host) != 0
        {
            return;
        }
        // 若客户端原生 WS_MAXIMIZEBOX 通路已在 45ms 内触发最大化/还原，直接让位绝不双重切换。
        if self
            .control_guard
            .is_some_and(|t| t.elapsed() < Duration::from_millis(300))
        {
            return;
        }
        if self
            .current()
            .is_some_and(|c| c.valid() && IsZoomed(c.hwnd) != 0)
        {
            return;
        }
        self.control_guard = Some(Instant::now());
        ShowWindow(
            self.host,
            if IsZoomed(self.host) != 0 {
                SW_RESTORE
            } else {
                SW_MAXIMIZE
            },
        );
    }

    unsafe fn focus_unread(&self, i: usize, after_current: bool) {
        if let Some(c) = self.clients.get(i).filter(|c| c.valid()) {
            if self.settings.low_interference(c.kind) {
                return;
            }
            if let Some(e) = &c.embedded {
                let cancel_gen = client::cancel_focus_unread();
                let _ = self.account_tx.try_send(client::UiaRequest::FocusUnread {
                    hwnd: c.hwnd as usize,
                    pid: c.pid,
                    generation: c.generation,
                    cancel_gen,
                    kind: c.kind,
                    pane: e.pane as usize,
                    after_current,
                });
            }
        }
    }

    unsafe fn open_from_tray(&mut self, explicit_unread: bool) {
        let target = self.pending().or_else(|| self.best_unread());
        self.show(target);
        if let Some(i) = target {
            self.focus_unread(i, false);
        } else if explicit_unread {
            self.show_toast("当前没有未读消息");
        }
    }

    unsafe fn next_unread_account_after(&mut self, start_idx: Option<usize>) {
        let attached: Vec<usize> = self
            .clients
            .iter()
            .enumerate()
            .filter(|(_, c)| c.embedded.is_some() && c.unread() && c.valid())
            .map(|(i, _)| i)
            .collect();
        if attached.is_empty() {
            self.show_toast("所有未读消息都看完了");
            return;
        }
        let next = match start_idx {
            Some(cur) => attached
                .iter()
                .copied()
                .find(|&i| i > cur)
                .unwrap_or(attached[0]),
            None => attached[0],
        };
        let switching_account = Some(next) != start_idx;
        if switching_account {
            self.select(next, true);
            self.focus_unread(next, false);
        } else {
            if self.settings.wechat_compat {
                self.show_toast("只有当前账号有未读，请在微信会话列表查看");
            } else {
                self.focus_unread(next, false);
            }
        }
    }

    unsafe fn trigger_next_unread(&mut self) {
        let has_any = self
            .clients
            .iter()
            .any(|c| c.embedded.is_some() && c.unread() && c.valid());
        if !has_any {
            self.show_toast("所有未读消息都看完了");
            return;
        }
        if let Some(cur) = self.active_index() {
            let c = &self.clients[cur];
            // 兼容模式只读取导航标签，直接轮换账号，不点击聊天。
            if !self.settings.low_interference(c.kind)
                && c.embedded.is_some()
                && c.unread()
                && c.valid()
            {
                self.focus_unread(cur, true);
                return;
            }
            self.next_unread_account_after(Some(cur));
        } else {
            self.next_unread_account_after(None);
        }
    }

    unsafe fn show(&mut self, target: Option<usize>) {
        self.keyboard_focus = false;
        client::cancel_focus_unread();
        KillTimer(self.host, PARK_TIMER);
        if let Some(i) = target.filter(|&i| i < self.clients.len()) {
            if IsWindowVisible(self.host) != 0
                && IsIconic(self.host) == 0
                && self.active_index() != Some(i)
            {
                SetForegroundWindow(self.host);
                self.select(i, true);
                return;
            }
            if self.active_index() != Some(i) {
                if let Some(old) = self.active_index().and_then(|p| self.clients.get(p)) {
                    self.deactivate_client_to_host(old);
                }
                self.switch_quiet_until =
                    Some(Instant::now() + Duration::from_millis(SWITCH_QUIET_MS));
            }
            self.active_id = Some(self.clients[i].id);
            self.focused_id = Some(self.clients[i].id);
            self.sync_render();
        }
        if let Some(idx) = self.active_index() {
            if self.clients[idx].embedded.is_some() {
                self.clients[idx].acknowledge();
                self.update_badges();
            }
        }
        ShowWindow(
            self.host,
            if IsIconic(self.host) != 0 {
                SW_RESTORE
            } else {
                SW_SHOW
            },
        );
        SetForegroundWindow(self.host);
        self.layout();
        if let Some(idx) = self.active_index() {
            if self.clients[idx].embedded.is_some() {
                self.clients[idx].activate();
                self.update_badges();
                return;
            }
        }
        SetFocus(self.host);
    }

    unsafe fn release(&mut self) -> bool {
        client::cancel_focus_unread();
        // Check every client first: a stalled B must not leave A half-released.
        if self.clients.iter().any(|c| !c.can_detach()) {
            self.show_toast("微信暂时无响应，已取消退出，请稍后重试");
            return false;
        }
        let mut ok = true;
        for c in &mut self.clients {
            ok &= c.detach();
        }
        if !ok {
            self.refresh_list();
            self.layout();
            self.show_toast("有窗口尚未恢复，已取消退出。请等应用响应后重试");
        }
        ok
    }

    unsafe fn theme(&mut self) {
        self.dark = self.settings.dark();
        client::set_pane_theme(self.dark);
        desktop::title_style(self.host, self.dark);
        self.sync_render();
        for c in &self.clients {
            if let Some(e) = &c.embedded {
                InvalidateRect(e.pane, null(), 1);
            }
        }
        RedrawWindow(
            self.host,
            null(),
            null_mut(),
            RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN,
        );
    }

    unsafe fn activate_hit(&mut self, hit: ui::Hit) {
        match hit {
            ui::Hit::Fold => self.toggle_sidebar(),
            ui::Hit::Account(vis_i) => {
                let vis = self.visible_indices();
                if let Some(&idx) = vis.get(vis_i) {
                    self.select_account(idx);
                }
            }
            ui::Hit::NoUnreadReset => {
                self.only_unread = false;
                self.redraw_host();
            }
            ui::Hit::Add => self.queue_modal(PendingModal::AddDialog),
            ui::Hit::Filter => {
                self.only_unread = !self.only_unread;
                self.redraw_host();
            }
            ui::Hit::NextUnread => self.command(ui::NEXT_UNREAD, 0),
            ui::Hit::Settings => self.queue_modal(PendingModal::SettingsDialog),
            ui::Hit::WinMin => {
                ShowWindow(self.host, SW_MINIMIZE);
            }
            ui::Hit::WinMax => {
                ShowWindow(
                    self.host,
                    if IsZoomed(self.host) != 0 {
                        SW_RESTORE
                    } else {
                        SW_MAXIMIZE
                    },
                );
            }
            ui::Hit::WinClose => {
                PostMessageW(self.host, WM_CLOSE, 0, 0);
            }
            ui::Hit::HeroPrimary => {
                if self.current().is_some() {
                    if let Some(id) = self.active_id {
                        self.dock_by_id(id);
                    }
                } else {
                    self.queue_modal(PendingModal::AddDialog);
                }
            }
            ui::Hit::HeroSecondary => {
                if self.current().is_some() {
                    self.dock_all();
                } else {
                    self.scan();
                }
            }
            ui::Hit::HeroLink => {
                if let Some(id) = self.active_id {
                    self.locate_by_id(id);
                }
            }
            ui::Hit::None | ui::Hit::Caption => {}
        }
    }

    unsafe fn command(&mut self, id: usize, _code: u32) {
        let host = self.host;
        match id {
            ui::TOGGLE_SIDE => self.toggle_sidebar(),
            ui::DOCK_ALL => self.dock_all(),
            ui::LAUNCH => self.queue_modal(PendingModal::AddDialog),
            ui::SCAN => self.scan(),
            ui::MENU => self.queue_modal(PendingModal::SettingsDialog),
            ui::MANAGE_WINDOWS => self.queue_modal(PendingModal::ManageDialog),
            ui::SHORTCUTS => self.queue_modal(PendingModal::ShortcutsDialog),
            ui::NOTE => {
                if let Some(cid) = self.visible_note_target() {
                    self.queue_modal(PendingModal::RenameAccount(cid));
                }
            }
            ui::LOCATE => {
                if let Some(cid) = self.active_id {
                    self.locate_by_id(cid);
                }
            }
            ui::DOCK => {
                if let Some(cid) = self.active_id {
                    self.dock_by_id(cid);
                }
            }
            ui::POP => {
                if let Some(cid) = self.active_id {
                    self.pop_by_id(cid);
                }
            }
            ui::PIN_FIRST => {
                if let Some(cid) = self.focused_id.or(self.active_id) {
                    self.pin_first_by_id(cid);
                }
            }
            ui::FILTER_UNREAD => {
                self.only_unread = !self.only_unread;
                self.redraw_host();
                self.show_toast(if self.only_unread {
                    "仅显示有未读的账号"
                } else {
                    "已显示全部账号"
                });
            }
            ui::NEXT_UNREAD => self.trigger_next_unread(),
            ui::WIN_MIN => {
                ShowWindow(host, SW_MINIMIZE);
            }
            ui::WIN_MAX => {
                ShowWindow(
                    host,
                    if IsZoomed(host) != 0 {
                        SW_RESTORE
                    } else {
                        SW_MAXIMIZE
                    },
                );
            }
            ui::WIN_CLOSE => {
                PostMessageW(host, WM_CLOSE, 0, 0);
            }
            desktop::OPEN => self.open_from_tray(false),
            desktop::RESTORE_NORMAL => self.show(None),
            desktop::OPEN_UNREAD => self.open_from_tray(true),
            desktop::EXIT => {
                self.save_window_rect();
                if self.release() {
                    self.cancel_update_download();
                    DeregisterShellHookWindow(host);
                    self.pulse.sync(host, false);
                    self.pulse.sync_attention(host, false);
                    self.taskbar_badge.sync(host, 0);
                    if self.tray {
                        desktop::tray(host, NIM_DELETE, 0, self.pulse.icon());
                    }
                    DestroyWindow(host);
                }
            }
            desktop::AUTOSTART => self.queue_modal(PendingModal::ConfirmStartup),
            desktop::SYSTEM..=desktop::DARK => {
                self.settings.theme = id;
                self.theme();
                self.save();
            }
            _ => (),
        }
    }

    fn tab_stops(&self) -> Vec<ui::Hit> {
        let mut stops = vec![ui::Hit::Fold];
        let vis = self.visible_indices();
        if !vis.is_empty() {
            let focus_vis = self
                .focused_id
                .and_then(|fid| vis.iter().position(|&i| self.clients[i].id == fid))
                .unwrap_or(0);
            stops.push(ui::Hit::Account(focus_vis));
        } else if self.only_unread {
            stops.push(ui::Hit::NoUnreadReset);
        }
        stops.push(ui::Hit::Add);
        stops.push(ui::Hit::Filter);
        stops.push(ui::Hit::NextUnread);
        stops.push(ui::Hit::Settings);
        if self.current().is_none_or(|c| c.embedded.is_none()) {
            stops.push(ui::Hit::HeroPrimary);
            if self.current().is_none()
                || self.clients.iter().filter(|c| c.embedded.is_none()).count() > 1
            {
                stops.push(ui::Hit::HeroSecondary);
            }
            if self.current().is_some() {
                stops.push(ui::Hit::HeroLink);
            }
        }
        stops
    }

    unsafe fn handle_keydown(&mut self, vk: u16) -> bool {
        let ctrl = GetKeyState(VK_CONTROL as i32) < 0;
        let shift = GetKeyState(VK_SHIFT as i32) < 0;
        let alt = GetKeyState(VK_MENU as i32) < 0;
        if alt {
            match vk {
                0x42 /* 'B' */ => {
                    self.toggle_sidebar();
                    return true;
                }
                0x55 /* 'U' */ => {
                    self.command(ui::FILTER_UNREAD, 0);
                    return true;
                }
                VK_DOWN => {
                    self.command(ui::NEXT_UNREAD, 0);
                    return true;
                }
                _ => {}
            }
        }
        match vk {
            VK_TAB => {
                self.keyboard_focus = true;
                let stops = self.tab_stops();
                if let Some(pos) = stops.iter().position(|&h| h == self.focus) {
                    let next = if shift {
                        (pos + stops.len() - 1) % stops.len()
                    } else {
                        (pos + 1) % stops.len()
                    };
                    self.focus = stops[next];
                } else if let Some(&first) = stops.first() {
                    self.focus = first;
                }
                if let ui::Hit::Account(row) = self.focus {
                    if let Some(&i) = self.visible_indices().get(row) {
                        self.focused_id = Some(self.clients[i].id);
                        self.ensure_visible_row(row);
                    }
                }
                self.redraw_host();
                true
            }
            VK_UP | VK_DOWN => {
                self.keyboard_focus = true;
                let vis = self.visible_indices();
                if vis.is_empty() {
                    return false;
                }
                let cur_vis = match self.focus {
                    ui::Hit::Account(i) if i < vis.len() => i,
                    _ => self
                        .focused_id
                        .and_then(|fid| vis.iter().position(|&idx| self.clients[idx].id == fid))
                        .unwrap_or(0),
                };
                let next_vis = if vk == VK_UP {
                    cur_vis.saturating_sub(1)
                } else {
                    (cur_vis + 1).min(vis.len() - 1)
                };
                if ctrl && !self.only_unread && next_vis != cur_vis {
                    let from = vis[cur_vis];
                    let to = vis[next_vis];
                    let item = self.clients.remove(from);
                    let id = item.id;
                    self.clients.insert(to, item);
                    self.focused_id = Some(id);
                    self.focus = ui::Hit::Account(next_vis);
                    self.ensure_visible_row(next_vis);
                    self.update_hover_card();
                    self.settings.remember(&self.clients);
                    self.save();
                    self.refresh_list();
                    self.layout();
                    return true;
                }
                // 方向键仅移动焦点，绝不自动切换当前账号！
                self.focused_id = Some(self.clients[vis[next_vis]].id);
                self.focus = ui::Hit::Account(next_vis);
                self.ensure_visible_row(next_vis);
                self.redraw_host();
                self.update_hover_card();
                true
            }
            VK_RETURN | VK_SPACE => {
                self.keyboard_focus = true;
                let target = self.focus;
                self.activate_hit(target);
                true
            }
            VK_F2 => {
                if let Some(cid) = self.visible_note_target() {
                    self.queue_modal(PendingModal::RenameAccount(cid));
                    return true;
                }
                false
            }
            VK_F5 => {
                self.scan();
                true
            }
            VK_F10 if shift => {
                if let ui::Hit::Account(vis_i) = self.focus {
                    let vis = self.visible_indices();
                    if let Some(&idx) = vis.get(vis_i) {
                        let cid = self.clients[idx].id;
                        let anchor = self.screen_rect_for(ui::Hit::Account(vis_i));
                        self.queue_modal(PendingModal::AccountMenu(cid, anchor));
                        return true;
                    }
                }
                false
            }
            VK_ESCAPE if self.drag_start.is_some() => {
                self.drag_start = None;
                self.drag_active = None;
                self.release_press();
                if GetCapture() == self.host {
                    ReleaseCapture();
                }
                self.redraw_host();
                true
            }
            VK_ESCAPE => {
                if self.keyboard_focus {
                    self.keyboard_focus = false;
                    self.redraw_host();
                    self.focus_current_client(true);
                    return true;
                }
                false
            }
            _ => false,
        }
    }

    unsafe fn hit_at_lparam(&self, lp: isize) -> ui::Hit {
        let hit = |l: &ui::Layout| {
            let x = (lp & 0xffff) as i16 as f32 * 96.0 / l.dpi as f32;
            let y = ((lp >> 16) & 0xffff) as i16 as f32 * 96.0 / l.dpi as f32;
            l.hit_test_dip(x, y)
        };
        RENDER
            .with(|cell| {
                let state = cell.try_borrow().ok()?;
                let l = &state.as_ref()?.layout;
                (l.dpi > 0).then(|| hit(l))
            })
            .unwrap_or_else(|| hit(&self.current_layout()))
    }

    unsafe fn close_host(&mut self, from_escape: bool) {
        let w = self.host;
        wechat_escape::release(w);
        self.save_window_rect();
        self.pulse.sync_attention(w, false);
        if self.tray && desktop::tray(w, NIM_MODIFY, self.unread(), self.pulse.icon()) {
            self.clear_toast();
            if GetFocus() != w {
                SetFocus(w);
            }
            self.deactivate_all();
            ShowWindow(w, SW_HIDE);
        } else if from_escape {
            // Esc must never exit, even if Explorer is restarting.
            ShowWindow(w, SW_MINIMIZE);
        } else {
            self.command(desktop::EXIT, 0);
        }
    }

    unsafe fn event(&mut self, m: u32, wp: usize, lp: isize) -> Option<isize> {
        let w = self.host;
        if self.modal_open {
            if matches!(
                m,
                client::NEXT_UNREAD_MISS
                    | WM_LBUTTONDOWN
                    | WM_LBUTTONUP
                    | WM_LBUTTONDBLCLK
                    | WM_RBUTTONUP
                    | WM_KEYDOWN
                    | WM_SYSKEYDOWN
            ) || (m == desktop::TRAY && !tray_requests_foreground(lp as u32))
            {
                return Some(0);
            }
            if m == WM_TIMER && wp == notify::TRAY_INPUT {
                self.native_click = notify::NativeClick::default();
                return Some(0);
            }
            if matches!(m, WM_CLOSE | desktop::TRAY)
                || (m == WM_COMMAND
                    && matches!(
                        wp & 0xffff,
                        desktop::OPEN
                            | desktop::OPEN_UNREAD
                            | desktop::RESTORE_NORMAL
                            | desktop::EXIT
                    ))
            {
                let popup = GetLastActivePopup(w);
                if popup != w && !popup.is_null() {
                    SetForegroundWindow(popup);
                }
                return Some(0);
            }
        }
        match m {
            WM_COMMAND => self.command(wp & 0xffff, (wp >> 16) as u32),
            #[cfg(feature = "desktop-tests")]
            ui::SELECT => self.select_account(wp),
            #[cfg(feature = "desktop-tests")]
            ui::MOVE => {
                let to = lp as usize;
                if !self.only_unread
                    && wp < self.clients.len()
                    && to < self.clients.len()
                    && wp != to
                {
                    let item = self.clients.remove(wp);
                    let id = item.id;
                    self.clients.insert(to, item);
                    self.active_id = Some(id);
                    self.focused_id = Some(id);
                    self.settings.remember(&self.clients);
                    self.save();
                    self.refresh_list();
                    self.layout();
                }
            }
            #[cfg(feature = "desktop-tests")]
            ui::QUERY_STATE => {
                let vis = self.visible_indices();
                let res = match wp {
                    0 => vis.len() as isize,
                    1 => self.active_index().map_or(-1, |i| i as isize),
                    2 => self
                        .focused_id
                        .and_then(|fid| vis.iter().position(|&i| self.clients[i].id == fid))
                        .map_or(-1, |i| i as isize),
                    3 => self.clients.len() as isize,
                    4 => {
                        (self.settings.collapsed as isize)
                            | ((self.only_unread as isize) << 1)
                            | ((self.dark as isize) << 2)
                            | ((self.toast.is_some() as isize) << 3)
                    }
                    5 => self.current_layout().side_px as isize,
                    6 => self.current_layout().embed.top as isize,
                    7 => vis
                        .get(lp as usize)
                        .map_or(0, |&i| self.clients[i].hwnd as isize),
                    // Report row state without exposing image data or any message text.
                    8 => vis.get(lp as usize).map_or(0, |&i| {
                        let c = &self.clients[i];
                        (c.account_avatar.is_some() as isize) | ((c.unread() as isize) << 1)
                    }),
                    9 => vis
                        .get(lp as usize)
                        .map_or(0, |&i| self.clients[i].unread_count() as isize),
                    _ => 0,
                };
                return Some(res);
            }
            #[cfg(feature = "desktop-tests")]
            ui::QUERY_HIT_POINT => {
                let hit = match wp {
                    0 => ui::Hit::Fold,
                    1 => ui::Hit::Account(lp as usize),
                    2 => ui::Hit::Add,
                    3 => ui::Hit::Filter,
                    4 => ui::Hit::NextUnread,
                    5 => ui::Hit::Settings,
                    6 => ui::Hit::WinMin,
                    7 => ui::Hit::WinMax,
                    8 => ui::Hit::WinClose,
                    9 => ui::Hit::HeroPrimary,
                    10 => ui::Hit::HeroSecondary,
                    11 => ui::Hit::HeroLink,
                    _ => ui::Hit::None,
                };
                let l = self.current_layout();
                if let Some(r) = l.hit_rect(hit) {
                    let px_r = ui::dip_to_px_rect(r, l.dpi);
                    let cx = (px_r.left + px_r.right) / 2;
                    let cy = (px_r.top + px_r.bottom) / 2;
                    return Some((((cy as u16) as isize) << 16) | ((cx as u16) as isize));
                }
                return Some(-1);
            }
            #[cfg(feature = "desktop-tests")]
            ui::QUERY_ITEM_CHAR => {
                let vis = self.visible_indices();
                let Some(&idx) = vis.get(wp) else {
                    return Some(0);
                };
                let name = self.clients[idx].name();
                let code = name.encode_utf16().nth(lp as usize).unwrap_or(0);
                return Some(code as isize);
            }
            WM_MOUSEMOVE => {
                if self.client_drag.is_some() {
                    self.tick_client_drag();
                    return Some(0);
                }
                let mut ev = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: w,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut ev);
                let hit = self.hit_at_lparam(lp);
                if let Some((drag_id, start_pt, _)) = self.drag_start {
                    if GetCapture() == w && !self.only_unread {
                        let pt = POINT {
                            x: (lp & 0xffff) as i16 as i32,
                            y: ((lp >> 16) & 0xffff) as i16 as i32,
                        };
                        if (pt.x - start_pt.x).abs() > 4 || (pt.y - start_pt.y).abs() > 4 {
                            let next = match hit {
                                ui::Hit::Account(target) => Some((drag_id, target)),
                                _ => None,
                            };
                            if self.drag_active != next {
                                self.drag_active = next;
                                self.redraw_feedback();
                            }
                        }
                        return Some(0);
                    }
                }
                if self.hover != hit {
                    self.hover = hit;
                    if matches!(hit, ui::Hit::Account(_)) || !self.tile_scales.is_empty() {
                        self.start_anim();
                    }
                    self.redraw_feedback();
                    self.update_hover_card();
                }
            }
            WM_MOUSELEAVE => {
                self.hover_card.hide();
                if self.hover != ui::Hit::None {
                    self.hover = ui::Hit::None;
                    if !self.tile_scales.is_empty() {
                        self.start_anim();
                    }
                    self.redraw_feedback();
                }
            }
            WM_NCMOUSEMOVE => {
                let mut ev = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE | TME_NONCLIENT,
                    hwndTrack: w,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut ev);
                let next_hover = if wp == HTMAXBUTTON as usize {
                    ui::Hit::WinMax
                } else {
                    ui::Hit::None
                };
                if self.hover != next_hover {
                    self.hover = next_hover;
                    self.redraw_host();
                }
                return None;
            }
            WM_NCMOUSELEAVE => {
                if self.hover == ui::Hit::WinMax || self.pressed == ui::Hit::WinMax {
                    self.hover = ui::Hit::None;
                    self.pressed = ui::Hit::None;
                    self.redraw_host();
                }
                return None;
            }
            WM_NCLBUTTONDOWN if wp == HTMAXBUTTON as usize => {
                self.pressed = ui::Hit::WinMax;
                self.redraw_host();
                return Some(0);
            }
            WM_NCLBUTTONUP if wp == HTMAXBUTTON as usize => {
                let was_max = self.pressed == ui::Hit::WinMax;
                self.pressed = ui::Hit::None;
                self.redraw_host();
                if was_max {
                    self.activate_hit(ui::Hit::WinMax);
                }
                return Some(0);
            }
            WM_NCLBUTTONDBLCLK if wp == HTCAPTION as usize => {
                ShowWindow(
                    w,
                    if IsZoomed(w) != 0 {
                        SW_RESTORE
                    } else {
                        SW_MAXIMIZE
                    },
                );
                return Some(0);
            }
            WM_NCRBUTTONUP if wp == HTCAPTION as usize => {
                let x = (lp & 0xffff) as i16 as i32;
                let y = ((lp >> 16) & 0xffff) as i16 as i32;
                let sys = GetSystemMenu(w, 0);
                if !sys.is_null() {
                    let zoomed = IsZoomed(w) != 0;
                    EnableMenuItem(sys, SC_RESTORE, if zoomed { MF_ENABLED } else { MF_GRAYED });
                    EnableMenuItem(
                        sys,
                        SC_MAXIMIZE,
                        if zoomed { MF_GRAYED } else { MF_ENABLED },
                    );
                    EnableMenuItem(sys, SC_SIZE, if zoomed { MF_GRAYED } else { MF_ENABLED });
                    EnableMenuItem(sys, SC_MOVE, if zoomed { MF_GRAYED } else { MF_ENABLED });
                    let cmd =
                        TrackPopupMenu(sys, TPM_RETURNCMD | TPM_RIGHTBUTTON, x, y, 0, w, null());
                    if cmd != 0 {
                        PostMessageW(w, WM_SYSCOMMAND, cmd as usize, 0);
                    }
                }
                return Some(0);
            }
            WM_LBUTTONDOWN => {
                self.keyboard_focus = false;
                self.hover_card.hide();
                let hit = self.hit_at_lparam(lp);
                self.pressed = hit;
                if matches!(hit, ui::Hit::Account(_)) {
                    self.start_anim();
                }
                if let ui::Hit::Account(vis_i) = hit {
                    let vis = self.visible_indices();
                    if let Some(&idx) = vis.get(vis_i) {
                        let pt = POINT {
                            x: (lp & 0xffff) as i16 as i32,
                            y: ((lp >> 16) & 0xffff) as i16 as i32,
                        };
                        self.drag_start = Some((self.clients[idx].id, pt, vis_i));
                        SetCapture(w);
                    }
                } else if hit != ui::Hit::None && hit != ui::Hit::Caption {
                    SetCapture(w);
                }
                self.redraw_feedback();
            }
            WM_LBUTTONUP => {
                if self.client_drag.is_some() {
                    self.finish_client_drag();
                    return Some(0);
                }
                let hit = self.hit_at_lparam(lp);
                let pressed = self.release_press();
                let drag_start = self.drag_start.take();
                let drag_active = self.drag_active.take();
                if GetCapture() == w {
                    ReleaseCapture();
                }
                if let Some((drag_id, target_vis)) = drag_active {
                    if hit != ui::Hit::Account(target_vis) {
                        self.redraw_host();
                        return Some(0);
                    }
                    let vis = self.visible_indices();
                    if !self.only_unread {
                        if let (Some(from_idx), Some(&to_idx)) =
                            (self.index_of(drag_id), vis.get(target_vis))
                        {
                            if from_idx != to_idx {
                                let item = self.clients.remove(from_idx);
                                self.clients.insert(to_idx, item);
                                self.active_id = Some(drag_id);
                                self.focused_id = Some(drag_id);
                                self.settings.remember(&self.clients);
                                self.save();
                                self.refresh_list();
                                self.layout();
                                return Some(0);
                            }
                        }
                    }
                    self.redraw_host();
                    return Some(0);
                }
                if let Some((drag_id, _, start)) = drag_start {
                    if hit == ui::Hit::Account(start) {
                        if let Some(idx) = self.index_of(drag_id) {
                            self.select_account(idx);
                            return Some(0);
                        }
                    }
                }
                if pressed == hit && hit != ui::Hit::None && hit != ui::Hit::Caption {
                    // An explicit sidebar control click gives keyboard users a
                    // way back from the embedded WeChat input queue.
                    if matches!(hit, ui::Hit::Filter | ui::Hit::NoUnreadReset) {
                        self.focus = hit;
                        self.keyboard_focus = true;
                        SetFocus(w);
                    }
                    self.activate_hit(hit);
                } else {
                    self.redraw_host();
                }
            }
            WM_LBUTTONDBLCLK => {
                let hit = self.hit_at_lparam(lp);
                if let ui::Hit::Account(vis_i) = hit {
                    let vis = self.visible_indices();
                    if let Some(&idx) = vis.get(vis_i) {
                        if self.clients[idx].embedded.is_none() {
                            let id = self.clients[idx].id;
                            self.dock_by_id(id);
                        }
                    }
                }
            }
            WM_RBUTTONUP => {
                let hit = self.hit_at_lparam(lp);
                if let ui::Hit::Account(vis_i) = hit {
                    let vis = self.visible_indices();
                    if let Some(&idx) = vis.get(vis_i) {
                        let cid = self.clients[idx].id;
                        self.focused_id = Some(cid);
                        let mut pt = POINT {
                            x: (lp & 0xffff) as i16 as i32,
                            y: ((lp >> 16) & 0xffff) as i16 as i32,
                        };
                        ClientToScreen(w, &mut pt);
                        let anchor = RECT {
                            left: pt.x,
                            top: pt.y,
                            right: pt.x,
                            bottom: pt.y,
                        };
                        self.queue_modal(PendingModal::AccountMenu(cid, Some(anchor)));
                    }
                }
            }
            WM_CAPTURECHANGED => {
                self.release_press();
                self.drag_start = None;
                self.drag_active = None;
                self.redraw_host();
            }
            WM_MOUSEWHEEL => {
                self.hover_card.hide();
                let delta = ((wp >> 16) as i16) as f32;
                let l = self.current_layout();
                if l.max_scroll > 0.0 {
                    self.scroll_y = (self.scroll_y - delta * 0.4).clamp(0.0, l.max_scroll);
                    self.redraw_host();
                }
            }
            WM_KEYDOWN => {
                if self.handle_keydown(wp as u16) {
                    return Some(0);
                }
                return None;
            }
            WM_SYSCHAR if matches!(wp, 0x42 | 0x62 | 0x55 | 0x75) => return Some(0),
            WM_SYSKEYDOWN => {
                if self.handle_keydown(wp as u16) {
                    return Some(0);
                }
                return None;
            }
            WM_TIMER if wp == SCAN_TIMER => self.scan(),
            WM_TIMER if wp == UNREAD_TIMER => {
                if self
                    .unread_burst_until
                    .is_some_and(|end| Instant::now() >= end)
                {
                    self.unread_burst_until = None;
                    SetTimer(self.host, UNREAD_TIMER, UNREAD_IDLE_MS, None);
                }
                self.request_unread(false);
            }
            WM_TIMER if wp == UNREAD_HINT_TIMER => {
                KillTimer(w, UNREAD_HINT_TIMER);
                if !self.unread_hints.is_empty() {
                    self.last_unread_hint = Some(Instant::now());
                    self.arm_unread_burst();
                }
                self.request_unread(true);
                self.unread_hints.clear();
            }
            WM_TIMER if wp == BADGE_TIMER => {
                self.expire_toast_if_due();
                self.sample();
                self.pulse.sync_attention(
                    w,
                    self.clients
                        .iter()
                        .any(|c| c.pending.is_some() && c.unread()),
                );
                if !self.tray {
                    self.update_tray();
                }
            }
            WM_TIMER if wp == TOAST_TIMER => self.clear_toast(),
            WM_TIMER if wp == ANIM_TIMER => self.tick_anim(),
            WM_TIMER if wp == CLIENT_DRAG_TIMER => self.tick_client_drag(),
            WM_TIMER if wp == DBLCLK_MAX_TIMER => self.finish_pane_dblclk_maximize(),
            WM_TIMER if wp == PARK_TIMER => {
                KillTimer(w, PARK_TIMER);
                if IsIconic(w) != 0 || IsWindowVisible(w) == 0 {
                    self.sync_surfaces();
                }
            }
            WM_TIMER if wp == FIT_TIMER => {
                self.refit_embedded();
            }
            WM_TIMER if wp == UPDATE_DELAY_TIMER => {
                KillTimer(w, UPDATE_DELAY_TIMER);
                if self.settings.auto_check_update {
                    self.start_update_check(false);
                }
            }
            WM_TIMER if wp == UPDATE_PERIOD_TIMER => {
                if self.settings.auto_check_update {
                    self.start_update_check(false);
                }
            }
            updater::UPDATE_EVENT => self.handle_update_events(),
            WM_TIMER if wp == notify::PULSE => {
                self.pulse.tick();
                let bits = self.pulse.state_bits() | ((self.total_unread() as isize) << 8);
                RENDER.with(|c| {
                    if let Ok(mut s) = c.try_borrow_mut() {
                        if let Some(r) = s.as_mut() {
                            r.pulse_bits = bits;
                        }
                    }
                });
                self.update_tray();
            }
            WM_TIMER if wp == notify::TRAY_INPUT => {
                if let Some(i) = self.native_click.poll(&self.clients, &self.tray_targets) {
                    let had_pending = self.clients[i].pending.is_some();
                    self.show(Some(i));
                    if had_pending {
                        self.focus_unread(i, false);
                    }
                }
            }
            notify::TRAY_TARGETS_READY => {
                self.sync_tray_input();
            }
            #[cfg(feature = "desktop-tests")]
            notify::PULSE_STATE => {
                return Some(self.pulse.state_bits() | ((self.total_unread() as isize) << 8));
            }
            WM_ACTIVATE if wp as u16 == WA_INACTIVE as u16 => {
                self.hover_card.hide();
                self.deactivate_all();
                return None;
            }
            WM_ACTIVATE if (wp & 0xffff) as u32 != WA_INACTIVE && (wp >> 16) == 0 => {
                self.pulse.sync_attention(w, false);
                if self.current().is_some_and(|c| c.parked())
                    && IsWindowVisible(w) != 0
                    && IsIconic(w) == 0
                {
                    self.layout_inner(false);
                }
                if self.focus_current_client(true) {
                    return Some(0);
                }
                return None;
            }
            WM_SETFOCUS => {
                if self.focus_current_client(false) {
                    return Some(0);
                }
                return None;
            }
            badge::RESULT_READY => {
                let mut changed = false;
                while let Ok(res) = self.sampler.results.try_recv() {
                    if let Some(c) = self.clients.iter_mut().find(|c| {
                        c.kind == res.kind
                            && c.hwnd as usize == res.hwnd
                            && c.pid == res.pid
                            && c.generation == res.generation
                            && c.embedded
                                .as_ref()
                                .is_some_and(|e| e.pane as usize == res.pane)
                            && c.valid()
                    }) {
                        let (c_changed, _) = c.observe(res.observation);
                        changed |= c_changed;
                    }
                }
                if changed {
                    self.arm_unread_burst();
                    self.update_badges();
                }
            }
            #[cfg(feature = "desktop-tests")]
            badge::READY => {
                let kind = Kind::WeChat;
                if let Some(c) = self.clients.iter_mut().find(|c| {
                    c.kind == kind
                        && c.embedded.as_ref().is_some_and(|e| e.pane as usize == wp)
                        && c.valid()
                }) {
                    let (changed, _) = c.set_badge(badge::Badge::from_lparam(lp));
                    if changed {
                        self.update_badges();
                    }
                }
            }
            client::NEXT_UNREAD_MISS => {
                let hwnd = wp;
                let gen = lp as u64;
                if let Some(cur) = self.active_index() {
                    let c = &self.clients[cur];
                    if c.hwnd as usize == hwnd && c.generation == gen {
                        self.next_unread_account_after(Some(cur));
                    }
                }
            }
            client::ACCOUNT_READY => self.apply_accounts(),
            client::PANE_CLICK => self.handle_pane_click(wp as HWND, lp),
            client::PANE_INPUT => self.handle_pane_input(wp as HWND),
            // Capture transitions only re-evaluate Esc ownership. They must
            // never take the activation path or restore a parked account.
            CLIENT_EVENT
                if matches!(
                    wp as u32,
                    EVENT_SYSTEM_CAPTURESTART | EVENT_SYSTEM_CAPTUREEND
                ) => {}
            CLIENT_EVENT => self.client_event(wp as u32, lp as HWND),
            WM_ENTERSIZEMOVE => {
                self.resizing = true;
                badge::set_paused(true);
                KillTimer(w, FIT_TIMER);
            }
            WM_SIZE if wp as u32 == SIZE_MINIMIZED => {
                self.clear_toast();
                if GetFocus() != w {
                    SetFocus(w);
                }
                self.deactivate_all();
                // 延迟 220ms 离屏停靠，避免最小化动画首帧就抽走 微信画面造成白壳闪烁。
                SetTimer(w, PARK_TIMER, 220, None);
                self.taskbar_badge.reapply(w, self.total_unread());
            }
            WM_SIZE if wp as u32 != SIZE_MINIMIZED => {
                KillTimer(w, PARK_TIMER);
                self.expire_toast_if_due();
                let restored = self.layout_inner(false);
                if !self.resizing && matches!(wp as u32, SIZE_MAXIMIZED | SIZE_RESTORED) {
                    self.save_window_rect();
                    if (restored || GetFocus() == w) && (GetActiveWindow() == w || GetFocus() == w)
                    {
                        self.focus_current_client(true);
                    }
                }
            }
            WM_MOVE if !self.resizing && self.client_drag.is_none() && IsIconic(w) == 0 => {
                self.sync_client_positions();
                return None;
            }
            WM_SHOWWINDOW | WM_DISPLAYCHANGE => {
                PostMessageW(w, RESIZE, 0, 0);
                return None;
            }
            WM_EXITSIZEMOVE => {
                self.resizing = false;
                badge::set_paused(false);
                self.save_window_rect();
                self.layout_inner(false);
            }
            RESIZE => {
                self.layout_inner(false);
            }
            WM_DPICHANGED => {
                let r = *(lp as *const RECT);
                SetWindowPos(
                    w,
                    null_mut(),
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
                self.layout_inner(false);
                self.taskbar_badge.reapply(w, self.total_unread());
            }
            WM_SETTINGCHANGE | WM_THEMECHANGED => self.theme(),
            WM_CLOSE => self.close_host(false),
            WM_HOTKEY => {
                if wechat_escape::take(self, wp, lp) {
                    self.close_host(true);
                }
            }
            desktop::TRAY => match lp as u32 {
                WM_LBUTTONUP => self.open_from_tray(false),
                WM_RBUTTONUP | WM_CONTEXTMENU => {
                    self.queue_modal(PendingModal::TrayMenu);
                }
                _ => (),
            },
            _ if m == self.taskbar_btn && m != 0 => {
                self.taskbar_badge.reapply(w, self.total_unread());
            }
            _ if m == self.taskbar && m != 0 => {
                let unread = self.unread();
                // 重建托盘时先尝试修改现有图标，避免重复创建图标，也不抢占前台焦点。
                self.tray = desktop::tray(w, NIM_MODIFY, unread, self.pulse.icon())
                    || desktop::tray(w, NIM_ADD, unread, self.pulse.icon());
                self.taskbar_badge.reapply(w, self.total_unread());
                if !self.tray && IsWindowVisible(w) == 0 {
                    ShowWindow(w, SW_SHOWNOACTIVATE);
                    self.layout();
                    self.show_toast("系统托盘暂不可用，主窗口已保持可见");
                }
            }
            _ if m == self.shell && m != 0 && wp as u32 == (HSHELL_REDRAW | HSHELL_HIGHBIT) => {
                self.client_event(m, lp as HWND);
            }
            _ => return None,
        }
        Some(0)
    }
}

// 在释放 APP 可变借用后执行弹窗，彻底避免重入期间丢事件，并在弹窗返回后按稳定 ID 再次验证目标。
// GetMessage removes WM_QUIT even inside a nested dialog loop. Forward
// the original exit code so the outer loop can still terminate.
unsafe fn modal_message(msg: &mut MSG) -> bool {
    let status = GetMessageW(msg, null_mut(), 0, 0);
    if status == 0 {
        PostQuitMessage(msg.wParam as i32);
    }
    status > 0
}

unsafe fn run_pending_modal(host: HWND) {
    let extracted = APP.with(|cell| {
        let mut state = cell.try_borrow_mut().ok()?;
        let app = state.as_mut()?;
        let modal = app.pending_modal.take()?;
        client::cancel_focus_unread();
        app.modal_open = true;
        client::set_pane_modal_open(true);
        let dark = app.dark;
        let theme = app.settings.theme;
        let unread_total = app.total_unread();
        let only_unread = app.only_unread;
        let settings_snap = app.settings_snap(None);
        let manage_init = (app.manage_rows(), app.manage_summary());
        let rename_init = match &modal {
            PendingModal::RenameAccount(cid) => app.index_of(*cid).map(|i| {
                let c = &app.clients[i];
                let tone = c.tone.unwrap_or_else(|| c.number.saturating_sub(1)) % ui::TONES.len();
                (
                    c.note.clone(),
                    tone,
                    c.badge_mode,
                    c.account_avatar.is_some(),
                    c.avatar_path.clone(),
                )
            }),
            _ => None,
        };
        let extra = match &modal {
            PendingModal::AccountMenu(cid, _) => app.index_of(*cid).map(|i| {
                let c = &app.clients[i];
                let st = if c.embedded.is_some() {
                    "已接入"
                } else {
                    "独立窗口"
                };
                (
                    c.name().to_owned(),
                    format!("{} · {st}", c.kind.label()),
                    c.embedded.is_some(),
                )
            }),
            _ => None,
        };
        Some((
            modal,
            dark,
            theme,
            unread_total,
            only_unread,
            settings_snap,
            manage_init,
            rename_init,
            extra,
        ))
    });
    let Some((
        modal,
        dark,
        theme,
        unread_total,
        only_unread,
        settings_snap,
        manage_init,
        rename_init,
        extra,
    )) = extracted
    else {
        return;
    };
    let mut followup: Option<PendingModal> = None;
    let mut do_exit = false;
    match modal {
        PendingModal::ConfirmStartup => {
            let was_on = desktop::autostart();
            if (was_on
                || dialogs::show_confirm(
                    host,
                    dark,
                    "启用开机自动启动？",
                    "将在当前用户登录项添加 WeDock。\n不会自动登录微信账号。",
                    "启用",
                    false,
                ))
                && desktop::autostart() == was_on
            {
                if let Err(e) = desktop::toggle_startup() {
                    alert(host, &format!("启动项未更改：{e}"));
                }
            }
        }
        PendingModal::TrayMenu => {
            desktop::menu(host, theme, dark, unread_total, None);
        }
        PendingModal::SettingsDialog => {
            let next = dialogs::show_settings(
                host,
                settings_snap,
                |dlg| ACTIVE_DLG.set(dlg),
                &mut |dlg, act| {
                    let mut status_msg = None;
                    match act {
                        dialogs::SettingsAction::Refresh => {}
                        dialogs::SettingsAction::SetTheme(id) => {
                            APP.with(|cell| {
                                if let Ok(mut s) = cell.try_borrow_mut() {
                                    if let Some(app) = s.as_mut() {
                                        app.settings.theme = id;
                                        app.theme();
                                        app.save();
                                    }
                                }
                            });
                        }
                        dialogs::SettingsAction::ToggleSidebar => {
                            APP.with(|cell| {
                                if let Ok(mut s) = cell.try_borrow_mut() {
                                    if let Some(app) = s.as_mut() {
                                        app.toggle_sidebar();
                                    }
                                }
                            });
                        }
                        dialogs::SettingsAction::ToggleAutostart => {
                            let currently_on = desktop::autostart();
                            let cur_dark = APP.with(|c| {
                                c.try_borrow()
                                    .ok()
                                    .and_then(|s| s.as_ref().map(|a| a.dark))
                                    .unwrap_or(dark)
                            });
                            let ok = if !currently_on {
                                dialogs::show_confirm(
                                    dlg,
                                    cur_dark,
                                    "启用开机自动启动？",
                                    "将在当前用户登录项添加 WeDock。\n不会自动登录微信账号。",
                                    "启用",
                                    false,
                                )
                            } else {
                                true
                            };
                            if ok {
                                if let Err(e) = desktop::toggle_startup() {
                                    status_msg = Some(format!("启动项未更改：{e}"));
                                }
                            }
                        }
                        dialogs::SettingsAction::ToggleAutoAttach => {
                            APP.with(|cell| {
                                if let Ok(mut s) = cell.try_borrow_mut() {
                                    if let Some(app) = s.as_mut() {
                                        let next_val = !app.settings.auto_attach_enabled();
                                        app.settings.auto_attach_authorized = Some(next_val);
                                        app.save();
                                    }
                                }
                            });
                        }
                        dialogs::SettingsAction::ToggleAutoCheckUpdate => {
                            APP.with(|cell| {
                                if let Ok(mut s) = cell.try_borrow_mut() {
                                    if let Some(app) = s.as_mut() {
                                        app.settings.auto_check_update =
                                            !app.settings.auto_check_update;
                                        app.sync_update_timers(false);
                                        app.save();
                                    }
                                }
                            });
                        }
                        dialogs::SettingsAction::CheckUpdate => {
                            APP.with(|cell| {
                                if let Ok(mut s) = cell.try_borrow_mut() {
                                    if let Some(app) = s.as_mut() {
                                        app.start_update_check(true);
                                    }
                                }
                            });
                        }
                        dialogs::SettingsAction::StartUpdate => {
                            APP.with(|cell| {
                                if let Ok(mut s) = cell.try_borrow_mut() {
                                    if let Some(app) = s.as_mut() {
                                        app.start_update_download();
                                    }
                                }
                            });
                        }
                        dialogs::SettingsAction::CancelUpdate => {
                            APP.with(|cell| {
                                if let Ok(mut s) = cell.try_borrow_mut() {
                                    if let Some(app) = s.as_mut() {
                                        app.cancel_update_download();
                                    }
                                }
                            });
                        }
                        dialogs::SettingsAction::OpenReleasePage => {
                            let url = APP.with(|cell| {
                                cell.try_borrow()
                                    .ok()
                                    .and_then(|s| s.as_ref().map(|a| a.current_release_url()))
                                    .unwrap_or_else(|| updater::DEFAULT_RELEASE_PAGE.to_owned())
                            });
                            updater::open_release_page(dlg, &url);
                        }
                        _ => {}
                    }
                    APP.with(|cell| {
                        if let Ok(s) = cell.try_borrow() {
                            if let Some(app) = s.as_ref() {
                                return app.settings_snap(status_msg);
                            }
                        }
                        dialogs::SettingsSnap {
                            theme,
                            dark,
                            collapsed: false,
                            autostart: desktop::autostart(),
                            auto_attach: true,
                            auto_check_update: false,
                            current_version: updater::CURRENT_VERSION.to_owned(),
                            update: updater::UpdateView::Idle,
                            status: status_msg,
                        }
                    })
                },
            );
            ACTIVE_DLG.set(null_mut());
            match next {
                Some(dialogs::SettingsAction::OpenManage) => {
                    followup = Some(PendingModal::ManageDialog);
                }
                Some(dialogs::SettingsAction::OpenShortcuts) => {
                    followup = Some(PendingModal::ShortcutsDialog);
                }
                Some(dialogs::SettingsAction::RequestExit) => {
                    let cur_dark = APP.with(|c| {
                        c.try_borrow()
                            .ok()
                            .and_then(|s| s.as_ref().map(|a| a.dark))
                            .unwrap_or(dark)
                    });
                    if dialogs::show_confirm(
                        host,
                        cur_dark,
                        "退出 WeDock？",
                        "已接入的窗口将恢复独立运行。\n微信会保持登录，不会被关闭。",
                        "退出",
                        true,
                    ) {
                        do_exit = true;
                    }
                }
                _ => {}
            }
        }
        PendingModal::ManageDialog => {
            let next = dialogs::show_manage(
                host,
                dark,
                manage_init.0,
                manage_init.1,
                |dlg| ACTIVE_DLG.set(dlg),
                &mut |act| {
                    APP.with(|cell| {
                        let Ok(mut state) = cell.try_borrow_mut() else {
                            return (vec![], String::new());
                        };
                        let Some(app) = state.as_mut() else {
                            return (vec![], String::new());
                        };
                        let status = match act {
                            dialogs::ManageAction::Refresh => {
                                app.scan();
                                format!("已刷新，共 {} 个窗口", app.clients.len())
                            }
                            dialogs::ManageAction::Attach(cid) => {
                                if app.index_of(cid).is_none() {
                                    "该窗口已关闭".to_owned()
                                } else if app.dock_by_id(cid) {
                                    app.manage_summary()
                                } else {
                                    "接入失败，请确认窗口响应后重试".to_owned()
                                }
                            }
                            dialogs::ManageAction::Detach(cid) => {
                                if app.index_of(cid).is_none() {
                                    "该窗口已关闭".to_owned()
                                } else if app.pop_by_id(cid) {
                                    app.manage_summary()
                                } else {
                                    "窗口未能弹出，请稍后重试".to_owned()
                                }
                            }
                            dialogs::ManageAction::Locate(cid) => {
                                if app.index_of(cid).is_none() {
                                    "该窗口已关闭".to_owned()
                                } else {
                                    app.locate_by_id(cid);
                                    "已将独立窗口置于前台".to_owned()
                                }
                            }
                            dialogs::ManageAction::AttachAll(ids) => {
                                let (ok, fail) = app.dock_ids(&ids);
                                if fail > 0 {
                                    format!("已接入 {ok} 个，{fail} 个需要重试")
                                } else {
                                    format!("已接入 {ok} 个窗口")
                                }
                            }
                            _ => app.manage_summary(),
                        };
                        (app.manage_rows(), status)
                    })
                },
            );
            ACTIVE_DLG.set(null_mut());
            match next {
                Some(dialogs::ManageAction::OpenAdd) => followup = Some(PendingModal::AddDialog),
                Some(dialogs::ManageAction::BackSettings) => {
                    followup = Some(PendingModal::SettingsDialog);
                }
                _ => {}
            }
        }
        PendingModal::AddDialog => {
            let candidates: Vec<dialogs::ManageRow> =
                manage_init.0.into_iter().filter(|r| !r.embedded).collect();
            dialogs::show_add(
                host,
                dark,
                candidates,
                |dlg| ACTIVE_DLG.set(dlg),
                &mut |act| match act {
                    dialogs::AddAction::Launch(kind) => {
                        let result = desktop::launch(ACTIVE_DLG.get(), kind);
                        APP.with(|cell| {
                            let mut state = cell.borrow_mut();
                            let Some(app) = state.as_mut() else {
                                return (vec![], false);
                            };
                            match result {
                                Ok(true) => {
                                    app.show_toast(format!(
                                        "正在启动{}，登录后可接入",
                                        kind.label()
                                    ));
                                    return (vec![], true);
                                }
                                Err(e) => app.show_toast(format!("无法启动{}：{e}", kind.label())),
                                Ok(false) => {}
                            }
                            (
                                app.manage_rows()
                                    .into_iter()
                                    .filter(|r| !r.embedded)
                                    .collect(),
                                false,
                            )
                        })
                    }
                    dialogs::AddAction::Refresh => APP.with(|cell| {
                        let Ok(mut s) = cell.try_borrow_mut() else {
                            return (vec![], false);
                        };
                        let Some(app) = s.as_mut() else {
                            return (vec![], false);
                        };
                        app.scan();
                        let list = app
                            .manage_rows()
                            .into_iter()
                            .filter(|r| !r.embedded)
                            .collect();
                        (list, false)
                    }),
                    dialogs::AddAction::Locate(cid) => APP.with(|cell| {
                        let Ok(mut s) = cell.try_borrow_mut() else {
                            return (vec![], false);
                        };
                        let Some(app) = s.as_mut() else {
                            return (vec![], false);
                        };
                        app.locate_by_id(cid);
                        let list = app
                            .manage_rows()
                            .into_iter()
                            .filter(|r| !r.embedded)
                            .collect();
                        (list, false)
                    }),
                    dialogs::AddAction::Attach(cid) => APP.with(|cell| {
                        let Ok(mut s) = cell.try_borrow_mut() else {
                            return (vec![], false);
                        };
                        let Some(app) = s.as_mut() else {
                            return (vec![], false);
                        };
                        let ok = app.dock_by_id(cid);
                        let list = app
                            .manage_rows()
                            .into_iter()
                            .filter(|r| !r.embedded)
                            .collect();
                        (list, ok)
                    }),
                },
            );
            ACTIVE_DLG.set(null_mut());
        }
        PendingModal::ShortcutsDialog => {
            if dialogs::show_shortcuts(host, dark) {
                followup = Some(PendingModal::SettingsDialog);
            }
        }
        PendingModal::RenameAccount(cid) => {
            if let Some((current_note, tone, mode, has_account_avatar, avatar_path)) = rename_init {
                if let Some(res) = desktop::rename(
                    host,
                    &current_note,
                    tone,
                    mode,
                    has_account_avatar,
                    avatar_path.as_deref(),
                    dark,
                ) {
                    APP.with(|cell| {
                        if let Ok(mut state) = cell.try_borrow_mut() {
                            if let Some(app) = state.as_mut() {
                                if let Some(idx) = app.index_of(cid) {
                                    app.clients[idx].note = res.note.clone();
                                    app.clients[idx].tone = Some(res.tone);
                                    app.clients[idx].badge_mode = res.mode;
                                    app.clients[idx].avatar_path = res.avatar_path.clone();
                                    let saved =
                                        identity::edit(&mut app.clients[idx], &mut app.settings);
                                    let write_failed = if !app.clients[idx].ambiguous {
                                        app.settings.remember(&app.clients);
                                        !app.save()
                                    } else {
                                        false
                                    };
                                    if res.mode == desktop::BadgeMode::Account {
                                        app.clients[idx].avatar_probe_at = Some(Instant::now());
                                        app.probe_accounts();
                                    }
                                    app.refresh_list();
                                    app.layout();
                                    if write_failed {
                                        // Keep the persistence error visible instead of masking it.
                                        return;
                                    }
                                    app.show_toast(if saved {
                                        "账号备注与标识已应用"
                                    } else {
                                        "备注已应用到当前微信窗口"
                                    });
                                }
                            }
                        }
                    });
                }
            }
        }
        PendingModal::AccountMenu(cid, anchor) => {
            if let Some((title, subtitle, attached)) = extra {
                let mut rows = vec![
                    ui::PopoverRow::Identity { title, subtitle },
                    ui::PopoverRow::Action {
                        id: 1,
                        label: "切换到此账号",
                        icon: ui::PopoverIcon::Switch,
                        checked: false,
                        toggle: None,
                        danger: false,
                    },
                    ui::PopoverRow::Action {
                        id: 2,
                        label: "修改备注与标识",
                        icon: ui::PopoverIcon::Edit,
                        checked: false,
                        toggle: None,
                        danger: false,
                    },
                ];
                if !only_unread {
                    rows.push(ui::PopoverRow::Action {
                        id: 3,
                        label: "移到首位",
                        icon: ui::PopoverIcon::Pin,
                        checked: false,
                        toggle: None,
                        danger: false,
                    });
                }
                if !attached {
                    rows.push(ui::PopoverRow::Action {
                        id: 4,
                        label: "定位窗口",
                        icon: ui::PopoverIcon::Locate,
                        checked: false,
                        toggle: None,
                        danger: false,
                    });
                }
                rows.push(ui::PopoverRow::Divider);
                rows.push(ui::PopoverRow::Action {
                    id: if attached { 5 } else { 6 },
                    label: if attached {
                        "弹出窗口"
                    } else {
                        "接入窗口"
                    },
                    icon: if attached {
                        ui::PopoverIcon::Detach
                    } else {
                        ui::PopoverIcon::Dock
                    },
                    checked: false,
                    toggle: None,
                    danger: false,
                });
                let choice =
                    ui::show_popover_sized(host, dark, "账号菜单", rows, anchor, 188, true);
                if choice == Some(2) {
                    followup = Some(PendingModal::RenameAccount(cid));
                } else if let Some(act) = choice {
                    APP.with(|cell| {
                        if let Ok(mut state) = cell.try_borrow_mut() {
                            if let Some(app) = state.as_mut() {
                                app.modal_open = false;
                                client::set_pane_modal_open(false);
                                match act {
                                    1 => {
                                        if let Some(idx) = app.index_of(cid) {
                                            app.select_account(idx);
                                        }
                                    }

                                    3 => {
                                        app.pin_first_by_id(cid);
                                        app.focus_current_client(false);
                                    }
                                    4 => app.locate_by_id(cid),
                                    5 => {
                                        app.pop_by_id(cid);
                                    }
                                    6 => {
                                        app.dock_by_id(cid);
                                    }
                                    _ => {}
                                }
                            }
                        }
                    });
                }
            }
        }
    }
    APP.with(|cell| {
        if let Ok(mut state) = cell.try_borrow_mut() {
            if let Some(app) = state.as_mut() {
                if !do_exit && app.pending_apply.is_none() {
                    if let Some(next) = followup {
                        if PostMessageW(host, MODAL_TRIGGER, 0, 0) != 0 {
                            app.pending_modal = Some(next);
                            return;
                        }
                    }
                }
                app.modal_open = false;
                client::set_pane_modal_open(false);
                if app.pending_apply.is_some() {
                    app.apply_staged_update();
                } else if do_exit {
                    app.command(desktop::EXIT, 0);
                } else if app.pending_modal.is_none()
                    && (GetActiveWindow() == host || GetFocus() == host)
                {
                    app.focus_current_client(true);
                }
            }
        }
    });
}

unsafe fn handle_nchittest(w: HWND, m: u32, wp: usize, lp: isize) -> isize {
    let default_hit = DefWindowProcW(w, m, wp, lp);
    let zoomed = IsZoomed(w) != 0;
    let mut pt = POINT {
        x: (lp & 0xffff) as i16 as i32,
        y: ((lp >> 16) & 0xffff) as i16 as i32,
    };
    ScreenToClient(w, &mut pt);
    let cr = ui::rect(w);
    let dpi = GetDpiForWindow(w).max(96) as i32;
    let border = ui::scale(6, dpi).max(6);
    let corner = ui::scale(12, dpi).max(12);

    if !zoomed {
        // 顶部、左右、底部 6 DIP 及 12 DIP 四角八向缩放命中
        let left = pt.x >= 0 && pt.x < border;
        let right = pt.x >= cr.right - border && pt.x < cr.right;
        let top = pt.y >= 0 && pt.y < border;
        let bottom = pt.y >= cr.bottom - border && pt.y < cr.bottom;
        if top && pt.x < corner {
            return HTTOPLEFT as isize;
        }
        if top && pt.x >= cr.right - corner {
            return HTTOPRIGHT as isize;
        }
        if bottom && pt.x < corner {
            return HTBOTTOMLEFT as isize;
        }
        if bottom && pt.x >= cr.right - corner {
            return HTBOTTOMRIGHT as isize;
        }
        if top {
            return HTTOP as isize;
        }
        if bottom {
            return HTBOTTOM as isize;
        }
        if left {
            return if pt.y < corner {
                HTTOPLEFT
            } else if pt.y >= cr.bottom - corner {
                HTBOTTOMLEFT
            } else {
                HTLEFT
            } as isize;
        }
        if right {
            return if pt.y < corner {
                HTTOPRIGHT
            } else if pt.y >= cr.bottom - corner {
                HTBOTTOMRIGHT
            } else {
                HTRIGHT
            } as isize;
        }
    }
    let _ = default_hit;

    let hit = RENDER.with(|cell| {
        if let Ok(state) = cell.try_borrow() {
            if let Some(r) = state.as_ref() {
                let x = pt.x as f32 * 96.0 / r.layout.dpi.max(96) as f32;
                let y = pt.y as f32 * 96.0 / r.layout.dpi.max(96) as f32;
                return r.layout.hit_test_dip(x, y);
            }
        }
        ui::Hit::None
    });

    match hit {
        ui::Hit::WinMax => HTMAXBUTTON as isize,
        ui::Hit::Caption => HTCAPTION as isize,
        _ => HTCLIENT as isize,
    }
}

unsafe extern "system" fn winproc(w: HWND, m: u32, wp: usize, lp: isize) -> isize {
    let leaving = wechat_escape::leaving(m, wp);
    if leaving {
        wechat_escape::release(w);
    }
    match m {
        WM_DRAWITEM if wp == ui::WIN_CLOSE && lp != 0 => {
            return wechat_close::draw(w, lp);
        }
        WM_ENDSESSION | WM_DESTROY => {
            if m == WM_ENDSESSION && wp == 0 {
                return 0;
            }
            client::emergency::restore_clients();
            let handled = APP.with(|cell| {
                let Ok(mut state) = cell.try_borrow_mut() else {
                    return false;
                };
                if let Some(app) = state.as_mut() {
                    app.cancel_update_download();
                    if m == WM_ENDSESSION {
                        if let Err(err) = app.settings.save() {
                            eprintln!("Could not save settings at session end: {err}");
                        }
                    }
                }
                true
            });
            if m == WM_DESTROY {
                PostQuitMessage(0);
            } else if !handled {
                PostMessageW(w, m, wp, lp);
            }
            return 0;
        }
        WM_ERASEBKGND | WM_QUERYENDSESSION => return 1,
        WM_NCCALCSIZE if wp != 0 => {
            let params = &mut *(lp as *mut NCCALCSIZE_PARAMS);
            let dpi = GetDpiForWindow(w).max(96);
            if IsZoomed(w) != 0 {
                let fx = GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi)
                    + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                let fy = GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi)
                    + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                params.rgrc[0].left += fx;
                params.rgrc[0].right -= fx;
                params.rgrc[0].top += fy;
                params.rgrc[0].bottom -= fy;
            }
            return 0;
        }
        WM_NCPAINT => return 0,
        WM_NCACTIVATE if IsIconic(w) == 0 => return 1,
        WM_SETTEXT => {
            let style = GetWindowLongW(w, GWL_STYLE) as u32;
            if style & WS_VISIBLE != 0 {
                SetWindowLongW(w, GWL_STYLE, (style & !WS_VISIBLE) as i32);
                let res = DefWindowProcW(w, m, wp, lp);
                SetWindowLongW(w, GWL_STYLE, style as i32);
                return res;
            }
            return DefWindowProcW(w, m, wp, lp);
        }
        WM_NCHITTEST => return handle_nchittest(w, m, wp, lp),
        WM_GETMINMAXINFO => {
            let collapsed = RENDER.with(|cell| {
                cell.try_borrow()
                    .ok()
                    .and_then(|s| s.as_ref().map(|r| r.view.collapsed))
                    .unwrap_or(false)
            });
            let dpi = GetDpiForWindow(w).max(96) as i32;
            let fx = GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi as u32)
                + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi as u32);
            let fy = GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi as u32)
                + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi as u32);
            let info = &mut *(lp as *mut MINMAXINFO);
            info.ptMinTrackSize = POINT {
                x: ui::scale(ui::min_host_width(collapsed), dpi),
                y: ui::scale(ui::MIN_HOST_H, dpi),
            };
            let mon = MonitorFromWindow(w, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(mon, &mut mi) != 0 {
                let work = mi.rcWork;
                let full = mi.rcMonitor;
                info.ptMaxPosition = POINT {
                    x: (work.left - full.left) - fx,
                    y: (work.top - full.top) - fy,
                };
                info.ptMaxSize = POINT {
                    x: (work.right - work.left) + fx * 2,
                    y: (work.bottom - work.top) + fy * 2,
                };
            }
            return 0;
        }
        WM_GETOBJECT if lp as i32 == -25 => {
            let tree = RENDER.with(|cell| {
                let state = cell.try_borrow().ok()?;
                let r = state.as_ref()?;
                Some(dialogs::access::rail(&r.view, &r.layout))
            });
            if let Some((controls, focus)) = tree {
                return dialogs::access::expose(
                    w,
                    wp,
                    lp,
                    "WeDock，账号侧栏".into(),
                    controls,
                    focus,
                );
            }
            return DefWindowProcW(w, m, wp, lp);
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(w, &mut ps);
            // An internal paint or a coalesced request can have no dirty pixels.
            if ps.rcPaint.right <= ps.rcPaint.left || ps.rcPaint.bottom <= ps.rcPaint.top {
                EndPaint(w, &ps);
                return 0;
            }
            RENDER.with(|cell| {
                if let Ok(mut state) = cell.try_borrow_mut() {
                    if let Some(r) = state.as_mut() {
                        r.canvas
                            .paint_host(w, dc, &r.view, &r.layout, ps.rcPaint.right);
                    }
                }
            });
            EndPaint(w, &ps);
            return 0;
        }
        WM_PRINTCLIENT => {
            RENDER.with(|cell| {
                if let Ok(mut state) = cell.try_borrow_mut() {
                    if let Some(r) = state.as_mut() {
                        r.canvas
                            .paint_host(w, wp as _, &r.view, &r.layout, i32::MAX);
                    }
                }
            });
            return 0;
        }
        WM_CTLCOLORSTATIC => {
            let brush = RENDER.with(|cell| {
                cell.try_borrow()
                    .ok()
                    .and_then(|s| {
                        s.as_ref().map(|r| {
                            if r.view.dark {
                                r.pane_brush_dark
                            } else {
                                r.pane_brush_light
                            }
                        })
                    })
                    .unwrap_or(null_mut())
            });
            if !brush.is_null() {
                return brush as isize;
            }
        }
        MODAL_TRIGGER => {
            run_pending_modal(w);
            return 0;
        }
        _ => (),
    }
    let result = APP.with(|cell| {
        if let Ok(mut state) = cell.try_borrow_mut() {
            let app = state.as_mut()?;
            let result = app.event(m, wp, lp);
            if !leaving && wechat_escape::refresh(m, wp) {
                wechat_escape::sync(app);
            }
            result
        } else {
            match m {
                WM_SIZE => {
                    PostMessageW(w, RESIZE, 0, 0);
                    Some(0)
                }
                #[cfg(feature = "desktop-tests")]
                ui::QUERY_STATE => RENDER.with(|c| {
                    let s = c.try_borrow().ok()?;
                    let r = s.as_ref()?;
                    let v = match wp {
                        0 => r.vis_hwnds.len() as isize,
                        1 => r.active_idx,
                        2 => r.focused_vis,
                        3 => r.total_clients as isize,
                        4 => {
                            (r.view.collapsed as isize)
                                | ((r.view.only_unread as isize) << 1)
                                | ((r.view.dark as isize) << 2)
                                | ((r.toast_active as isize) << 3)
                        }
                        5 => r.layout.side_px as isize,
                        6 => r.layout.embed.top as isize,
                        7 => r.vis_hwnds.get(lp as usize).copied().unwrap_or(0) as isize,
                        8 => r.view.visible_items.get(lp as usize).map_or(0, |row| {
                            (row.account_avatar.is_some() as isize) | ((row.unread as isize) << 1)
                        }),
                        9 => r
                            .view
                            .visible_items
                            .get(lp as usize)
                            .map_or(0, |row| row.count as isize),
                        _ => 0,
                    };
                    Some(v)
                }),
                #[cfg(feature = "desktop-tests")]
                ui::QUERY_ITEM_CHAR => RENDER.with(|c| {
                    let s = c.try_borrow().ok()?;
                    let r = s.as_ref()?;
                    let item = r.view.visible_items.get(wp)?;
                    Some(item.name.encode_utf16().nth(lp as usize).unwrap_or(0) as isize)
                }),
                #[cfg(feature = "desktop-tests")]
                notify::PULSE_STATE => RENDER.with(|c| {
                    let s = c.try_borrow().ok()?;
                    Some(s.as_ref()?.pulse_bits)
                }),
                #[cfg(feature = "desktop-tests")]
                ui::SELECT | ui::MOVE => {
                    PostMessageW(w, m, wp, lp);
                    Some(0)
                }
                desktop::TRAY
                | CLIENT_EVENT
                | badge::RESULT_READY
                | notify::TRAY_TARGETS_READY
                | client::ACCOUNT_READY
                | client::NEXT_UNREAD_MISS
                | client::PANE_CLICK
                | client::PANE_INPUT
                | updater::UPDATE_EVENT => {
                    PostMessageW(w, m, wp, lp);
                    Some(0)
                }
                // Native button notifications may re-enter during maximize/fit.
                // Queue the intent, not a pointer to a potentially destroyed child.
                WM_COMMAND if wp & 0xffff == ui::WIN_CLOSE => {
                    PostMessageW(w, WM_CLOSE, 0, 0);
                    Some(0)
                }
                WM_CLOSE | WM_COMMAND if lp == 0 => {
                    PostMessageW(w, m, wp, lp);
                    Some(0)
                }
                _ if m != 0 && m == SHELL_MSG.load(Ordering::Relaxed) => {
                    PostMessageW(w, m, wp, lp);
                    Some(0)
                }
                WM_COMMAND => Some(0),
                _ => None,
            }
        }
    });
    result.unwrap_or_else(|| DefWindowProcW(w, m, wp, lp))
}

unsafe extern "system" fn client_win_event(
    _: HWINEVENTHOOK,
    event: u32,
    w: HWND,
    object: i32,
    child: i32,
    _: u32,
    event_time: u32,
) {
    if w.is_null() {
        return;
    }
    if event == EVENT_OBJECT_NAMECHANGE && !matches!(object, OBJID_WINDOW | OBJID_CLIENT) {
        return;
    }
    if matches!(
        event,
        EVENT_OBJECT_HIDE
            | EVENT_OBJECT_SHOW
            | EVENT_SYSTEM_MINIMIZESTART
            | EVENT_SYSTEM_MOVESIZESTART
            | EVENT_OBJECT_LOCATIONCHANGE
    ) && (object != OBJID_WINDOW || child != 0)
    {
        return;
    }
    if event == EVENT_OBJECT_LOCATIONCHANGE
        && !primary_mouse_down()
        && IsIconic(w) == 0
        && IsZoomed(w) == 0
    {
        return;
    }
    let root = GetAncestor(w, GA_ROOT);
    if matches!(
        event,
        EVENT_OBJECT_HIDE
            | EVENT_OBJECT_SHOW
            | EVENT_SYSTEM_MINIMIZESTART
            | EVENT_SYSTEM_MOVESIZESTART
            | EVENT_OBJECT_LOCATIONCHANGE
    ) {
        let pane = GetParent(w);
        if pane.is_null() || GetParent(pane) != root {
            return;
        }
    }
    APP.with(|cell| {
        if let Ok(state) = cell.try_borrow() {
            if let Some(app) = state.as_ref().filter(|a| {
                a.host == root
                    || a.clients.iter().any(|c| {
                        c.embedded
                            .as_ref()
                            .is_some_and(|e| e.parked && !e.surface.is_null() && e.surface == root)
                    })
            }) {
                if matches!(
                    event,
                    EVENT_SYSTEM_MINIMIZEEND | EVENT_SYSTEM_FOREGROUND | EVENT_OBJECT_SHOW
                ) {
                    if let Some(e) = app
                        .clients
                        .iter()
                        .find(|c| c.hwnd == w)
                        .and_then(|c| c.embedded.as_ref())
                    {
                        let now = GetTickCount64();
                        if (now as u32).wrapping_sub(event_time) as u64 >= now - e.attached_at {
                            return;
                        }
                    }
                }
                PostMessageW(app.host, CLIENT_EVENT, event as _, w as _);
            }
        }
    });
}

unsafe fn initial_bounds(settings: &Settings, dpi: i32) -> (i32, i32, i32, i32) {
    if let Some([l, t, r, b]) = settings.window {
        let saved = RECT {
            left: l,
            top: t,
            right: r,
            bottom: b,
        };
        let mon = MonitorFromRect(&saved, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(mon, &mut info) != 0 {
            let dpi = desktop::monitor_dpi(mon, dpi);
            let min_w = ui::scale(ui::min_host_width(settings.collapsed), dpi);
            let min_h = ui::scale(ui::MIN_HOST_H, dpi);
            let work = info.rcWork;
            let max_w = (work.right - work.left).max(min_w);
            let max_h = (work.bottom - work.top).max(min_h);
            let width = r.saturating_sub(l).clamp(min_w, max_w);
            let height = b.saturating_sub(t).clamp(min_h, max_h);
            let x = l.clamp(work.left, (work.right - width).max(work.left));
            let y = t.clamp(work.top, (work.bottom - height).max(work.top));
            return (x, y, width, height);
        }
    }
    let mut area = RECT::default();
    SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut area as *mut RECT).cast(), 0);
    let width = ui::scale(1160, dpi).min(area.right - area.left);
    let height = ui::scale(770, dpi).min(area.bottom - area.top);
    (
        (area.left + area.right - width) / 2,
        (area.top + area.bottom - height) / 2,
        width,
        height,
    )
}

unsafe fn run() {
    SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    let startup_args = updater::parse_startup_args(std::env::args());
    if let Some(old_pid) = startup_args.updated_from {
        updater::wait_old_process(old_pid, startup_args.previous_start);
    }
    let existing = FindWindowW(CLASS, null());
    if !existing.is_null() {
        PostMessageW(existing, WM_COMMAND, desktop::OPEN, 0);
        return;
    }
    let Ok(canvas) = ui::Canvas::new() else {
        alert(null_mut(), "Direct2D 初始化失败。");
        return;
    };
    let settings = Settings::load().unwrap_or_else(|e| {
        alert(
            null_mut(),
            &format!("无法加载配置，本次使用临时设置，不会覆盖原文件。请修复配置后重启。\n{e}"),
        );
        Settings::unsaved_defaults()
    });
    let module = GetModuleHandleW(null());
    let wc = WNDCLASSW {
        style: CS_DBLCLKS,
        hInstance: module,
        lpfnWndProc: Some(winproc),
        lpszClassName: CLASS,
        hIcon: LoadIconW(module, 101 as _),
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        ..Default::default()
    };
    RegisterClassW(&wc);
    let dpi = GetDpiForSystem() as i32;
    let (x, y, width, height) = initial_bounds(&settings, dpi);
    let previous = SetThreadDpiHostingBehavior(DPI_HOSTING_BEHAVIOR_MIXED);
    let host = CreateWindowExW(
        0,
        CLASS,
        w!("WeDock"),
        WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
        x,
        y,
        width,
        height,
        null_mut(),
        null_mut(),
        module,
        null(),
    );
    if previous != DPI_HOSTING_BEHAVIOR_INVALID {
        SetThreadDpiHostingBehavior(previous);
    }
    if host.is_null() {
        alert(null_mut(), "窗口创建失败。");
        return;
    }
    // 立即触发布局与非客户区框架重算，使无标题栏 WM_NCCALCSIZE 生效。
    SetWindowPos(
        host,
        null_mut(),
        0,
        0,
        0,
        0,
        SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
    );
    let maximized = settings.maximized;
    let is_updated = startup_args.updated_from.is_some();
    let mut app = App::new(host, canvas, settings, startup_args);
    let hidden = app.startup && app.tray && !is_updated;
    app.scan();
    app.layout();
    app.sync_update_timers(true);
    APP.with(|cell| *cell.borrow_mut() = Some(app));
    SetTimer(host, SCAN_TIMER, 1800, None);
    SetTimer(host, BADGE_TIMER, 450, None);
    if !hidden {
        ShowWindow(host, if maximized { SW_SHOWMAXIMIZED } else { SW_SHOW });
        SetFocus(host);
        if !is_updated {
            APP.with(|cell| {
                if let Ok(mut s) = cell.try_borrow_mut() {
                    if let Some(app) = s.as_mut() {
                        if app.settings.auto_attach_enabled() {
                            let ids: Vec<u64> = app
                                .clients
                                .iter()
                                .filter(|c| c.embedded.is_none())
                                .map(|c| c.id)
                                .collect();
                            if !ids.is_empty() {
                                app.dock_ids(&ids);
                            }
                        }
                    }
                }
            });
        }
    }
    let mut msg = MSG::default();
    // Never delete the rollback copy until the new canvas, host and clients initialized.
    if let Ok(exe) = std::env::current_exe() {
        updater::cleanup_old_exe_with_retry(&exe, 1, Duration::ZERO);
    }
    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    client::emergency::restore_clients();
    if let Some(mut app) = APP.with(|cell| cell.take()) {
        app.cancel_update_download();
    }
    desktop::finish_workers();
    RENDER.with(|cell| cell.take());
}

fn pick_unread_target(candidates: &[(usize, u32)]) -> Option<usize> {
    // 有效未读数降序，同数按侧栏顺序（索引升序）优先。
    candidates
        .iter()
        .copied()
        .max_by(|(ia, ca), (ib, cb)| ca.cmp(cb).then_with(|| ib.cmp(ia)))
        .map(|(i, _)| i)
}

fn next_free_number(clients: &[Client]) -> usize {
    (1usize..)
        .find(|&n| !clients.iter().any(|c| c.number == n))
        .unwrap()
}

fn main() {
    client::emergency::install_panic_recovery();
    unsafe {
        run();
    }
}

#[test]
fn unread_target_prefers_higher_count_then_sidebar_order() {
    assert_eq!(pick_unread_target(&[]), None);
    // 甲有 8 条、乙有 1 条 -> 选甲(0)
    assert_eq!(pick_unread_target(&[(0, 8), (1, 1)]), Some(0));
    // 甲有 1 条、乙有 8 条 -> 选乙(1)
    assert_eq!(pick_unread_target(&[(0, 1), (1, 8)]), Some(1));
    // 同数按侧栏顺序靠前者优先 -> 选 0
    assert_eq!(pick_unread_target(&[(0, 3), (1, 3), (2, 1)]), Some(0));
    // 两个账号各有一条时仍按侧栏顺序优先
    assert_eq!(pick_unread_target(&[(1, 1), (2, 1)]), Some(1));
}

#[cfg(test)]
fn test_client(number: usize) -> Client {
    Client {
        id: client::next_client_id(),
        generation: client::next_generation(),
        kind: client::Kind::WeChat,
        hwnd: null_mut(),
        pid: 1,
        start_time: 1,
        key: String::new(),
        account: None,
        edited: false,
        ambiguous: false,
        account_probes: 0,
        number,
        note: String::new(),
        tone: None,
        badge_mode: desktop::BadgeMode::Account,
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
    }
}

#[test]
fn avatar_result_rejects_old_request_or_reused_window() {
    let mut c = test_client(1);
    let at = Instant::now();
    c.avatar_probe_at = Some(at);
    let reply = client::AccountResult {
        id: c.id,
        generation: c.generation,
        hwnd: c.hwnd as usize,
        pid: c.pid,
        avatar_at: Some(at),
        account: None,
        avatar: None,
    };
    assert!(reply.matches(&c));
    c.generation += 1;
    assert!(!reply.matches(&c));
    c.generation -= 1;
    c.avatar_probe_at = Some(at + Duration::from_millis(1));
    assert!(!reply.matches(&c));
    c.avatar_probe_at = Some(at);
    c.id = client::next_client_id();
    assert!(!reply.matches(&c));
}

#[test]
fn free_number_reuses_smallest_gap() {
    let make = test_client;
    assert_eq!(next_free_number(&[]), 1);
    assert_eq!(next_free_number(&[make(1), make(2)]), 3);
    assert_eq!(next_free_number(&[make(1), make(3)]), 2);
    assert_eq!(next_free_number(&[make(2), make(3)]), 1);
}

#[test]
fn automatic_identity_is_throttled_and_retry_survives_fast_switches() {
    let mut c = test_client(1);
    let now = Instant::now();
    assert!(!profile_due(&c, now, false));
    c.account = Some("wechat:account:Alice".into());
    assert!(!profile_due(&c, now, false));
    assert!(profile_due(&c, now, true));
    c.avatar_probe_at = Some(now + Duration::from_secs(4));
    assert!(!profile_due(&c, now, true));
    assert!(profile_due(&c, now + Duration::from_secs(4), true));
    c.badge_mode = desktop::BadgeMode::Local;
    assert!(!profile_due(&c, now + Duration::from_secs(1), true));
    assert!(!profile_due(&c, now + Duration::from_secs(4), true));
}

#[test]
fn profile_probe_has_bounded_idle_backoff() {
    assert_eq!(profile_retry(0).as_secs(), 2);
    assert_eq!(profile_retry(2).as_secs(), 8);
    assert_eq!(profile_retry(u8::MAX).as_secs(), 32);
}

#[test]
fn fit_retry_budget_stops_at_max() {
    let mut retries = 0u8;
    for expected in 1..=FIT_MAX_RETRIES {
        let next = next_fit_retry(retries, FIT_MAX_RETRIES, true);
        assert_eq!(next, Some(expected));
        retries = next.unwrap();
    }
    assert_eq!(next_fit_retry(retries, FIT_MAX_RETRIES, true), None);
    assert_eq!(next_fit_retry(0, FIT_MAX_RETRIES, false), None);
}
