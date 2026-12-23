//! Read-only navigation badge. A missing UIA signal is not a read receipt.
use super::*;
use windows::Win32::UI::Accessibility::{
    IUIAutomation, IUIAutomationElement, TreeScope_Descendants, UIA_ClassNamePropertyId,
};

fn parse_label(label: &str) -> Option<badge::Badge> {
    let label = label.trim();
    let split = label
        .find(|c: char| c.is_whitespace() || matches!(c, '(' | '（' | '[' | '【'))
        .unwrap_or(label.len());
    let (tab, suffix) = label.split_at(split);
    if !matches!(tab, "微信" | "聊天")
        && !tab.eq_ignore_ascii_case("chats")
        && !tab.eq_ignore_ascii_case("wechat")
    {
        return None;
    }
    let mut number = suffix.trim();
    if number.is_empty() {
        return Some(badge::Badge::None);
    }
    for (open, close) in [('(', ')'), ('（', '）'), ('[', ']'), ('【', '】')] {
        if let Some(inner) = number.strip_prefix(open) {
            number = inner.strip_suffix(close)?.trim();
            break;
        }
    }
    let digits = number.strip_suffix('+').unwrap_or(number);
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    match digits.parse::<u32>().ok()? {
        0 if number.ends_with('+') => None,
        0 => Some(badge::Badge::None),
        n => Some(badge::Badge::Count(n)),
    }
}

fn in_rail(x: i32, y: i32, w: i32, h: i32, dpi: i32) -> bool {
    let px = |dip| (dip * dpi.clamp(96, 768) + 48) / 96;
    (12..=px(112)).contains(&w)
        && (12..=px(96)).contains(&h)
        // Qt reports the tab at the outer left border (-1 physical pixel
        // on the 150% scale client); its right edge must still be in the rail.
        && (-2..=px(112) - w).contains(&x)
        && (0..=px(280) - h).contains(&y)
}

unsafe fn read_tab(
    tab: &IUIAutomationElement,
    hwnd: HWND,
    pid: u32,
    dpi: i32,
    bounds: &RECT,
) -> Option<badge::Badge> {
    if tab.CurrentProcessId().ok()? as u32 != pid {
        return None;
    }
    // Both docked accounts occupy the same screen rectangle. Never hit-test
    // the foreground window to attribute a background tab.
    let rect = tab.CurrentBoundingRectangle().ok()?;
    let width = rect.right.checked_sub(rect.left)?;
    let height = rect.bottom.checked_sub(rect.top)?;
    let mut origin = POINT {
        x: rect.left,
        y: rect.top,
    };
    if ScreenToClient(hwnd, &mut origin) == 0
        || !in_rail(origin.x, origin.y, width, height, dpi)
        || origin.x + width > bounds.right
        || origin.y + height > bounds.bottom
    {
        return None;
    }
    let name = tab.CurrentName().ok()?;
    if name.len() > 64 {
        return None;
    }
    parse_label(&name.to_string())
}

pub(super) unsafe fn tab_badge(uia: &IUIAutomation, hwnd: HWND, pid: u32) -> Option<badge::Badge> {
    use windows::Win32::System::Variant::VariantClear;
    let owns_window = || {
        let mut actual = 0;
        GetWindowThreadProcessId(hwnd, &mut actual) != 0 && actual == pid
    };
    let mut bounds = RECT::default();
    if !owns_window() || IsHungAppWindow(hwnd) != 0 || GetClientRect(hwnd, &mut bounds) == 0 {
        return None;
    }
    let dpi = GetDpiForWindow(hwnd) as i32;
    let root = uia
        .ElementFromHandle(windows::Win32::Foundation::HWND(hwnd))
        .ok()?;
    if root.CurrentProcessId().ok()? as u32 != pid {
        return None;
    }
    // Filter in UIA. Do not enumerate sessions, navigate, or invoke controls.
    let mut value = variant_bstr("mmui::XTabBarItem");
    let condition = uia.CreatePropertyCondition(UIA_ClassNamePropertyId, &value);
    let _ = VariantClear(&mut value);
    let tabs = root.FindAll(TreeScope_Descendants, &condition.ok()?).ok()?;
    let count = tabs.Length().ok()?;
    if !(1..=16).contains(&count) {
        return None;
    }
    let deadline = Instant::now() + Duration::from_millis(250);
    let mut found = None;
    for index in 0..count {
        if Instant::now() >= deadline {
            return None;
        }
        let tab = tabs.GetElement(index).ok()?;
        if let Some(value) = read_tab(&tab, hwnd, pid, dpi, &bounds) {
            if found.replace(value).is_some() {
                return None; // ambiguous ownership: preserve the previous signal
            }
        }
    }
    found.filter(|_| owns_window())
}

#[cfg(test)]
mod tests {
    use super::*;
    use badge::Badge;

    #[test]
    fn navigation_badge_changes_without_a_title_change() {
        assert_eq!(parse_label("微信 3"), Some(Badge::Count(3)));
        assert_eq!(parse_label("微信"), Some(Badge::None));
        assert_eq!(parse_label(" 聊天　99+ "), Some(Badge::Count(99)));
        assert_eq!(parse_label("微信（12）"), Some(Badge::Count(12)));
        assert_eq!(parse_label("Chats (4)"), Some(Badge::Count(4)));
        assert_eq!(parse_label("WeChat 0"), Some(Badge::None));
        assert_eq!(parse_label("chats"), Some(Badge::None));
    }

    #[test]
    fn unknown_labels_never_clear_or_invent_a_count() {
        for label in [
            "",
            "微信支付 3",
            "微信3",
            "3",
            "通讯录 3",
            "文件传输助手",
            "聊天 3 4",
            "微信 [3)",
            "微信 +1",
            "微信 -3",
            "微信 0+",
            "微信 4294967296",
            "微信 3 条新闻",
            "WeChat Pay 2",
            "Chats2",
            "微信\0 2",
        ] {
            assert_eq!(parse_label(label), None, "{label:?}");
        }
    }

    #[test]
    fn navigation_must_stay_in_the_clients_left_rail() {
        assert!(in_rail(12, 80, 40, 36, 96));
        assert!(in_rail(12, 80, 40, 36, 144));
        assert!(in_rail(36, 240, 120, 108, 288));
        assert!(!in_rail(156, 80, 40, 36, 96));
        assert!(in_rail(-1, 141, 90, 54, 144));
        assert!(!in_rail(-4, 80, 40, 36, 96));
        assert!(!in_rail(12, 350, 40, 36, 96));
        assert!(!in_rail(12, 80, 0, 36, 96));
        assert!(!in_rail(i32::MAX, 80, 40, 36, 96));
    }
}
