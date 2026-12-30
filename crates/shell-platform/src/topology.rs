//! Stable, portable representation of physical desktop layout. A work-area
//! reservation or DPI change alone must not appear to be a monitor change.
//! Native capture never includes rcWork or DPI values.
use crate::edges::Bounds;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Monitor {
    pub(crate) device: Vec<u16>,
    pub(crate) rect: Bounds,
    pub(crate) primary: bool,
}
pub(crate) const MAX_MONITORS: usize = 64;

pub(crate) fn canonical(mut monitors: Vec<Monitor>) -> Option<Vec<Monitor>> {
    if monitors.is_empty()
        || monitors.len() > MAX_MONITORS
        || monitors.iter().filter(|m| m.primary).count() != 1
        || monitors.iter().any(|m| {
            let (left, top, right, bottom) = m.rect;
            m.device.is_empty()
                || right <= left
                || bottom <= top
                || (m.primary && (left != 0 || top != 0))
        })
    {
        return None;
    }
    monitors.sort_unstable();
    if monitors.windows(2).any(|m| m[0].device == m[1].device) {
        return None;
    }
    Some(monitors)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn monitor(device: &str, rect: Bounds, primary: bool) -> Monitor {
        Monitor {
            device: device.encode_utf16().collect(),
            rect,
            primary,
        }
    }
    #[test]
    fn monitor_callback_order_does_not_affect_identity() {
        let a = monitor("DISPLAY1", (0, 0, 1920, 1080), true);
        let b = monitor("DISPLAY2", (-1280, 0, 0, 720), false);
        assert_eq!(canonical(vec![a.clone(), b.clone()]), canonical(vec![b, a]));
    }
    #[test]
    fn physical_changes_require_exit() {
        let a = monitor("DISPLAY1", (0, 0, 1920, 1080), true);
        let b = monitor("DISPLAY2", (1920, 0, 3840, 1080), false);
        let original = canonical(vec![a.clone(), b.clone()]).unwrap();
        let mut changed = b.clone();
        changed.rect = (1920, 0, 3200, 720);
        assert_ne!(Some(original.clone()), canonical(vec![a.clone(), changed]));
        assert_ne!(Some(original.clone()), canonical(vec![a.clone()]));
        // Primary switch moves the origin even with same resolution.
        let mut c = b.clone();
        c.primary = true;
        c.rect = (0, 0, 1920, 1080);
        let mut d = a;
        d.primary = false;
        d.rect = (-1920, 0, 0, 1080);
        assert_ne!(Some(original), canonical(vec![c, d]));
    }
    #[test]
    fn invalid_or_ambiguous_layout_is_not_safe_to_replace() {
        let a = monitor("DISPLAY1", (0, 0, 1920, 1080), true);
        let b = monitor("DISPLAY2", (0, 0, 1920, 1080), true);
        let bad = monitor("DISPLAY3", (1920, 0, 1920, 720), false);
        let dup = monitor("DISPLAY1", (1920, 0, 3840, 1080), false);
        assert!(canonical(vec![]).is_none());
        assert!(canonical(vec![a.clone(), b]).is_none());
        assert!(canonical(vec![a.clone(), bad]).is_none());
        assert!(canonical(vec![a, dup]).is_none());
    }
}
