//! One reentrancy-safe message boundary for the seven painted surfaces.
//! GWLP_USERDATA always points to a shared Dialog, never to &mut panel data.
use super::*;
use std::cell::Cell;

pub(crate) const REFRESH: i32 = -1;
pub(crate) const INPUT: i32 = -2;
pub(crate) const CLOSE: i32 = 1;

#[derive(Clone, Debug)]
pub(crate) struct Control {
    pub code: i32,
    pub rect: [f32; 4],
    pub label: String,
}

impl Control {
    pub(crate) fn new(code: i32, rect: [f32; 4], label: impl Into<String>) -> Self {
        Self {
            code,
            rect,
            label: label.into(),
        }
    }
    pub(crate) fn contains(&self, x: f32, y: f32) -> bool {
        let [l, t, w, h] = self.rect;
        x >= l && x < l + w && y >= t && y < t + h
    }
    pub(crate) fn clip_y(&mut self, top: f32, bottom: f32) {
        let y = self.rect[1];
        self.rect[1] = y.max(top);
        self.rect[3] = ((y + self.rect[3]).min(bottom) - self.rect[1]).max(0.);
    }
}

pub(crate) trait Panel: Sized {
    const CAPTION: f32 = 0.;
    const MENU: bool = false;
    const DEFAULT: i32 = 0;
    fn controls(&self) -> Vec<Control>;
    fn title(&self) -> String;
    fn hit(&self, x: f32, y: f32) -> i32 {
        self.controls()
            .iter()
            .find(|c| c.contains(x, y))
            .map_or(0, |c| c.code)
    }
    fn scroll(&mut self, _delta: f32, _target: i32) {}
    fn command(&self, _cmd: u16) -> i32 {
        0
    }
    unsafe fn dpi(_body: &RefCell<Self>, _dpi: i32) {}
    unsafe fn extra(
        _body: &RefCell<Self>,
        _w: HWND,
        _m: u32,
        _wp: usize,
        _lp: isize,
    ) -> Option<isize> {
        None
    }
    unsafe fn paint(&mut self, w: HWND, dc: HDC, hover: i32, focus: i32);
    // Never hold a body borrow when entering the owner or a modal API.
    unsafe fn activate(body: &RefCell<Self>, w: HWND, code: i32);
}

pub(crate) struct Dialog<T> {
    pub body: RefCell<T>,
    pressed: Cell<i32>,
    hover: Cell<i32>,
    focus: Cell<i32>,
    busy: Cell<bool>,
    refresh_pending: Cell<bool>,
}

