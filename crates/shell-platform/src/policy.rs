//! Portable policy tests for our private protocol and allowed tray selection.
//! Native code must independently authenticate actual HWND/PID/image identity.
#[cfg(any(windows, test))]
pub(crate) const MAX_TRAYS: usize = 32;
pub(crate) fn handshake_tag(hide_secondary: bool) -> &'static [u8; 4] {
    if hide_secondary {
        b"LS02"
    } else {
        b"LS01"
    }
}
pub(crate) fn parse_handshake(tag: &[u8; 4]) -> Option<bool> {
    match tag {
        b"LS01" => Some(false),
        b"LS02" => Some(true),
        _ => None,
    }
}
#[cfg(any(windows, test))]
pub(crate) fn allows_class(class: &str, hide_secondary: bool) -> bool {
    class == "Shell_TrayWnd" || (hide_secondary && class == "Shell_SecondaryTrayWnd")
}
/// Require a unique primary and no unauthorized secondary. A nonempty list
/// of secondaries alone is never enough to start replacement.
#[cfg(any(windows, test))]
pub(crate) fn valid_ready(
    hide_secondary: bool,
    is_primary: impl IntoIterator<Item = bool>,
) -> bool {
    let mut count = 0usize;
    let mut primary = 0usize;
    for p in is_primary {
        if !p && !hide_secondary {
            return false;
        }
        count += 1;
        if p {
            primary += 1;
        }
        if count > MAX_TRAYS || primary > 1 {
            return false;
        }
    }
    primary == 1
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn handshake_default_primary_only() {
        assert_eq!(parse_handshake(handshake_tag(false)), Some(false));
        assert!(allows_class("Shell_TrayWnd", false));
        assert!(!allows_class("Shell_SecondaryTrayWnd", false));
        assert!(valid_ready(false, [true]));
        assert!(!valid_ready(false, [true, false]));
    }
    #[test]
    fn secondary_explicit_opt_in() {
        assert_eq!(parse_handshake(handshake_tag(true)), Some(true));
        assert!(allows_class("Shell_SecondaryTrayWnd", true));
        assert!(valid_ready(true, [true, false, false]));
        assert!(!allows_class("WorkerW", true));
    }
    #[test]
    fn malformed_protocol_denied() {
        for tag in [b"LS03", b"LS00", b"AB\0D"] {
            assert_eq!(parse_handshake(tag), None);
        }
    }
    #[test]
    fn absent_duplicate_or_excess_trays_denied() {
        assert!(!valid_ready(false, []));
        assert!(!valid_ready(true, [false, false]));
        assert!(!valid_ready(true, [true, true]));
        assert!(!valid_ready(
            true,
            std::iter::once(true).chain(vec![false; MAX_TRAYS])
        ));
    }
}
