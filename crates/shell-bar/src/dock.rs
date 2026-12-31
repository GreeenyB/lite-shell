//! Portable floating-dock geometry. All widths are bounded by the usable monitor.
//! Essential controls are allocated before optional status or task buttons.
use super::layout::{bar_height, Item, LaunchSlot, Slots};
use shell_core::{ClockFormat, Density, DockLayout, WindowStyle};

#[derive(Clone, Copy)]
pub struct Content {
    pub files: bool,
    pub pins: usize,
    pub windows: usize,
    pub launcher: LaunchSlot,
    pub clock: ClockFormat,
    pub density: Density,
    pub style: WindowStyle,
    pub status: bool,
}
fn scaled(n: i32, d: u32) -> i32 {
    n * d.clamp(48, 768) as i32 / 96
}
fn dwidth(n: i32, d: Density) -> i32 {
    match d {
        Density::Compact => n * 9 / 10,
        Density::Normal => n,
        Density::Tall => n * 11 / 10,
    }
}
pub fn height(d: Density, dpi: u32) -> i32 {
    scaled(bar_height(d), dpi).clamp(1, 232)
}
pub fn margin(layout: DockLayout, dpi: u32) -> i32 {
    if matches!(layout, DockLayout::Floating) {
        scaled(7, dpi).clamp(1, 64)
    } else {
        0
    }
}
/// Replacement reserves only the 48-DIP normal row plus two 2-DIP
/// gaps, avoiding a large unused work-area strip.
pub fn replacement_gap(layout: DockLayout, dpi: u32) -> i32 {
    if layout == DockLayout::Floating {
        scaled(2, dpi).max(1)
    } else {
        0
    }
}
pub fn replacement_height(layout: DockLayout, density: Density, dpi: u32) -> i32 {
    height(density, dpi) + 2 * replacement_gap(layout, dpi)
}
/// Neutral COLORREF tint for the intentionally translucent, non-blurred dock.
pub(crate) fn panel_color(dark: bool) -> u32 {
    if dark {
        0x1e1816
    } else {
        0xfaf7f4
    }
} // RGB(22,24,30) / RGB(244,247,250)
fn gradient(top: u8, bottom: u8, y: i32, h: i32) -> u8 {
    let end = (h - 1).max(1);
    let y = y.clamp(0, end);
    (i64::from(top) + (i64::from(bottom) - i64::from(top)) * i64::from(y) / i64::from(end)) as u8
}
pub(crate) fn panel_alpha(dark: bool, y: i32, h: i32) -> u8 {
    if dark {
        gradient(0xa0, 0xaa, y, h)
    } else {
        gradient(0xae, 0xb6, y, h)
    }
}
/// Thin one-physical-pixel inner rim. Less highlight at the bottom avoids a
/// luminous rectangular-looking edge over varied wallpaper.
pub(crate) fn rim_alpha(y: i32, h: i32) -> u8 {
    gradient(36, 13, y, h)
}
#[cfg(test)]
pub fn pill_alpha(active: bool, hovered: bool) -> u8 {
    if active {
        31
    } else if hovered {
        20
    } else {
        0
    }
}
pub fn rounding(layout: DockLayout, dpi: u32) -> i32 {
    if matches!(layout, DockLayout::Floating) {
        scaled(14, dpi).max(1)
    } else {
        0
    }
}
#[derive(Clone, Copy)]
struct Metrics {
    pad: i32,
    gap: i32,
    cluster: i32,
    exit: i32,
    files: i32,
    launch: i32,
    clock: i32,
    status: i32,
    next: i32,
    pin: i32,
    window: i32,
}
fn metrics(c: Content, dpi: u32) -> Metrics {
    let s = |n| scaled(dwidth(n, c.density), dpi).max(1);
    let window = s(match c.style {
        WindowStyle::Icons => 42,
        WindowStyle::Compact => 108,
        WindowStyle::Labels => 158,
    });
    Metrics {
        pad: s(8),
        gap: s(4),
        cluster: s(9),
        exit: s(40),
        files: s(40),
        launch: s(40),
        clock: s(match c.clock {
            ClockFormat::Hm => 55,
            ClockFormat::Hms => 75,
            ClockFormat::YmdHm | ClockFormat::DmyHm => 96,
        }),
        status: s(148),
        next: s(28),
        pin: s(if matches!(c.style, WindowStyle::Icons) {
            42
        } else {
            90
        }),
        window,
    }
}
pub fn preferred_width(cap: i32, dpi: u32, c: Content, layout: DockLayout, menu_open: bool) -> i32 {
    let cap = cap.max(1);
    if matches!(layout, DockLayout::Full) {
        return cap;
    }
    if menu_open {
        return cap.min(scaled(dwidth(640, c.density), dpi).max(1));
    }
    let m = metrics(c, dpi);
    let mut width = i64::from(m.pad * 2 + m.exit);
    if c.files {
        width += i64::from(m.files + m.gap);
    }
    if c.launcher != LaunchSlot::None {
        width += i64::from(m.launch + m.gap);
    }
    if c.launcher != LaunchSlot::Back {
        width += i64::from(m.clock + m.gap);
        if c.status {
            width += i64::from(m.status + m.cluster);
        }
    }
    // Saturation keeps user-configured or OS-reported counts from overflowing.
    let each = |n: usize, w: i32| {
        (i64::try_from(n).unwrap_or(i64::MAX)).saturating_mul(i64::from(w + m.gap))
    };
    width = width
        .saturating_add(each(c.pins, m.pin))
        .saturating_add(each(c.windows, m.window));
    if c.pins > 0 && c.windows > 0 {
        width = width.saturating_add(i64::from(m.cluster));
    }
    width
        .saturating_add(i64::from(if c.pins > 0 || c.windows > 0 {
            m.cluster * 2
        } else {
            m.cluster
        }))
        .clamp(1, i64::from(cap)) as i32
}
/// Actual client rectangle for centered dock, inset from reserved/usable edge.
/// The returned rectangle never extends outside the available rectangle.
pub fn geometry(
    bounds: (i32, i32, i32, i32),
    width: i32,
    h: i32,
    gap: i32,
    bottom: bool,
) -> Option<(i32, i32, i32, i32)> {
    let (left, top, right, bottom_edge) = bounds;
    let w = right.checked_sub(left)?;
    let height = bottom_edge.checked_sub(top)?;
    if w <= 0 || height <= 0 {
        return None;
    }
    let gx = gap.max(0).min((w - 1) / 2);
    let gy = gap.max(0).min((height - 1) / 2);
    let width = width.clamp(1, w - 2 * gx);
    let h = h.clamp(1, height - 2 * gy);
    let x = left.checked_add((w - width) / 2)?;
    let y = if bottom {
        bottom_edge.checked_sub(gy)?.checked_sub(h)?
    } else {
        top.checked_add(gy)?
    };
    Some((x, y, x.checked_add(width)?, y.checked_add(h)?))
}
/// A short in-bounds auto-hide tuck. The dock never moves beyond the
/// authenticated base work area, including layouts next to another monitor.
pub fn slide_geometry(
    bounds: (i32, i32, i32, i32),
    base: (i32, i32, i32, i32),
    bottom: bool,
    dpi: u32,
    amount: u8,
) -> Option<(i32, i32, i32, i32)> {
    let (l, t, r, b) = bounds;
    let (x, y, right, down) = base;
    let height = down.checked_sub(y)?;
    let slack = b.checked_sub(t)?.checked_sub(height)?;
    if height <= 0 || slack < 0 || x < l || right > r || x >= right || y < t || down > b {
        return None;
    }
    let travel = (8 * dpi.clamp(48, 768) as i32 / 96).max(1).min(slack);
    let gap = (travel * i32::from(255 - amount) + 127) / 255;
    let top = if bottom {
        b.checked_sub(height)?.checked_sub(gap)?
    } else {
        t.checked_add(gap)?
    };
    Some((x, top, right, top.checked_add(height)?))
}
pub fn arrange(width: i32, dpi: u32, c: Content, page: usize) -> (Slots, usize) {
    let m = metrics(c, dpi);
    let width = width.max(0);
    let pad = m.pad.min((width / 2).saturating_sub(1).max(0));
    let mut left = pad;
    let mut right = width - pad;
    let mut slots = Vec::new();
    let exit = m.exit.min(right - left);
    if exit > 0 {
        slots.push((right - exit, right, Item::Close));
        right -= exit;
        right = (right - m.gap).max(left);
    }
    // Essential controls always fit before optional clock/status.
    let launch = c.launcher != LaunchSlot::None;
    let essential = usize::from(launch) + usize::from(c.files);
    let mut remaining = essential;
    for (on, desired, item) in [
        (launch, m.launch, Item::Launcher),
        (c.files, m.files, Item::Files),
    ] {
        if on {
            let free = right - left;
            let w = desired.min((free / remaining.max(1) as i32).max(0));
            remaining = remaining.saturating_sub(1);
            if w > 0 {
                slots.push((left, left + w, item));
                left += w;
                left = (left
                    + m.gap
                        .min((right - left).saturating_sub(remaining as i32).max(0)))
                .min(right);
            }
        }
    }
    let total = c.pins.saturating_add(c.windows);
    let minimum = if total == 0 {
        0
    } else if total == 1 {
        if c.pins == 1 {
            m.pin
        } else {
            m.window
        }
    } else {
        m.window.min(m.pin).max(1) + m.next.min(m.window) / 2
    };
    if c.launcher != LaunchSlot::Back && right - left >= m.clock + m.gap + minimum {
        slots.push((right - m.clock, right, Item::Clock));
        right -= m.clock + m.gap;
    }
    #[cfg(feature = "status")]
    if c.status && c.launcher != LaunchSlot::Back && right - left >= m.status + m.cluster + minimum
    {
        slots.push((right - m.status, right, Item::Status));
        right -= m.status + m.cluster;
    }
    if total == 0 || right <= left {
        return (slots, 1);
    }
    let extra = (m.cluster - m.gap).max(0);
    if total > 0 && right - left >= minimum + extra * 2 {
        if essential > 0 {
            left += extra;
        }
        right -= extra;
    }

    let item_width = |i: usize| if i < c.pins { m.pin } else { m.window };
    let item = |i: usize| {
        if i < c.pins {
            Item::Pin(i)
        } else {
            Item::Window(i - c.pins)
        }
    };
    let gap_before = |i: usize| {
        if i == c.pins && i > 0 {
            m.cluster
        } else {
            m.gap
        }
    };
    let capacity = right - left;
    // Count natural widths using checked/saturating operations, not a count-sized allocation.
    let pins = i64::try_from(c.pins)
        .unwrap_or(i64::MAX)
        .saturating_mul(i64::from(m.pin + m.gap));
    let wins = i64::try_from(c.windows)
        .unwrap_or(i64::MAX)
        .saturating_mul(i64::from(m.window + m.gap));
    let natural = pins
        .saturating_add(wins)
        .saturating_add(if c.pins > 0 && c.windows > 0 {
            i64::from(m.cluster - m.gap)
        } else {
            0
        })
        .saturating_sub(i64::from(m.gap));
    let overflow = natural > i64::from(capacity);
    let next_w = if overflow {
        m.next.min((capacity / 3).max(1)).min((capacity - 1).max(0))
    } else {
        0
    };
    let room = capacity
        - next_w
        - if next_w > 0 {
            m.gap.min((capacity - next_w).saturating_sub(1).max(0))
        } else {
            0
        };
    if room <= 0 {
        return (slots, 1);
    }
    // The OS list is bounded separately; defensive page iteration clamps pathological inputs.
    let total = total.min(16384);
    let mut pages = Vec::new();
    let mut start = 0;
    while start < total {
        let mut end = start;
        let mut use_width = 0;
        while end < total {
            let gap = if end == start { 0 } else { gap_before(end) };
            let w = item_width(end).min(room);
            if end > start && use_width + gap + w > room {
                break;
            }
            use_width += gap + w;
            end += 1;
        }
        pages.push((start, end, use_width));
        start = end;
    }
    let count = pages.len().max(1);
    let (start, end, used) = pages[page.min(count - 1)];
    // Center the tasks cluster in the available area, independent of side controls.
    let mut cursor = left + (room - used) / 2;
    for i in start..end {
        if i > start {
            cursor += gap_before(i);
        }
        let w = item_width(i).min(room);
        slots.push((cursor, cursor + w, item(i)));
        cursor += w;
    }
    if count > 1 && next_w > 0 {
        slots.push((right - next_w, right, Item::Next));
    }
    (slots, count)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn content() -> Content {
        Content {
            files: true,
            pins: 5,
            windows: 20,
            launcher: LaunchSlot::Launch,
            clock: ClockFormat::Hm,
            density: Density::Normal,
            style: WindowStyle::Icons,
            status: false,
        }
    }
    #[test]
    fn scaled_height_and_margin_stay_within_reservation_limit() {
        for dpi in [48, 96, 120, 144, 192, 768, u32::MAX] {
            for density in [Density::Compact, Density::Normal, Density::Tall] {
                let h = height(density, dpi);
                let m = margin(DockLayout::Floating, dpi);
                assert!((1..=232).contains(&h));
                assert!((1..=64).contains(&m));
                assert!(rounding(DockLayout::Floating, dpi) > 0);
                assert_eq!(margin(DockLayout::Full, dpi), 0);
                assert_eq!(rounding(DockLayout::Full, dpi), 0);
            }
        }
    }
    #[test]
    fn centered_and_inside_monitor() {
        for negative_origin in [-1920, 0, 100] {
            for bottom in [false, true] {
                let b = (negative_origin, 20, negative_origin + 1200, 700);
                let g = geometry(b, 500, 48, 9, bottom).unwrap();
                assert_eq!(g.0 - b.0, b.2 - g.2);
                assert!(g.0 >= b.0 && g.1 >= b.1 && g.2 <= b.2 && g.3 <= b.3);
                assert_eq!(g.3 - g.1, 48);
            }
        }
        assert!(geometry((0, 0, 0, 0), 1, 1, 1, false).is_none());
    }
    #[test]
    fn natural_width_expands_and_caps() {
        let mut c = content();
        c.windows = 1;
        c.pins = 0;
        let narrow = preferred_width(1600, 96, c, DockLayout::Floating, false);
        c.windows = 10;
        assert!(preferred_width(1600, 96, c, DockLayout::Floating, false) > narrow);
        assert_eq!(
            preferred_width(340, 96, c, DockLayout::Floating, false),
            340
        );
        assert_eq!(preferred_width(1400, 96, c, DockLayout::Full, false), 1400);
        c.windows = usize::MAX;
        assert_eq!(
            preferred_width(1400, 96, c, DockLayout::Floating, false),
            1400
        );
    }
    #[test]
    fn all_pages_reachable_for_each_style() {
        for style in [
            WindowStyle::Icons,
            WindowStyle::Compact,
            WindowStyle::Labels,
        ] {
            let mut c = content();
            c.style = style;
            let (_, pages) = arrange(800, 96, c, 0);
            let mut pin = vec![];
            let mut wins = vec![];
            for p in 0..pages {
                for (_, _, i) in arrange(800, 96, c, p).0 {
                    match i {
                        Item::Pin(n) => pin.push(n),
                        Item::Window(n) => wins.push(n),
                        _ => {}
                    }
                }
            }
            assert_eq!(pin, (0..5).collect::<Vec<_>>());
            assert_eq!(wins, (0..20).collect::<Vec<_>>());
        }
    }
    #[test]
    fn tint_and_highlight_are_translucent() {
        assert!((0x99..=0xb8).contains(&panel_alpha(true, 0, 96)));
        assert!((0x99..=0xb8).contains(&panel_alpha(false, 95, 96)));
        assert_eq!(pill_alpha(true, false), 31);
        assert_eq!(pill_alpha(false, true), 20);
        assert_eq!(pill_alpha(false, false), 0);
    }
    #[test]
    fn normal_replacement_reserves_52_dip_or_full_row() {
        assert_eq!(
            replacement_height(DockLayout::Floating, Density::Normal, 96),
            52
        );
        assert_eq!(
            replacement_height(DockLayout::Floating, Density::Normal, 192),
            104
        );
        assert_eq!(
            replacement_height(DockLayout::Full, Density::Normal, 192),
            96
        );
        assert_eq!(
            preferred_width(2852, 192, content(), DockLayout::Full, false),
            2852
        );
    }
    #[test]
    fn actual_2880_by_1800_at_200_percent_geometry_and_controls() {
        let dpi = 192;
        let mut c = content();
        c.pins = 3;
        c.windows = 7;
        c.launcher = LaunchSlot::None;
        c.clock = ClockFormat::DmyHm;
        c.status = true;
        let gap = margin(DockLayout::Floating, dpi);
        let h = height(Density::Normal, dpi);
        let w = preferred_width(2880 - 2 * gap, dpi, c, DockLayout::Floating, false);
        let g = geometry((0, 0, 2880, 1800), w, h, gap, true).unwrap();
        assert_eq!(h, 96);
        assert_eq!(gap, 14);
        assert_eq!(rounding(DockLayout::Floating, dpi), 28);
        assert_eq!(g.0, 2880 - g.2);
        assert_eq!(g.3, 1800 - gap);
        assert_eq!(g.3 - g.1, h);
        let (mut slots, pages) = arrange(w, dpi, c, 0);
        slots.sort_by_key(|v| v.0);
        assert_eq!(pages, 1);
        assert!(slots
            .iter()
            .all(|v| v.0 >= 16 && v.1 <= w - 16 && v.1 > v.0));
        assert!(slots.windows(2).all(|v| v[1].0 >= v[0].1));
        assert_eq!(
            slots
                .iter()
                .filter(|v| matches!(v.2, Item::Window(_)))
                .count(),
            7
        );
        assert!(slots.iter().any(|v| v.2 == Item::Files && v.1 - v.0 >= 76));
        assert!(slots.iter().any(|v| v.2 == Item::Close && v.1 - v.0 >= 76));
        assert!(slots.iter().any(|v| v.2 == Item::Clock && v.1 - v.0 >= 192));
        #[cfg(feature = "status")]
        assert!(slots
            .iter()
            .any(|v| v.2 == Item::Status && v.1 - v.0 >= 296));
    }
    #[test]
    fn tiny_widths_disjoint_and_one_window_preserves_clock() {
        for dpi in [96, 120, 144, 192] {
            for width in 0..=512 {
                let (mut slots, _) = arrange(width, dpi, content(), 999);
                slots.sort_by_key(|v| v.0);
                assert!(slots.iter().all(|v| v.0 >= 0 && v.1 > v.0 && v.1 <= width));
                assert!(slots.windows(2).all(|v| v[0].1 <= v[1].0));
            }
        }
        let mut c = content();
        c.files = false;
        c.launcher = LaunchSlot::None;
        c.windows = 1;
        c.pins = 0;
        let w = preferred_width(1920, 96, c, DockLayout::Floating, false);
        let (slots, _) = arrange(w, 96, c, 0);
        assert!(slots.iter().any(|v| v.2 == Item::Clock));
        assert!(slots.iter().any(|v| v.2 == Item::Window(0)));
    }
    #[test]
    fn tiles_never_overlap_and_exit_survives() {
        for density in [Density::Compact, Density::Normal, Density::Tall] {
            for dpi in [48, 96, 120, 144, 192, 768] {
                for width in [0, 1, 120, 320, 640, 1920, 7680] {
                    let mut c = content();
                    c.density = density;
                    c.status = true;
                    let (mut s, _) = arrange(width, dpi, c, 999);
                    s.sort_by_key(|v| v.0);
                    assert!(s.iter().all(|v| v.0 >= 0 && v.1 > v.0 && v.1 <= width));
                    assert!(s.windows(2).all(|v| v[0].1 <= v[1].0));
                    if width > 0 {
                        assert!(s.iter().any(|v| v.2 == Item::Close));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod slide_tests {
    use super::*;
    #[test]
    fn slide_stays_in_owned_rect_even_next_to_adjacent_monitor() {
        for bounds in [(0, 0, 2880, 1720), (-1920, -100, 0, 900), (4, 10, 6, 11)] {
            for dpi in [96, 120, 144, 192, 768] {
                for bottom in [false, true] {
                    let base = geometry(bounds, bounds.2 - bounds.0, 96, 0, bottom).unwrap();
                    let a = slide_geometry(bounds, base, bottom, dpi, 0).unwrap();
                    let z = slide_geometry(bounds, base, bottom, dpi, 255).unwrap();
                    assert_eq!((a.0, a.2), (base.0, base.2));
                    assert_eq!(a.3 - a.1, base.3 - base.1);
                    assert_eq!(
                        if bottom { z.3 } else { z.1 },
                        if bottom { bounds.3 } else { bounds.1 }
                    );
                    for t in 0..=255 {
                        let p = slide_geometry(bounds, base, bottom, dpi, t).unwrap();
                        assert!(
                            p.0 >= bounds.0
                                && p.1 >= bounds.1
                                && p.2 <= bounds.2
                                && p.3 <= bounds.3
                        );
                        assert_eq!(p.3 - p.1, base.3 - base.1);
                        assert_eq!((p.0, p.2), (base.0, base.2));
                    }
                }
            }
        }
        let bounds = (0, 0, 2880, 1720);
        let base = geometry(bounds, 640, 96, 4, true).unwrap();
        let a = slide_geometry(bounds, base, true, 192, 0).unwrap();
        let z = slide_geometry(bounds, base, true, 192, 255).unwrap();
        assert_eq!(z.1 - a.1, 16);
        assert!(slide_geometry(bounds, (-1, 100, 640, 196), true, 192, 0).is_none());
    }
}
