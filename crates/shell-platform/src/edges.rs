//! Platform-independent geometry and stale-owner guards. Win32 inputs are
//! validated at the adapter boundary as well.
pub(crate) type Bounds = (i32, i32, i32, i32);

pub(crate) fn owner_matches(expected: u32, actual: u32) -> bool {
    expected != 0 && expected == actual
}

pub(crate) fn initial_bounds(
    width: i32,
    screen_height: i32,
    thickness: i32,
    bottom: bool,
) -> Option<Bounds> {
    if width <= 0 || thickness <= 0 || screen_height < thickness {
        return None;
    }
    Some(if bottom {
        (0, screen_height - thickness, width, screen_height)
    } else {
        (0, 0, width, thickness)
    })
}

pub(crate) fn negotiated_bounds(
    rect: Bounds,
    width: i32,
    screen_height: i32,
    thickness: i32,
    bottom: bool,
) -> Option<Bounds> {
    let (l, mut t, r, mut b) = rect;
    if thickness <= 0 {
        return None;
    }
    if bottom {
        t = b.checked_sub(thickness)?;
    } else {
        b = t.checked_add(thickness)?;
    }
    if l < 0 || l >= r || r > width || t < 0 || t >= b || b > screen_height {
        return None;
    }
    Some((l, t, r, b))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn primary_edges_start_at_top_or_bottom() {
        assert_eq!(
            initial_bounds(1920, 1080, 42, false),
            Some((0, 0, 1920, 42))
        );
        assert_eq!(
            initial_bounds(1920, 1080, 42, true),
            Some((0, 1038, 1920, 1080))
        );
        assert!(initial_bounds(0, 1080, 42, true).is_none());
        assert!(initial_bounds(1920, 20, 42, true).is_none());
    }
    #[test]
    fn negotiated_edges_respect_other_reservations() {
        assert_eq!(
            negotiated_bounds((20, 30, 1920, 100), 1920, 1080, 42, false),
            Some((20, 30, 1920, 72))
        );
        assert_eq!(
            negotiated_bounds((0, 970, 1920, 1032), 1920, 1080, 42, true),
            Some((0, 990, 1920, 1032))
        );
        assert!(negotiated_bounds((0, 0, 1920, 4), 1920, 1080, 42, true).is_none());
        assert!(negotiated_bounds((0, 1060, 1920, 1080), 1920, 1080, 42, false).is_none());
        assert!(negotiated_bounds((4, 0, 1, 42), 1920, 1080, 42, false).is_none());
        assert!(negotiated_bounds((0, i32::MAX, 1920, i32::MAX), 1920, 1080, 42, false).is_none());
    }
    #[test]
    fn reject_zero_or_changed_snapshot_pid() {
        assert!(owner_matches(123, 123));
        assert!(!owner_matches(123, 124));
        assert!(!owner_matches(123, 0));
        assert!(!owner_matches(0, 0));
    }
}
