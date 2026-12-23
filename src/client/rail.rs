use super::*;
use badge::Badge;

// Only Weixin 4's hardware-rendered client with a matching full-size surface
// has this layout. Coordinates are client-relative DIPs, not outer Qt bounds.
struct Rail {
    hwnd: HWND,
    dpi: usize,
    bottom: i32,
}

impl Rail {
    unsafe fn new(hwnd: HWND, pid: u32) -> Option<Self> {
        let (sub, x, y) = badge::find_render_subwindow(hwnd)?;
        let mut owner = 0;
        let mut client = RECT::default();
        let mut surface = RECT::default();
        let dpi = GetDpiForWindow(hwnd).max(96) as usize;
        if GetWindowThreadProcessId(sub, &mut owner) == 0
            || owner != pid
            || x.abs() > 3
            || y.abs() > 3
            || dpi > 576
            || IsWindowVisible(sub) == 0
            || GetClientRect(hwnd, &mut client) == 0
            || GetClientRect(sub, &mut surface) == 0
            || (client.right - surface.right).abs() > 4
            || (client.bottom - surface.bottom).abs() > 4
            || client.right < dpi as i32 * 4
            || client.bottom < dpi as i32 * 3
        {
            return None;
        }
        Some(Self {
            hwnd,
            dpi,
            bottom: client.bottom,
        })
    }

    unsafe fn crop<T>(
        &self,
        bounds: [i32; 4],
        inspect: impl FnOnce(&[u32], usize) -> Option<T>,
    ) -> Option<T> {
        let [left, top, right, bottom] = bounds.map(|v| (v * self.dpi as i32 + 48) / 96);
        let bottom = bottom.min(self.bottom);
        let tl = POINT { x: left, y: top };
        let mut pos = tl;
        if ClientToScreen(self.hwnd, &mut pos) == 0 {
            return None;
        }
        let br = windows::Win32::Foundation::RECT {
            left: pos.x,
            top: pos.y,
            right: pos.x + right - left,
            bottom: pos.y + bottom - top,
        };
        read_visible(self.hwnd, br, tl, |bytes, width, _| {
            // read_visible supplies an aligned, top-down 32bpp GDI DIB.
            let (prefix, pixels, tail) = bytes.align_to::<u32>();
            if !prefix.is_empty() || !tail.is_empty() {
                return None;
            }
            inspect(pixels, width)
        })
    }

    // Only the conversation column can provide positive evidence from a
    // partial crop. Leave portrait and navigation reads all-or-nothing.
    unsafe fn rows(&self) -> Option<Badge> {
        let px = |dip: i32| (dip * self.dpi as i32 + 48) / 96;
        let mut anchor = POINT {
            x: px(108),
            y: px(60),
        };
        if ClientToScreen(self.hwnd, &mut anchor) == 0 {
            return None;
        }
        let monitor = MonitorFromPoint(anchor, MONITOR_DEFAULTTONULL);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return None;
        }
        let available = info.rcWork.bottom - anchor.y;
        if available <= 0 {
            return None;
        }
        let visible = Self {
            bottom: self.bottom.min(px(60) + available),
            ..*self
        };
        let complete = column_complete(visible.bottom, self.bottom, px(1180));
        visible.crop([100, 60, 116, 1180], |data, w| {
            row_badge(data, w, self.dpi, complete)
        })
    }
}

fn column_complete(visible_bottom: i32, client_bottom: i32, limit: i32) -> bool {
    visible_bottom >= client_bottom.min(limit)
}

fn portrait(data: &[u32], w: usize, dpi: usize) -> Option<Avatar> {
    let px = |dip: usize| (dip * dpi + 48) / 96;
    let side = px(36);
    let x = (w - side) / 2;
    // A plain margin on both sides distinguishes the rail from a dialog or chat.
    let rows: Vec<_> = data
        .chunks_exact(w)
        .map(|row| {
            let bg = row[px(4)] & 0xffffff;
            let similar = |v: u32| {
                (0..3).all(|n| ((bg >> (n * 8)) & 255u32).abs_diff((v >> (n * 8)) & 255u32) < 16)
            };
            similar(row[w - px(4)])
                && row[x..x + side].iter().filter(|&&v| !similar(v)).count() > side / 3
        })
        .collect();
    let first = rows.iter().position(|&v| v)?;
    let end = rows.iter().rposition(|&v| v)? + 1;
    if first < px(4)
        || end > px(56)
        || (end - first).abs_diff(side) > px(5)
        || rows.iter().filter(|&&v| v).count() < px(25)
    {
        return None;
    }
    let y = (first + end - side) / 2;
    // Keep a little actual rail color: extract_avatar uses the top-left
    // sample as the background to trim, not the first pixel of the photo.
    let pad = px(2).min(y).min(rows.len() - y - side);
    let bytes = unsafe {
        std::slice::from_raw_parts(data.as_ptr().cast::<u8>(), std::mem::size_of_val(data))
    };
    extract_avatar(
        bytes,
        w,
        rows.len(),
        x - pad,
        y - pad,
        side + 2 * pad,
        side + 2 * pad,
        Kind::WeChat,
    )
}

