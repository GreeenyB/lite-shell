//! A compact desktop bar. Pure placement and command routing are tested on every host.
use shell_core::{Action, Context, Error, Event, Module, State, View};

pub struct BarModule;
impl Module for BarModule {
    fn init(&mut self, _: &mut Context) -> Result<(), Error> {
        Ok(())
    }
    fn on_event(&mut self, e: &Event, ctx: &mut Context) -> Result<(), Error> {
        if let Event::Click(i) = e {
            let a = match *i {
                0 if ctx.state.files_enabled => Some(Action::OpenFiles),
                1 => Some(Action::Quit),
                i if i >= 2 => ctx
                    .state
                    .windows
                    .get(i - 2)
                    .map(|w| Action::ToggleWindow(w.id)),
                _ => None,
            };
            if let Some(a) = a {
                ctx.bus.push(a)?;
            }
        }
        Ok(())
    }
    fn render(&self, s: &State) -> View {
        View {
            labels: s.windows.iter().map(|w| w.title.clone()).collect(),
        }
    }
    fn shutdown(&mut self, _: &mut Context) {}
}

#[cfg(any(windows, test))]
mod layout {
    use shell_core::{ClockFormat, Density};
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Item {
        Files,
        Launcher,
        Pin(usize),
        Window(usize),
        MenuTarget,
        Restore,
        Minimize,
        CloseWindow,
        Cancel,
        Next,
        Clock,
        #[cfg(feature = "status")]
        Status,
        Close,
    }
    pub type Slots = Vec<(i32, i32, Item)>;
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum LaunchSlot {
        None,
        Launch,
        Back,
    }
    pub fn bar_height(d: Density) -> i32 {
        match d {
            Density::Compact => 40,
            Density::Normal => 48,
            Density::Tall => 58,
        }
    }
    pub fn font_height(d: Density) -> i32 {
        match d {
            Density::Compact => 12,
            Density::Normal => 14,
            Density::Tall => 16,
        }
    }
    fn density_width(n: i32, d: Density) -> i32 {
        n * font_height(d) / 14
    }

