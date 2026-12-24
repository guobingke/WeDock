//! Read-only UIA fragments for painted controls. COM callbacks may run on worker
//! threads: they see immutable strings and bounds, never the owner's RefCell,
//! a borrowed Rust reference, chat contents, or a command dispatch channel.
#![allow(non_snake_case, non_upper_case_globals)]
use super::{ui, Control};
use std::sync::Arc;
use windows::core::{implement, Error, IUnknown, Result};
use windows::Win32::{
    Foundation::{E_NOTIMPL, E_OUTOFMEMORY, HWND, LPARAM, WPARAM},
    System::{
        Com::SAFEARRAY,
        Ole::{SafeArrayCreateVector, SafeArrayDestroy, SafeArrayPutElement},
        Variant::{VARIANT, VT_I4},
    },
    UI::Accessibility::*,
};
use windows_sys::Win32::{
    Foundation::{HWND as RawHwnd, POINT},
    Graphics::Gdi::ClientToScreen,
    UI::HiDpi::GetDpiForWindow,
};

struct Tree {
    hwnd: usize,
    title: String,
    controls: Vec<Control>,
    focus: i32,
    origin: (f64, f64),
    scale: f64,
    bounds: UiaRect,
}

#[implement(
    IRawElementProviderSimple,
    IRawElementProviderFragment,
    IRawElementProviderFragmentRoot
)]
struct Element {
    tree: Arc<Tree>,
    // Index zero denotes the container. Positive indices identify its painted children.
    index: usize,
}

impl Element_Impl {
    fn control(&self) -> Option<&Control> {
        self.tree.controls.get(self.index.wrapping_sub(1))
    }
    fn node(&self, index: usize) -> Result<IRawElementProviderFragment> {
        if index > self.tree.controls.len() {
            return Err(Error::empty());
        }
        Ok(Element {
            tree: self.tree.clone(),
            index,
        }
        .into())
    }
    fn focused(&self) -> bool {
        self.control().is_some_and(|c| c.code == self.tree.focus)
    }
    fn rect(&self) -> UiaRect {
        let Some(c) = self.control() else {
            return self.tree.bounds;
        };
        let [x, y, w, h] = c.rect.map(f64::from);
        let s = self.tree.scale;
        UiaRect {
            left: self.tree.origin.0 + x * s,
            top: self.tree.origin.1 + y * s,
            width: w * s,
            height: h * s,
        }
    }
}

impl IRawElementProviderSimple_Impl for Element_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider)
    }
    fn GetPatternProvider(&self, _: UIA_PATTERN_ID) -> Result<IUnknown> {
        Err(Error::empty())
    }
    fn GetPropertyValue(&self, id: UIA_PROPERTY_ID) -> Result<VARIANT> {
        let control = self.control();
        Ok(match id {
            UIA_ControlTypePropertyId => VARIANT::from(if control.is_some() {
                UIA_ButtonControlTypeId.0
            } else {
                UIA_PaneControlTypeId.0
            }),
            UIA_NamePropertyId => {
                VARIANT::from(control.map_or(self.tree.title.as_str(), |c| c.label.as_str()))
            }
            UIA_IsControlElementPropertyId
            | UIA_IsContentElementPropertyId
            | UIA_IsEnabledPropertyId => VARIANT::from(true),
            UIA_IsKeyboardFocusablePropertyId => VARIANT::from(control.is_some()),
            UIA_HasKeyboardFocusPropertyId => VARIANT::from(self.focused()),
            UIA_IsOffscreenPropertyId => VARIANT::from(control.is_some_and(|c| c.rect[3] <= 0.)),
            _ => VARIANT::default(),
        })
    }
    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        if self.index != 0 {
            return Err(Error::empty());
        }
        unsafe { UiaHostProviderFromHwnd(HWND(self.tree.hwnd as _)) }
    }
}

impl IRawElementProviderFragment_Impl for Element_Impl {
    fn Navigate(&self, direction: NavigateDirection) -> Result<IRawElementProviderFragment> {
        let n = self.tree.controls.len();
        match direction {
            NavigateDirection_Parent if self.index > 0 => self.node(0),
            NavigateDirection_FirstChild if self.index == 0 && n != 0 => self.node(1),
            NavigateDirection_LastChild if self.index == 0 && n != 0 => self.node(n),
            NavigateDirection_NextSibling if self.index > 0 && self.index < n => {
                self.node(self.index + 1)
            }
            NavigateDirection_PreviousSibling if self.index > 1 => self.node(self.index - 1),
            _ => Err(Error::empty()),
        }
    }
    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        if self.index == 0 {
            return Ok(std::ptr::null_mut());
        }
        unsafe {
            let ids = SafeArrayCreateVector(VT_I4, 0, 2);
            if ids.is_null() {
                return Err(Error::from_hresult(E_OUTOFMEMORY));
            }
            for (i, n) in [UiaAppendRuntimeId as i32, self.index as i32]
                .iter()
                .enumerate()
            {
                if let Err(e) = SafeArrayPutElement(ids, &(i as i32), std::ptr::from_ref(n).cast())
                {
                    let _ = SafeArrayDestroy(ids);
                    return Err(e);
                }
            }
            Ok(ids)
        }
    }
    fn BoundingRectangle(&self) -> Result<UiaRect> {
        Ok(self.rect())
    }
    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }
    fn SetFocus(&self) -> Result<()> {
        Err(Error::from_hresult(E_NOTIMPL))
    }
    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        Ok(Element {
            tree: self.tree.clone(),
            index: 0,
        }
        .into())
    }
}

