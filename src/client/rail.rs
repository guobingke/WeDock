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
    )
}

pub(super) unsafe fn avatar(hwnd: HWND, pid: u32) -> Option<Avatar> {
    let r = Rail::new(hwnd, pid)?;
    r.crop([0, 30, 60, 90], |data, w| portrait(data, w, r.dpi))
}

pub(super) unsafe fn visible_badge(
    hwnd: HWND,
    pid: u32,
    templates: &mut Option<badge::Templates>,
) -> Option<Badge> {
    let rail = Rail::new(hwnd, pid)?;
    // Only inspect Weixin's chat tab. Dots on conversation portraits,
    // service feeds and Discover must never affect notification state.
    rail.crop([16, 86, 59, 130], |data, w| {
        let templates = templates.get_or_insert_with(|| badge::Templates::build());
        badge::detect(data, w, rail.dpi, templates)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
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
}