    #[cfg(test)]
    pub fn clock_width(clock: ClockFormat) -> i32 {
        match clock {
            ClockFormat::Hm => 65,
            ClockFormat::Hms => 90,
            ClockFormat::YmdHm | ClockFormat::DmyHm => 176,
        }
    }
    pub fn format_clock(
        clock: ClockFormat,
        y: u16,
        mo: u16,
        d: u16,
        h: u16,
        m: u16,
        s: u16,
    ) -> String {
        match clock {
            ClockFormat::Hm => format!("{h:02}:{m:02}"),
            ClockFormat::Hms => format!("{h:02}:{m:02}:{s:02}"),
            ClockFormat::YmdHm => format!("{y:04}-{mo:02}-{d:02} {h:02}:{m:02}"),
            ClockFormat::DmyHm => format!("{d:02}/{mo:02}/{y:04} {h:02}:{m:02}"),
        }
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)] // pure geometry inputs are deliberately explicit
    pub fn place(
        width: i32,
        dpi: u32,
        files: bool,
        pins: usize,
        windows: usize,
        page: usize,
        clock: ClockFormat,
        density: Density,
        launcher: LaunchSlot,
    ) -> (Slots, usize) {
        place_with_status(
            width, dpi, files, pins, windows, page, clock, density, launcher, false,
        )
    }
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)] // legacy pure geometry regression tests
    pub fn place_with_status(
        width: i32,
        dpi: u32,
        files: bool,
        pins: usize,
        windows: usize,
        page: usize,
        clock: ClockFormat,
        density: Density,
        launcher: LaunchSlot,
        status: bool,
    ) -> (Slots, usize) {
        #[cfg(not(feature = "status"))]
        let _ = status;
        let count = pins.saturating_add(windows);
        let scale = |n: i32| {
            (i64::from(density_width(n, density)) * i64::from(dpi.clamp(48, 768)) / 96) as i32
        };
        let width = width.max(0);
        let mut s = Vec::new();
        let mut l = 0;
        let mut r = width;
        let c = scale(38).min(r);
        if c > 0 {
            r -= c;
            s.push((r, width, Item::Close));
        }
        if launcher != LaunchSlot::Back {
            let c = scale(clock_width(clock)).min(r);
            if c > 0 {
                s.push((r - c, r, Item::Clock));
                r -= c;
            }
        }
        // Optional display only. Leave enough width for navigation; a very
        // narrow desktop and the modeless launch strip omit the status tile.
        #[cfg(feature = "status")]
        if status && launcher != LaunchSlot::Back {
            let w = scale(260);
            if r - l >= w.saturating_add(scale(200)) {
                s.push((r - w, r, Item::Status));
                r -= w;
            }
        }
        if launcher != LaunchSlot::None {
            let c = scale(76).min(r - l);
            if c > 0 {
                s.push((l, l + c, Item::Launcher));
                l += c;
            }
        }
        if files {
            let w = scale(64).min(r - l);
            if w > 0 {
                s.push((l, l + w, Item::Files));
                l += w;
            }
        }
        let free = r - l;
        let n = (free / scale(88).max(1)) as usize;
        let overflow = count > n;
        let next = if overflow { scale(36).min(free) } else { 0 };
        let per = if count == 0 || free <= next {
            0
        } else {
            (((free - next) / scale(88).max(1)) as usize)
                .max(1)
                .min(count)
        };
        let pages = if per == 0 { 1 } else { count.div_ceil(per) };
        let start = page.min(pages - 1).saturating_mul(per);
        let k = per.min(count - start);
        let end = r - next;
        for j in 0..k {
            let left = l + ((i64::from(end - l) * j as i64) / k as i64) as i32;
            let right = l + ((i64::from(end - l) * (j + 1) as i64) / k as i64) as i32;
            if right > left {
                let index = start + j;
                s.push((
                    left,
                    right,
                    if index < pins {
                        Item::Pin(index)
                    } else {
                        Item::Window(index - pins)
                    },
                ));
            }
        }
        if next > 0 && pages > 1 {
            s.push((end, r, Item::Next));
        }
        (s, pages)
    }
    /// A modeless action strip uses full-size buttons or is unavailable.
    /// The Close button is never a left/right ambiguity on narrow layouts.
    pub fn menu(width: i32, dpi: u32, density: Density) -> Option<Slots> {
        let scale = |n: i32| {
            (i64::from(density_width(n, density)) * i64::from(dpi.clamp(48, 768)) / 96) as i32
        };
        let sizes = [scale(84), scale(84), scale(64), scale(72), scale(48)];
        let total: i32 = sizes.iter().sum();
        if width < total + scale(100) {
            return None;
        }
        let mut s = vec![(0, width - total, Item::MenuTarget)];
        let mut left = width - total;
        for (n, i) in sizes.into_iter().zip([
            Item::Restore,
            Item::Minimize,
            Item::CloseWindow,
            Item::Cancel,
            Item::Close,
        ]) {
            s.push((left, left + n, i));
            left += n;
        }
        Some(s)
    }
}
#[cfg(any(windows, test))]
fn stable_windows(
    old: &[shell_core::WindowInfo],
    mut fresh: Vec<shell_core::WindowInfo>,
) -> Vec<shell_core::WindowInfo> {
    use std::collections::HashMap;
    // A foreground change alters EnumWindows Z order. Preserve the positions
    // of surviving HWND+PID identities so a focus action does not shuffle buttons.
    let rank: HashMap<_, _> = old
        .iter()
        .enumerate()
        .map(|(n, w)| ((w.id, w.pid), n))
        .collect();
    fresh.sort_by_key(|w| rank.get(&(w.id, w.pid)).copied().unwrap_or(usize::MAX));
    fresh
}
#[cfg(any(windows, test))]
mod animation;
#[cfg(any(windows, test))]
mod composite;
#[cfg(any(windows, test))]
mod dock;
#[cfg(windows)]
mod native;
#[cfg(all(feature = "status", any(windows, test)))]
mod status;
#[cfg(windows)]
pub use native::run;