impl IRawElementProviderFragmentRoot_Impl for Element_Impl {
    fn ElementProviderFromPoint(&self, x: f64, y: f64) -> Result<IRawElementProviderFragment> {
        let x = ((x - self.tree.origin.0) / self.tree.scale) as f32;
        let y = ((y - self.tree.origin.1) / self.tree.scale) as f32;
        let index = self
            .tree
            .controls
            .iter()
            .position(|c| c.contains(x, y))
            .map_or(0, |i| i + 1);
        self.node(index)
    }
    fn GetFocus(&self) -> Result<IRawElementProviderFragment> {
        let index = self
            .tree
            .controls
            .iter()
            .position(|c| c.code == self.tree.focus)
            .map_or(0, |i| i + 1);
        self.node(index)
    }
}

pub(crate) unsafe fn expose(
    w: RawHwnd,
    wp: usize,
    lp: isize,
    title: String,
    mut controls: Vec<Control>,
    focus: i32,
) -> isize {
    let mut origin = POINT::default();
    ClientToScreen(w, &mut origin);
    let r = ui::rect(w);
    let scale = GetDpiForWindow(w).max(96) as f64 / 96.;
    // Native EDIT exposes itself. Never mirror its current contents as an action.
    controls.retain(|c| c.code > 0 && !c.label.is_empty());
    let tree = Tree {
        hwnd: w as usize,
        title,
        controls,
        focus,
        origin: (origin.x as _, origin.y as _),
        scale,
        bounds: UiaRect {
            left: origin.x as _,
            top: origin.y as _,
            width: r.right as _,
            height: r.bottom as _,
        },
    };
    let provider: IRawElementProviderSimple = Element {
        tree: Arc::new(tree),
        index: 0,
    }
    .into();
    UiaReturnRawElementProvider(HWND(w), WPARAM(wp), LPARAM(lp), &provider).0
}

pub(crate) fn rail(view: &ui::HostView, l: &ui::Layout) -> (Vec<Control>, i32) {
    use ui::Hit::*;
    let mut controls = vec![];
    let mut focus = 0;
    let mut add = |hit, rect, label: String| {
        let code = controls.len() as i32 + 1;
        if view.keyboard_focus && view.focus == hit {
            focus = code
        }
        let mut control = Control::new(code, rect, label);
        if matches!(hit, Account(_) | Add | NoUnreadReset) {
            control.clip_y(l.account_clip[1], l.account_clip[1] + l.account_clip[3]);
        }
        controls.push(control);
    };
    add(
        Fold,
        l.fold_btn,
        if view.collapsed {
            "展开侧栏"
        } else {
            "收起侧栏"
        }
        .into(),
    );
    for (idx, (row, item)) in l.account_rows.iter().zip(&view.visible_items).enumerate() {
        let unread = if item.unread {
            format!("，{} 条未读", item.count)
        } else {
            String::new()
        };
        let current = if view.active_id == Some(item.id) {
            "当前账号，"
        } else {
            ""
        };
        add(
            Account(idx),
            *row,
            format!("{current}{}，{}{unread}", item.name, item.status),
        );
    }
    if let Some(rect) = l.no_unread_btn {
        add(NoUnreadReset, rect, "无未读，显示全部".into());
    }
    add(Add, l.add_btn, "添加账号".into());
    add(
        Filter,
        l.filter_btn,
        if view.only_unread {
            "显示全部"
        } else {
            "只看未读"
        }
        .into(),
    );
    add(NextUnread, l.next_btn, "下一个未读".into());
    add(Settings, l.settings_btn, "设置".into());
    add(WinMin, l.win_min, "最小化".into());
    add(WinMax, l.win_max, "最大化或还原".into());
    add(WinClose, l.win_close, "关闭".into());
    (controls, focus)
}

#[test]
fn fragment_geometry_focus_and_clipped_rows() {
    let mut hidden = Control::new(101, [10., 20., 80., 20.], "不可见");
    hidden.clip_y(90., 240.);
    assert!(!hidden.contains(20., 24.));
    let mut row = Control::new(102, [10., 80., 80., 30.], "接入");
    row.clip_y(90., 240.);
    assert_eq!(row.rect, [10., 90., 80., 20.]);
    let root: IRawElementProviderFragmentRoot = Element {
        tree: Arc::new(Tree {
            hwnd: 0,
            title: "窗口管理".into(),
            controls: vec![hidden, row],
            focus: 102,
            origin: (-500., 100.),
            scale: 1.5,
            bounds: UiaRect::default(),
        }),
        index: 0,
    }
    .into();
    unsafe {
        let focused = root.GetFocus().unwrap();
        let r = focused.BoundingRectangle().unwrap();
        assert_eq!((r.left, r.top, r.height), (-485., 235., 30.));
        let point = root.ElementProviderFromPoint(-480., 245.).unwrap();
        assert_eq!(point.BoundingRectangle().unwrap().left, r.left);
        let first = focused.Navigate(NavigateDirection_PreviousSibling).unwrap();
        assert_eq!(first.BoundingRectangle().unwrap().height, 0.);
        let runtime_id = focused.GetRuntimeId().unwrap();
        assert!(!runtime_id.is_null());
        SafeArrayDestroy(runtime_id).unwrap();
    }
}
