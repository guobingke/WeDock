use super::*;

fn close_button() -> Control {
    Control::new(1, [352., 18., 32., 32.], "关闭")
}

fn switch(label: &str, on: bool) -> String {
    format!("{label}，{}", if on { "开" } else { "关" })
}

unsafe fn finish(w: HWND, done: &mut bool) {
    *done = true;
    PostMessageW(w, WM_NULL, 0, 0);
}

macro_rules! paint {
    ($paint:ident) => {
        unsafe fn paint(&mut self, w: HWND, dc: HDC, hover: i32, focus: i32) {
            self.hover = hover;
            $paint(w, dc, self, focus);
        }
    };
}

impl Panel for ConfirmState {
    const DEFAULT: i32 = 2;
    fn title(&self) -> String {
        format!("{}，{}", self.title, self.body)
    }
    fn controls(&self) -> Vec<Control> {
        vec![
            Control::new(2, [194., 144., 84., 38.], "取消"),
            Control::new(3, [288., 144., 88., 38.], &self.confirm_label),
            close_button(),
        ]
    }
    fn command(&self, cmd: u16) -> i32 {
        match i32::from(cmd) {
            IDOK => 3,
            IDCANCEL => 2,
            _ => 0,
        }
    }
    paint!(paint_confirm);
    unsafe fn activate(body: &RefCell<Self>, w: HWND, code: i32) {
        if !matches!(code, 1..=3) {
            return;
        }
        let mut st = body.borrow_mut();
        st.accepted = code == 3;
        finish(w, &mut st.done);
    }
}

impl Panel for ShortcutsState {
    fn title(&self) -> String {
        let mut summary = String::from("快捷键");
        for (label, key) in SHORTCUTS {
            summary.push_str(&format!("，{label} {key}"));
        }
        summary
    }
    fn controls(&self) -> Vec<Control> {
        vec![
            close_button(),
            Control::new(2, [188., 418., 90., 38.], "返回设置"),
            Control::new(3, [288., 418., 88., 38.], "完成"),
        ]
    }
    paint!(paint_shortcuts);
    unsafe fn activate(body: &RefCell<Self>, w: HWND, code: i32) {
        if !matches!(code, 1..=3) {
            return;
        }
        let mut st = body.borrow_mut();
        st.back_to_settings = code == 2;
        finish(w, &mut st.done);
    }
}

fn settings_controls(s: &SettingsSnap) -> Vec<Control> {
    let mut c = vec![Control::new(1, [380., 18., 32., 32.], "关闭")];
    for (i, (label, theme)) in [
        ("跟随系统", desktop::SYSTEM),
        ("浅色", desktop::LIGHT),
        ("深色", desktop::DARK),
    ]
    .into_iter()
    .enumerate()
    {
        c.push(Control::new(
            10 + i as i32,
            [24. + 130. * i as f32, 86., 122., 66.],
            switch(label, s.theme == theme),
        ));
    }
    for (i, (label, on)) in [
        ("展开账号侧栏", !s.collapsed),
        ("开机自动启动", s.autostart),
        ("启动时自动接入候选窗口", s.auto_attach),
        ("自动检查更新", s.auto_check_update),
    ]
    .into_iter()
    .enumerate()
    {
        c.push(Control::new(
            20 + i as i32,
            [24., 168. + 58. * i as f32, 384., 58.],
            switch(label, on),
        ));
    }
    use updater::UpdateView::*;
    let release = Control::new(43, [242., 416., 56., 28.], "发布页");
    match &s.update {
        Idle | UpToDate => c.push(Control::new(40, [312., 416., 84., 28.], "检查更新")),
        Available { .. } => c.extend([
            release,
            Control::new(41, [304., 416., 92., 28.], "立即更新"),
        ]),
        Downloading { .. } => c.push(Control::new(42, [332., 416., 64., 28.], "取消更新")),
        Error {
            can_retry_download, ..
        } => c.extend([
            release,
            Control::new(
                if *can_retry_download { 41 } else { 40 },
                [308., 416., 88., 28.],
                "重试",
            ),
        ]),
        Checking | Applying { .. } => {}
    }
    c.extend([
        Control::new(30, [24., 498., 88., 32.], "窗口管理"),
        Control::new(31, [156., 498., 80., 32.], "快捷键"),
        Control::new(3, [24., 564., 86., 38.], "退出应用"),
        Control::new(2, [324., 564., 84., 38.], "完成"),
    ]);
    c
}