#[cfg(test)]
mod tests {
    use super::*;
    use layout::*;
    use shell_core::{ClockFormat, Density};
    #[cfg(feature = "status")]
    #[test]
    fn status_layout_opt_in_and_bounded() {
        for density in [Density::Compact, Density::Normal, Density::Tall] {
            for width in [240, 480, 1920] {
                for enabled in [false, true] {
                    let (mut tiles, _) = place_with_status(
                        width,
                        96,
                        true,
                        4,
                        70,
                        0,
                        ClockFormat::Hm,
                        density,
                        LaunchSlot::None,
                        enabled,
                    );
                    tiles.sort_by_key(|v| v.0);
                    assert!(tiles.iter().all(|v| v.0 >= 0 && v.1 <= width && v.1 > v.0));
                    assert!(tiles.windows(2).all(|v| v[0].1 <= v[1].0));
                    let found = tiles.iter().any(|v| v.2 == Item::Status);
                    if !enabled || width == 240 {
                        assert!(!found);
                    }
                    if enabled && width == 1920 {
                        assert!(found);
                    }
                }
            }
        }
    }
    #[test]
    fn density_sizes_and_launcher_bounds() {
        assert_eq!(
            [
                bar_height(Density::Compact),
                bar_height(Density::Normal),
                bar_height(Density::Tall)
            ],
            [40, 48, 58]
        );
        assert_eq!(
            [
                font_height(Density::Compact),
                font_height(Density::Normal),
                font_height(Density::Tall)
            ],
            [12, 14, 16]
        );
        for density in [Density::Compact, Density::Normal, Density::Tall] {
            for width in [160, 480, 1600] {
                for quick in [LaunchSlot::None, LaunchSlot::Launch, LaunchSlot::Back] {
                    let (mut s, _) = place(
                        width,
                        96,
                        true,
                        12,
                        20,
                        0,
                        ClockFormat::DmyHm,
                        density,
                        quick,
                    );
                    s.sort_by_key(|v| v.0);
                    assert!(s.iter().all(|v| v.0 >= 0 && v.1 > v.0 && v.1 <= width));
                    assert!(s.windows(2).all(|v| v[0].1 <= v[1].0));
                    if quick == LaunchSlot::None {
                        assert!(s.iter().all(|v| v.2 != Item::Launcher));
                    }
                    if quick == LaunchSlot::Back {
                        assert!(s.iter().all(|v| v.2 != Item::Clock));
                    }
                }
            }
            let mut found = vec![];
            let (_, pages) = place(
                800,
                96,
                true,
                23,
                0,
                0,
                ClockFormat::Hm,
                density,
                LaunchSlot::Back,
            );
            for n in 0..pages {
                for (_, _, i) in place(
                    800,
                    96,
                    true,
                    23,
                    0,
                    n,
                    ClockFormat::Hm,
                    density,
                    LaunchSlot::Back,
                )
                .0
                {
                    if let Item::Pin(p) = i {
                        found.push(p);
                    }
                }
            }
            assert_eq!(found, (0..23).collect::<Vec<_>>());
        }
    }
    #[test]
    fn formats_exact_local_fields() {
        for (fmt, expected) in [
            (ClockFormat::Hm, "04:05"),
            (ClockFormat::Hms, "04:05:06"),
            (ClockFormat::YmdHm, "2026-01-02 04:05"),
            (ClockFormat::DmyHm, "02/01/2026 04:05"),
        ] {
            assert_eq!(format_clock(fmt, 2026, 1, 2, 4, 5, 6), expected);
        }
    }
    #[test]
    fn expanded_clock_keeps_layout_bounded() {
        for fmt in [
            ClockFormat::Hm,
            ClockFormat::Hms,
            ClockFormat::YmdHm,
            ClockFormat::DmyHm,
        ] {
            for width in [120, 360, 800, 1920] {
                let (mut tiles, _) = place(
                    width,
                    96,
                    true,
                    4,
                    50,
                    0,
                    fmt,
                    Density::Normal,
                    LaunchSlot::None,
                );
                tiles.sort_by_key(|v| v.0);
                assert!(tiles.iter().all(|v| v.0 >= 0 && v.1 <= width && v.1 > v.0));
                assert!(tiles.windows(2).all(|p| p[0].1 <= p[1].0));
                if width >= 360 {
                    assert_eq!(
                        tiles.iter().find(|v| v.2 == Item::Clock).map(|v| v.1 - v.0),
                        Some(clock_width(fmt))
                    );
                }
            }
        }
    }
    #[test]
    fn optional_files_never_dispatch_when_disabled() {
        let mut c = Context::default();
        let mut m = BarModule;
        c.state.files_enabled = false;
        m.on_event(&Event::Click(0), &mut c).unwrap();
        assert!(c.bus.pop().is_none());
        c.state.files_enabled = true;
        m.on_event(&Event::Click(0), &mut c).unwrap();
        assert!(matches!(c.bus.pop(), Some(Action::OpenFiles)));
        m.on_event(&Event::Click(999), &mut c).unwrap();
        assert!(c.bus.pop().is_none());
    }
    #[test]
    fn visible_window_and_exit_commands_preserve_identity() {
        let mut ctx = Context::default();
        ctx.state.windows.push(shell_core::WindowInfo {
            id: 775,
            pid: 8,
            title: "Test".into(),
        });
        let mut m = BarModule;
        m.on_event(&Event::Click(2), &mut ctx).unwrap();
        assert_eq!(ctx.bus.pop(), Some(Action::ToggleWindow(775)));
        m.on_event(&Event::Click(1), &mut ctx).unwrap();
        assert_eq!(ctx.bus.pop(), Some(Action::Quit));
    }
    #[test]
    fn tiles_stay_in_bounds_do_not_overlap() {
        for w in [0, 1, 24, 82, 180, 480, 2560] {
            for dpi in [48, 96, 144, 192, 768] {
                let (mut s, _) = place(
                    w,
                    dpi,
                    true,
                    6,
                    70,
                    999,
                    ClockFormat::Hm,
                    Density::Normal,
                    LaunchSlot::None,
                );
                s.sort_by_key(|x| x.0);
                assert!(s.iter().all(|(a, b, _)| *a >= 0 && b > a && *b <= w));
                assert!(s.windows(2).all(|p| p[0].1 <= p[1].0));
            }
        }
    }
    #[test]
    fn pins_and_windows_paginate_without_starvation() {
        let (_, pages) = place(
            610,
            96,
            true,
            17,
            30,
            0,
            ClockFormat::Hm,
            Density::Normal,
            LaunchSlot::None,
        );
        let mut pins = vec![];
        let mut windows = vec![];
        for page in 0..pages {
            for (_, _, item) in place(
                610,
                96,
                true,
                17,
                30,
                page,
                ClockFormat::Hm,
                Density::Normal,
                LaunchSlot::None,
            )
            .0
            {
                match item {
                    Item::Pin(i) => pins.push(i),
                    Item::Window(i) => windows.push(i),
                    _ => {}
                }
            }
        }
        assert_eq!(pins, (0..17).collect::<Vec<_>>());
        assert_eq!(windows, (0..30).collect::<Vec<_>>());
    }
    #[test]
    fn right_click_actions_not_truncated_into_misleading_buttons() {
        assert!(menu(400, 96, Density::Normal).is_none());
        let s = menu(610, 96, Density::Normal).unwrap();
        assert_eq!(s.len(), 6);
        assert_eq!(s.first().unwrap().2, Item::MenuTarget);
        assert_eq!(s.last().unwrap().1, 610);
        assert!(s.windows(2).all(|p| p[0].1 == p[1].0));
        assert_eq!(s.iter().filter(|v| v.2 == Item::CloseWindow).count(), 1);
    }
    #[test]
    fn stable_order_preserves_same_identity_but_not_reused_handle() {
        let w = |id, pid, title: &str| shell_core::WindowInfo {
            id,
            pid,
            title: title.to_owned(),
        };
        let old = vec![w(2, 201, "a"), w(1, 101, "b"), w(3, 301, "c")];
        let new = vec![
            w(1, 101, "b*"),
            w(4, 400, "new"),
            w(2, 201, "a*"),
            w(3, 999, "reused"),
        ];
        assert_eq!(
            stable_windows(&old, new)
                .iter()
                .map(|w| (w.id, w.pid, w.title.as_str()))
                .collect::<Vec<_>>(),
            vec![
                (2, 201, "a*"),
                (1, 101, "b*"),
                (4, 400, "new"),
                (3, 999, "reused")
            ]
        );
    }
    #[test]
    fn paging_shows_every_window() {
        let mut seen = vec![];
        let (_, n) = place(
            700,
            96,
            false,
            0,
            29,
            0,
            ClockFormat::Hm,
            Density::Normal,
            LaunchSlot::None,
        );
        for p in 0..n {
            for (_, _, i) in place(
                700,
                96,
                false,
                0,
                29,
                p,
                ClockFormat::Hm,
                Density::Normal,
                LaunchSlot::None,
            )
            .0
            {
                if let Item::Window(i) = i {
                    seen.push(i)
                }
            }
        }
        assert_eq!(seen, (0..29).collect::<Vec<_>>());
    }
}

#[cfg(windows)]
mod flyout;
#[cfg(any(windows, test))]
mod flyout_model;
#[cfg(any(windows, test))]
mod system_flyout_backend;