pub(super) unsafe fn avatar(hwnd: HWND, pid: u32) -> Option<Avatar> {
    let r = Rail::new(hwnd, pid)?;
    r.crop([0, 30, 60, 90], |data, w| portrait(data, w, r.dpi))
}

// The red dot is centered on the right edge of the row portrait. Reject
// broad red patches (portrait art) and isolated pixels (antialiasing).
fn has_dot(data: &[u32], w: usize, dpi: usize) -> bool {
    let px = |d: usize| (d * dpi + 48) / 96;
    let red = |p: u32| {
        let [b, g, r, _] = p.to_le_bytes();
        r > 230 && (50..115).contains(&g) && b.abs_diff(g) < 18
    };
    let mut height = 0;
    let mut widest = 0;
    for row in data.chunks_exact(w) {
        let mid = w / 2;
        if red(row[mid]) {
            let left = row[..mid].iter().rev().take_while(|p| red(**p)).count();
            let right = row[mid..].iter().take_while(|p| red(**p)).count();
            height += 1;
            widest = widest.max(left + right);
        } else {
            if (px(6)..=px(11)).contains(&height)
                && widest.abs_diff(height) <= px(2)
                && widest <= px(11)
            {
                return true;
            }
            height = 0;
            widest = 0;
        }
    }
    false
}

fn row_badge(data: &[u32], w: usize, dpi: usize, complete: bool) -> Option<Badge> {
    if has_dot(data, w, dpi) {
        Some(Badge::Dot)
    } else {
        complete.then_some(Badge::None)
    }
}

pub(super) unsafe fn visible_badge(
    hwnd: HWND,
    pid: u32,
    templates: &mut Option<badge::Templates>,
) -> Option<Badge> {
    let rail = Rail::new(hwnd, pid)?;
    let (signal, chat_active) = rail.crop([16, 86, 59, 130], |data, w| {
        let green = data
            .iter()
            .filter(|p| {
                let [b, g, r, _] = p.to_le_bytes();
                r < 60 && g > 140 && b > 60 && b < 180
            })
            .count();
        let active = green > rail.dpi * rail.dpi / 160;
        let templates = templates.get_or_insert_with(|| badge::Templates::build());
        badge::detect(data, w, rail.dpi, templates).map(|b| (b, active))
    })?;
    if signal != Badge::None || !chat_active {
        return Some(signal);
    }
    // A tab may show no number even when the list has red dots. Inspect
    // only the narrow badge column, never the text or conversation pane.
    rail.rows()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sample_limit_is_not_monitor_occlusion() {
        assert!(column_complete(1440, 1440, 1180));
        assert!(column_complete(1180, 1440, 1180));
        assert!(!column_complete(1179, 1440, 1180));
        assert!(!column_complete(899, 900, 1180));
    }
    #[test]
    fn clipped_column_cannot_clear_a_previous_dot() {
        let mut pixels = vec![0xeeeeee; 16 * 48];
        assert_eq!(row_badge(&pixels, 16, 96, false), None);
        assert_eq!(row_badge(&pixels, 16, 96, true), Some(Badge::None));
        for y in 10..18 {
            pixels[y * 16 + 4..y * 16 + 12].fill(0xff4d4f);
        }
        assert_eq!(row_badge(&pixels, 16, 96, false), Some(Badge::Dot));
        assert_eq!(row_badge(&pixels[..16 * 17], 16, 96, false), None);
    }

    #[test]
    fn native_rail_portrait_is_local_to_the_top_square() {
        for dpi in [96, 120, 144, 192, 288] {
            let px = |v: usize| (v * dpi + 48) / 96;
            let (w, h) = (px(60), px(60));
            let mut pixels = vec![0x737476u32; w * h];
            assert!(portrait(&pixels, w, dpi).is_none());
            for y in px(12)..px(48) {
                for x in px(12)..px(48) {
                    pixels[y * w + x] = if x < w / 2 { 0xdf7860 } else { 0x213340 };
                }
            }
            let result = portrait(&pixels, w, dpi).unwrap();
            assert!(result.side.abs_diff(px(36)) <= 2);
            pixels.fill(0);
            assert!(portrait(&pixels, w, dpi).is_none());
        }
    }

    #[test]
    fn row_dots_must_be_small_isolated_and_centered() {
        let width = 24;
        let mut pixels = vec![0xeeeeee; width * 200];
        assert!(!has_dot(&pixels, width, 144));
        for y in 28..41 {
            for x in 6..19 {
                if (x as i32 - 12).pow(2) + (y as i32 - 34).pow(2) <= 36 {
                    pixels[y * width + x] = 0xff4d4f;
                }
            }
        }
        assert!(has_dot(&pixels, width, 144));
        for y in 28..41 {
            pixels[y * width..y * width + 20].fill(0xfe5050);
        }
        assert!(!has_dot(&pixels, width, 144));
    }
}