impl Panel for SettingsState<'_> {
    const CAPTION: f32 = 54.;
    fn title(&self) -> String {
        format!(
            "设置，WeDock {}，{}",
            self.snap.current_version,
            self.snap.status.as_deref().unwrap_or_default()
        )
    }
    fn controls(&self) -> Vec<Control> {
        settings_controls(&self.snap)
    }
    paint!(paint_settings);
    unsafe fn activate(body: &RefCell<Self>, w: HWND, code: i32) {
        use SettingsAction::*;
        let action = match code {
            1 | 2 | 3 | 30 | 31 => {
                let mut st = body.borrow_mut();
                st.next = match code {
                    3 => Some(RequestExit),
                    30 => Some(OpenManage),
                    31 => Some(OpenShortcuts),
                    _ => None,
                };
                return finish(w, &mut st.done);
            }
            REFRESH => Refresh,
            10 => SetTheme(desktop::SYSTEM),
            11 => SetTheme(desktop::LIGHT),
            12 => SetTheme(desktop::DARK),
            20 => ToggleSidebar,
            21 => ToggleAutostart,
            22 => ToggleAutoAttach,
            23 => ToggleAutoCheckUpdate,
            40 => CheckUpdate,
            41 => StartUpdate,
            42 => CancelUpdate,
            43 => OpenReleasePage,
            _ => return,
        };
        let Some(call) = body.borrow_mut().on_action.take() else {
            return;
        };
        let snap = call(w, action);
        let dark = snap.dark;
        let applying = matches!(snap.update, updater::UpdateView::Applying { .. });
        {
            let mut st = body.borrow_mut();
            st.on_action = Some(call);
            st.snap = snap;
            if applying {
                finish(w, &mut st.done)
            }
        }
        if matches!(code, REFRESH | 10..=12) {
            apply_rounded_window(w, dark, palette(dark));
        }
    }
}

struct Viewport {
    top: f32,
    height: f32,
    row: f32,
}
const MANAGE: Viewport = Viewport {
    top: 88.,
    height: 246.,
    row: 60.,
};
const ADD: Viewport = Viewport {
    top: 238.,
    height: 156.,
    row: 52.,
};
impl Viewport {
    fn scroll(&self, rows: usize, current: f32, delta: f32, target: i32) -> f32 {
        let max = (rows as f32 * self.row - self.height).max(0.);
        let mut next = current - delta * self.row / 120.;
        if target >= 100 {
            let y = ((target - 100) / 2) as f32 * self.row;
            next = next.clamp(y + self.row - self.height, y);
        }
        next.clamp(0., max)
    }
    fn controls(&self, rows: &[ManageRow], scroll: f32) -> Vec<Control> {
        let mut controls = vec![close_button()];
        let manage = self.top == MANAGE.top;
        if !manage {
            controls.push(Control::new(2, [24., 92., 352., 104.], "启动微信"));
        }
        for (i, row) in rows.iter().enumerate() {
            let code = 100 + i as i32 * 2;
            let y = self.top + i as f32 * self.row - scroll + if manage { 12. } else { 10. };
            let height = if manage { 34. } else { 32. };
            if !row.embedded {
                controls.push(Control::new(
                    code + 1,
                    [246., y, 58., height],
                    format!("定位 {}", row.name),
                ));
            }
            let action = if row.embedded {
                "弹出"
            } else if row.failed.is_some() {
                "重试"
            } else {
                "接入"
            };
            controls.push(Control::new(
                code,
                [312., y, 64., height],
                format!("{action} {}", row.name),
            ));
        }
        for c in controls.iter_mut().filter(|c| c.code >= 100) {
            c.clip_y(self.top, self.top + self.height);
        }
        controls
    }
}