pub(crate) unsafe fn dpi_changed(w: HWND, lp: isize) {
    if lp == 0 {
        return;
    }
    let r = *(lp as *const RECT);
    SetWindowPos(
        w,
        null_mut(),
        r.left,
        r.top,
        r.right - r.left,
        r.bottom - r.top,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    InvalidateRect(w, null(), 0);
}

impl<T: Panel> Dialog<T> {
    // Keep temporary RefCell borrows out of GetMessage / nested sent messages.
    pub(crate) fn running(&self, done: impl FnOnce(&T) -> bool) -> bool {
        !done(&self.body.borrow())
    }
    pub(crate) fn new(body: T) -> Self {
        Self {
            body: RefCell::new(body),
            pressed: Cell::new(0),
            hover: Cell::new(0),
            focus: Cell::new(T::DEFAULT),
            busy: Cell::new(false),
            refresh_pending: Cell::new(false),
        }
    }

    /// The modal owner must keep this value alive until GWLP_USERDATA is cleared.
    pub(crate) unsafe fn bind(&self, w: HWND) {
        SetWindowLongPtrW(w, GWLP_USERDATA, self as *const _ as isize);
    }

    pub(crate) unsafe fn from_hwnd<'a>(w: HWND) -> Option<&'a Self> {
        (GetWindowLongPtrW(w, GWLP_USERDATA) as *const Self).as_ref()
    }

    unsafe fn invoke(&self, w: HWND, code: i32) {
        if self.body.try_borrow_mut().is_err() || self.busy.replace(true) {
            if code == REFRESH {
                self.refresh_pending.set(true);
            }
            return;
        }
        T::activate(&self.body, w, code);
        self.busy.set(false);
        if IsWindow(w) == 0 {
            return;
        }
        if self.refresh_pending.replace(false) {
            PostMessageW(w, ui::DIALOG_REFRESH, 0, 0);
        }
        InvalidateRect(w, null(), 0);
    }

    unsafe fn set_hover(&self, w: HWND, hit: i32) {
        if self.hover.replace(hit) != hit {
            InvalidateRect(w, null(), 0);
        }
    }

    unsafe fn key(&self, w: HWND, key: u16) {
        if key == VK_ESCAPE {
            return self.invoke(w, CLOSE);
        }
        let Some(controls) = self.body.try_borrow().ok().map(|st| st.controls()) else {
            return;
        };
        if controls.is_empty() {
            return;
        }
        let current = self.focus.get();
        let idx = controls.iter().position(|c| c.code == current);
        if matches!(key, VK_RETURN | VK_SPACE) {
            if let Some(i) = idx {
                self.invoke(w, controls[i].code)
            }
            return;
        }
        let back = match key {
            VK_UP | VK_LEFT => true,
            VK_DOWN | VK_RIGHT => false,
            VK_TAB => GetKeyState(VK_SHIFT as i32) < 0,
            _ => return,
        };
        let count = controls.len();
        let next = match idx {
            Some(i) if back => (i + count - 1) % count,
            Some(i) => (i + 1) % count,
            None if back => count - 1,
            None => 0,
        };
        let code = controls[next].code;
        self.focus.set(code);
        self.hover.set(0);
        if let Ok(mut st) = self.body.try_borrow_mut() {
            st.scroll(0., code)
        }
        if code == INPUT {
            SetFocus(GetDlgItem(w, 103));
        } else {
            SetFocus(w);
        }
        InvalidateRect(w, null(), 0);
        NotifyWinEvent(EVENT_OBJECT_FOCUS, w, OBJID_CLIENT, next as i32 + 1);
    }

    unsafe fn pointer(&self, w: HWND, m: u32, lp: isize) {
        let s = 96. / GetDpiForWindow(w).max(96) as f32;
        let x = lp as i16 as f32 * s;
        let y = (lp >> 16) as i16 as f32 * s;
        let hit = self.body.try_borrow().map_or(0, |st| st.hit(x, y));
        match m {
            WM_MOUSEMOVE => {
                let mut ev = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: w,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut ev);
                if T::MENU && self.hover.get() != hit {
                    self.focus.set(hit);
                }
                self.set_hover(w, hit);
            }
            WM_LBUTTONDOWN => {
                self.pressed.set(hit);
                if hit > 0 {
                    self.focus.set(hit);
                    SetFocus(w);
                    SetCapture(w);
                    InvalidateRect(w, null(), 0);
                }
            }
            WM_LBUTTONUP => {
                let pressed = self.pressed.replace(0);
                if GetCapture() == w {
                    ReleaseCapture();
                }
                if hit > 0 && pressed == hit {
                    self.invoke(w, hit);
                }
            }
            _ => {}
        }
    }

    unsafe fn render(&self, w: HWND, dc: HDC) {
        if let Ok(mut st) = self.body.try_borrow_mut() {
            st.paint(w, dc, self.hover.get(), self.focus.get());
        }
        if !self.busy.get() && self.pressed.get() == 0 && self.refresh_pending.replace(false) {
            PostMessageW(w, ui::DIALOG_REFRESH, 0, 0);
        }
    }

    pub(crate) unsafe extern "system" fn proc(w: HWND, m: u32, wp: usize, lp: isize) -> isize {
        let Some(d) = Self::from_hwnd(w) else {
            return DefWindowProcW(w, m, wp, lp);
        };
        match m {
            WM_ERASEBKGND => return 1,
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(w, &mut ps);
                d.render(w, dc);
                EndPaint(w, &ps);
            }
            WM_PRINTCLIENT => d.render(w, wp as HDC),
            WM_DPICHANGED => {
                dpi_changed(w, lp);
                if d.body.try_borrow_mut().is_ok() {
                    T::dpi(&d.body, (wp as u16).max(96) as i32);
                }
            }
            WM_GETOBJECT if lp as i32 == -25 => {
                let Ok(st) = d.body.try_borrow() else {
                    return 0;
                };
                let (title, controls) = (st.title(), st.controls());
                drop(st);
                return access::expose(w, wp, lp, title, controls, d.focus.get());
            }
            WM_NCHITTEST if T::CAPTION > 0. => {
                let mut pt = POINT {
                    x: lp as i16 as i32,
                    y: (lp >> 16) as i16 as i32,
                };
                ScreenToClient(w, &mut pt);
                let s = 96. / GetDpiForWindow(w).max(96) as f32;
                let (x, y) = (pt.x as f32 * s, pt.y as f32 * s);
                if y < T::CAPTION && d.body.try_borrow().is_ok_and(|st| st.hit(x, y) == 0) {
                    return HTCAPTION as isize;
                }
                return HTCLIENT as isize;
            }
            WM_CLOSE => d.invoke(w, CLOSE),
            WM_ACTIVATE if T::MENU && wp as u16 == WA_INACTIVE as u16 => d.invoke(w, CLOSE),
            ui::DIALOG_REFRESH => {
                if d.pressed.get() != 0 {
                    d.refresh_pending.set(true);
                } else {
                    d.invoke(w, REFRESH)
                }
            }
            WM_COMMAND => {
                let cmd = d.body.try_borrow().map_or(0, |st| st.command(wp as u16));
                if cmd != 0 {
                    d.invoke(w, cmd)
                }
            }
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP => {
                if !d.busy.get() {
                    d.pointer(w, m, lp)
                }
            }
            WM_MOUSEWHEEL => {
                if d.pressed.get() == 0 {
                    if d.focus.get() >= 100 && !T::MENU {
                        d.focus.set(0);
                    }
                    if let Ok(mut st) = d.body.try_borrow_mut() {
                        st.scroll((wp >> 16) as i16 as f32, 0)
                    }
                    d.hover.set(0);
                    InvalidateRect(w, null(), 0);
                }
            }
            WM_MOUSELEAVE => {
                if T::MENU && d.hover.get() != 0 {
                    d.focus.set(0);
                }
                d.set_hover(w, 0);
            }
            WM_CANCELMODE | WM_CAPTURECHANGED => {
                d.pressed.set(0);
                d.set_hover(w, 0);
                if d.refresh_pending.replace(false) {
                    PostMessageW(w, ui::DIALOG_REFRESH, 0, 0);
                }
                if m == WM_CANCELMODE && GetCapture() == w {
                    ReleaseCapture();
                }
            }
            WM_KEYDOWN => {
                if !d.busy.get() && d.pressed.get() == 0 {
                    d.key(w, wp as u16);
                }
            }
            WM_CHAR if matches!(wp as u16, VK_TAB | VK_SPACE | VK_RETURN | VK_ESCAPE) => {}
            _ => {
                return T::extra(&d.body, w, m, wp, lp)
                    .unwrap_or_else(|| DefWindowProcW(w, m, wp, lp))
            }
        }
        0
    }

    pub(crate) fn input_focus(&self) {
        self.focus.set(INPUT);
    }
}

pub(crate) unsafe fn focus_ring<T: Panel>(st: &T, c: &Canvas, key: i32, p: ui::Palette) {
    if key <= 0 {
        return;
    }
    if let Some(control) = st
        .controls()
        .iter()
        .find(|c| c.code == key && c.rect[3] > 0.)
    {
        let [x, y, w, h] = control.rect;
        c.stroke([x - 1., y - 1., w + 2., h + 2.], 6., 2., p.paper);
        c.stroke([x - 2., y - 2., w + 4., h + 4.], 7., 1.5, p.ink);
    }
}
