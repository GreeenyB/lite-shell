//! Pure primary-monitor reservation math. Reclaim a margin only when the
//! actual intersecting primary tray exactly matches the excluded margin.
//! Identically coincident unrelated reservations cannot be distinguished. A same-edge third-party reservation is ambiguous: fail closed.
use crate::edges::Bounds;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Plan {
    pub full: Bounds,
    pub original: Bounds,
    pub tray: Bounds,
    pub base: Bounds,
    pub owned: Bounds,
    /// The actual reserved strip; zero-height auto-hide reserves no strip.
    pub strip: Option<Bounds>,
    pub bottom: bool,
    pub height: i32,
}
fn inside(inner: Bounds, outer: Bounds) -> bool {
    inner.0 >= outer.0
        && inner.1 >= outer.1
        && inner.2 <= outer.2
        && inner.3 <= outer.3
        && inner.0 < inner.2
        && inner.1 < inner.3
}
pub(crate) fn plan(
    full: Bounds,
    original: Bounds,
    tray: Bounds,
    bottom: bool,
    height: i32,
) -> Option<Plan> {
    if full.0 != 0
        || full.1 != 0
        || !inside(original, full)
        || !(0..=512).contains(&height)
        || tray.0 >= tray.2
        || tray.1 >= tray.3
    {
        return None;
    }
    let (fx, fy, fr, fb) = full;
    let (ol, ot, or, ob) = original;
    let clipped = (
        tray.0.max(fx),
        tray.1.max(fy),
        tray.2.min(fr),
        tray.3.min(fb),
    );
    let (l, t, r, b) = clipped;
    let mut base = original;
    if l < r && t < b {
        // Require a tray-size strip, not a small overlapping corner or a
        // suspicious giant rectangle. It may be partially outside the monitor
        // in auto-hide mode. Match the work-area span in the orthogonal axis.
        let tall = (b - t) < (fb - fy) / 2 && l <= ol && r >= or;
        let wide = (r - l) < (fr - fx) / 2 && t <= ot && b >= ob;
        let candidates = [
            (t == fy && tall, ot - fy, b - fy, 0u8),
            (b == fb && tall, fb - ob, fb - t, 1),
            (l == fx && wide, ol - fx, r - fx, 2),
            (r == fr && wide, fr - or, fr - l, 3),
        ];
        let mut found = None;
        for (fits, margin, thickness, edge) in candidates {
            if !fits {
                continue;
            }
            if found.is_some() {
                return None;
            }
            found = Some(edge);
            if margin == 0 {
                continue;
            } // known nonreserving/auto-hide tray
            if margin != thickness {
                return None;
            } // unrelated same-edge reservation
            match edge {
                0 => base.1 = fy,
                1 => base.3 = fb,
                2 => base.0 = fx,
                3 => base.2 = fr,
                _ => return None,
            }
        }
        found?;
    } else if original != full {
        // Fully offscreen tray: cannot identify any reserved margin reliably.
        return None;
    }
    if !inside(base, full) || base.3 - base.1 <= height {
        return None;
    }
    let mut owned = base;
    let strip = if height == 0 {
        // Explicit auto-hide replacement: remove only the proven native
        // reservation. The visible dock and edge sensor are overlays inside
        // base; neither changes SPI state when the user hovers.
        None
    } else if bottom {
        let y = base.3.checked_sub(height)?;
        owned.3 = y;
        Some((base.0, y, base.2, base.3))
    } else {
        let y = base.1.checked_add(height)?;
        owned.1 = y;
        Some((base.0, base.1, base.2, y))
    };
    if !inside(owned, full) || strip.is_some_and(|r| !inside(r, full)) {
        return None;
    }
    Some(Plan {
        full,
        original,
        tray,
        base,
        owned,
        strip,
        bottom,
        height,
    })
}
impl Plan {
    /// Geometry available to the bar, not proof of a reserved strip. The
    /// auto-hide bar positions an overlay at an edge of this available base.
    pub(crate) fn placement_bounds(&self) -> Bounds {
        self.strip.unwrap_or(self.base)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RestoreDecision {
    AlreadyOriginal,
    WriteOriginal,
    TrayOnly,
    PreserveUnknown,
}
pub(crate) fn restore_decision(
    p: &Plan,
    current: Option<Bounds>,
    identity_ok: bool,
    original_tray_hidden: bool,
) -> RestoreDecision {
    if !identity_ok {
        return RestoreDecision::PreserveUnknown;
    }
    match current {
        Some(r) if r == p.original => RestoreDecision::AlreadyOriginal,
        Some(r) if r == p.owned => {
            // A zero-height request intentionally owns base. Unlike a
            // positive strip, base may also appear if native hide was only
            // partly completed. Exact original identity and hidden original
            // tray establish our authenticated hide transaction; restore the
            // exact prior rectangle once. If Explorer has already made the
            // tray visible (or hide never occurred), do not infer ownership
            // from base alone: show/verify, without guessing a SPI write.
            if p.height == 0 && !original_tray_hidden {
                RestoreDecision::TrayOnly
            } else {
                RestoreDecision::WriteOriginal
            }
        }
        Some(r) if r == p.base => RestoreDecision::TrayOnly,
        _ => RestoreDecision::PreserveUnknown,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    const SCREEN: Bounds = (0, 0, 1920, 1080);
    const NATIVE: Bounds = (0, 1040, 1920, 1080);
    #[test]
    fn reclaim_native_bottom_and_add_top_without_leaving_gap() {
        let p = plan(SCREEN, (0, 0, 1920, 1040), NATIVE, false, 44).unwrap();
        assert_eq!(p.base, SCREEN);
        assert_eq!(p.owned, (0, 44, 1920, 1080));
        assert_eq!(p.strip, Some((0, 0, 1920, 44)));
        let q = plan(SCREEN, (0, 0, 1920, 1040), NATIVE, true, 44).unwrap();
        assert_eq!(q.owned, (0, 0, 1920, 1036));
        assert_eq!(q.strip, Some((0, 1036, 1920, 1080)));
    }
    #[test]
    fn preserve_unrelated_other_edges() {
        let p = plan(SCREEN, (24, 30, 1890, 1040), NATIVE, false, 48).unwrap();
        assert_eq!(p.base, (24, 30, 1890, 1080));
        assert_eq!(p.owned, (24, 78, 1890, 1080));
        let q = plan(SCREEN, (0, 0, 1880, 1050), (1880, 0, 1920, 1050), true, 45).unwrap();
        assert_eq!(q.base, (0, 0, 1920, 1050));
        assert_eq!(q.owned, (0, 0, 1920, 1005));
    }
    #[test]
    fn auto_hide_and_absent_margin() {
        assert_eq!(
            plan(SCREEN, SCREEN, (0, 1078, 1920, 1120), true, 42)
                .unwrap()
                .owned,
            (0, 0, 1920, 1038)
        );
        assert_eq!(
            plan(SCREEN, SCREEN, (0, 1080, 1920, 1120), false, 42)
                .unwrap()
                .base,
            SCREEN
        );
    }
    #[test]
    fn ambiguous_same_side_or_bad_rect_refused() {
        assert!(plan(SCREEN, (0, 0, 1920, 1000), NATIVE, false, 40).is_none());
        assert!(plan(SCREEN, (0, 0, 1920, 1050), NATIVE, false, 40).is_none());
        assert!(plan(SCREEN, (0, 0, 1920, 1040), (0, 1080, 1920, 1120), false, 40).is_none());
        assert!(plan(SCREEN, SCREEN, (80, 1000, 200, 1080), false, 40).is_none());
        assert!(plan(SCREEN, (0, 0, 1930, 1040), NATIVE, false, 40).is_none());
        assert!(plan(SCREEN, SCREEN, NATIVE, true, -1).is_none());
        assert!(plan(SCREEN, SCREEN, NATIVE, true, 513).is_none());
    }
    #[test]
    fn physical_heights_at_common_dpi_without_extra_margin() {
        // The dock uses 40/48/58 DIP and a 7-DIP gap on each side in floating
        // mode; exercise the actual integer scaling at 100/125/150/200%.
        for dpi in [96, 120, 144, 192] {
            for bar_dip in [40, 48, 58] {
                for gap_dip in [0, 7] {
                    let h = bar_dip * dpi / 96 + 2 * (gap_dip * dpi / 96);
                    let p = plan(SCREEN, (0, 0, 1920, 1040), NATIVE, true, h).unwrap();
                    assert_eq!(p.owned, (0, 0, 1920, 1080 - h));
                    assert_eq!(p.strip, Some((0, 1080 - h, 1920, 1080)));
                    let q = plan(SCREEN, (0, 0, 1920, 1040), NATIVE, false, h).unwrap();
                    assert_eq!(q.owned, (0, h, 1920, 1080));
                    assert_eq!(q.strip, Some((0, 0, 1920, h)));
                }
            }
        }
    }
    #[test]
    fn restore_only_if_still_exact_own_target_and_identity() {
        let p = plan(SCREEN, (0, 0, 1920, 1040), NATIVE, false, 48).unwrap();
        assert_eq!(
            restore_decision(&p, Some(p.owned), true, true),
            RestoreDecision::WriteOriginal
        );
        assert_eq!(
            restore_decision(&p, Some(p.owned), false, true),
            RestoreDecision::PreserveUnknown
        );
        assert_eq!(
            restore_decision(&p, Some(p.original), true, true),
            RestoreDecision::AlreadyOriginal
        );
        assert_eq!(
            restore_decision(&p, Some(p.base), true, true),
            RestoreDecision::TrayOnly
        );
        assert_eq!(
            restore_decision(&p, Some((0, 0, 1919, 1040)), true, true),
            RestoreDecision::PreserveUnknown
        );
        assert_eq!(
            restore_decision(&p, None, true, true),
            RestoreDecision::PreserveUnknown
        );
    }
    #[test]
    fn zero_height_is_overlay_with_no_new_reserved_strip() {
        for bottom in [false, true] {
            let p = plan(SCREEN, (0, 0, 1920, 1040), NATIVE, bottom, 0).unwrap();
            assert_eq!(p.owned, SCREEN);
            assert_eq!(p.base, SCREEN);
            assert_eq!(p.strip, None);
            assert_eq!(p.placement_bounds(), SCREEN);
            // Still retain other edges supplied by the original work area.
            let q = plan(SCREEN, (24, 30, 1890, 1040), NATIVE, bottom, 0).unwrap();
            assert_eq!(q.owned, (24, 30, 1890, 1080));
            assert_eq!(q.strip, None);
            assert_eq!(q.placement_bounds(), q.base);
        }
        // Ambiguous same-edge reservation still refuses zero mode.
        assert!(plan(SCREEN, (0, 0, 1920, 1000), NATIVE, true, 0).is_none());
    }
    #[test]
    fn zero_height_restore_requires_identity_and_hide_evidence() {
        let p = plan(SCREEN, (0, 0, 1920, 1040), NATIVE, true, 0).unwrap();
        assert_eq!(p.owned, p.base);
        assert_eq!(
            restore_decision(&p, Some(p.owned), true, true),
            RestoreDecision::WriteOriginal
        );
        // If hide never occurred or Explorer already reappeared, base is
        // ambiguous; let native visibility restore its own area, then verify.
        assert_eq!(
            restore_decision(&p, Some(p.owned), true, false),
            RestoreDecision::TrayOnly
        );
        assert_eq!(
            restore_decision(&p, Some(p.owned), false, true),
            RestoreDecision::PreserveUnknown
        );
        assert_eq!(
            restore_decision(&p, Some((0, 10, 1920, 1080)), true, true),
            RestoreDecision::PreserveUnknown
        );
        assert_eq!(
            restore_decision(&p, Some(p.original), true, false),
            RestoreDecision::AlreadyOriginal
        );
        // Native auto-hidden tray had no reservation to begin with: no SET.
        let original_full = plan(SCREEN, SCREEN, (0, 1078, 1920, 1120), false, 0).unwrap();
        assert_eq!(original_full.original, original_full.owned);
        assert_eq!(
            restore_decision(&original_full, Some(SCREEN), true, true),
            RestoreDecision::AlreadyOriginal
        );
    }
    #[test]
    fn ordinary_bottom_reserved_preserves_exact_physical_height() {
        for dpi in [96, 120, 144, 192] {
            for dip in [48, 50, 52] {
                let h = dip * dpi / 96;
                let p = plan(SCREEN, (0, 0, 1920, 1040), NATIVE, true, h).unwrap();
                assert_eq!(p.owned, (0, 0, 1920, 1080 - h));
                assert_eq!(p.strip, Some((0, 1080 - h, 1920, 1080)));
                assert_eq!(p.placement_bounds(), p.strip.unwrap());
            }
        }
    }
}