impl Panel for ManageState<'_> {
    fn title(&self) -> String {
        format!("窗口管理，{}", self.status)
    }
    fn controls(&self) -> Vec<Control> {
        let mut c = MANAGE.controls(&self.rows, self.scroll);
        c.extend([
            Control::new(2, [24., 348., 90., 30.], "刷新列表"),
            Control::new(3, [300., 348., 76., 30.], "添加账号"),
            Control::new(4, [154., 398., 90., 38.], "返回设置"),
            Control::new(
                5,
                [254., 398., 122., 38.],
                if self.rows.iter().any(|r| !r.embedded) {
                    "一键接入"
                } else {
                    "完成"
                },
            ),
        ]);
        c
    }
    fn hit(&self, x: f32, y: f32) -> i32 {
        manage_hit(self, x, y)
    }
    fn scroll(&mut self, delta: f32, target: i32) {
        self.scroll = MANAGE.scroll(self.rows.len(), self.scroll, delta, target);
    }
    paint!(paint_manage);
    unsafe fn activate(body: &RefCell<Self>, w: HWND, code: i32) {
        use ManageAction::*;
        let action = {
            let mut st = body.borrow_mut();
            match code {
                1 | 3 | 4 => {
                    st.next = match code {
                        3 => Some(OpenAdd),
                        4 => Some(BackSettings),
                        _ => None,
                    };
                    return finish(w, &mut st.done);
                }
                REFRESH | 2 => Refresh,
                5 => {
                    let ids: Vec<_> = st
                        .rows
                        .iter()
                        .filter(|r| !r.embedded)
                        .map(|r| r.id)
                        .collect();
                    if ids.is_empty() {
                        return finish(w, &mut st.done);
                    }
                    st.busy = true;
                    AttachAll(ids)
                }
                h if h >= 100 => {
                    let Some(row) = st.rows.get(((h - 100) / 2) as usize) else {
                        return;
                    };
                    if h % 2 == 1 {
                        Locate(row.id)
                    } else if row.embedded {
                        Detach(row.id)
                    } else {
                        Attach(row.id)
                    }
                }
                _ => return,
            }
        };
        let Some(call) = body.borrow_mut().on_action.take() else {
            return;
        };
        let (rows, status) = call(action);
        let mut st = body.borrow_mut();
        st.on_action = Some(call);
        st.rows = rows;
        st.status = status;
        st.busy = false;
        st.scroll(0., 0);
    }
}

impl Panel for AddState<'_> {
    fn title(&self) -> String {
        format!("添加账号，已发现 {} 个独立窗口", self.candidates.len())
    }
    fn controls(&self) -> Vec<Control> {
        let mut c = ADD.controls(&self.candidates, self.scroll);
        c.extend([
            Control::new(4, [24., 404., 90., 38.], "刷新列表"),
            Control::new(5, [292., 404., 84., 38.], "完成"),
        ]);
        c
    }
    fn hit(&self, x: f32, y: f32) -> i32 {
        add_hit(self, x, y)
    }
    fn scroll(&mut self, delta: f32, target: i32) {
        self.scroll = ADD.scroll(self.candidates.len(), self.scroll, delta, target);
    }
    paint!(paint_add);
    unsafe fn activate(body: &RefCell<Self>, w: HWND, code: i32) {
        use AddAction::*;
        let action = match code {
            1 | 5 => return finish(w, &mut body.borrow_mut().done),
            REFRESH | 4 => Refresh,
            2 => Launch(Kind::WeChat),
            h if h >= 100 => {
                let st = body.borrow();
                let Some(row) = st.candidates.get(((h - 100) / 2) as usize) else {
                    return;
                };
                if h % 2 == 1 {
                    Locate(row.id)
                } else {
                    Attach(row.id)
                }
            }
            _ => return,
        };
        let Some(call) = body.borrow_mut().on_action.take() else {
            return;
        };
        let (rows, close) = call(action);
        let mut st = body.borrow_mut();
        st.on_action = Some(call);
        st.candidates = rows;
        st.scroll(0., 0);
        if close {
            finish(w, &mut st.done);
        }
    }
}
