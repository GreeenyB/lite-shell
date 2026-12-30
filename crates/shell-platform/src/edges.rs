//! Shared physical rectangle and stale-owner validation.
pub(crate) type Bounds = (i32, i32, i32, i32);
pub(crate) fn owner_matches(expected: u32, actual: u32) -> bool {
    expected != 0 && expected == actual
}
#[cfg(test)]
mod tests {
    #[test]
    fn reject_zero_or_changed_snapshot_pid() {
        assert!(super::owner_matches(123, 123));
        assert!(!super::owner_matches(123, 124));
        assert!(!super::owner_matches(123, 0));
        assert!(!super::owner_matches(0, 0));
    }
}
