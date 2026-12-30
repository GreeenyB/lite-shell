//! Opt-in, compile-gated system readings. No interpretation as process RAM.
#[derive(Clone, Copy)]
struct Power {
    ac: u8,
    battery_flag: u8,
    percent: u8,
}
fn free_percent(memory: Option<(u64, u64)>) -> Option<u8> {
    // (physical available, physical total), not the application working set.
    let (available, total) = memory?;
    if total == 0 || available > total {
        return None;
    }
    Some(((u128::from(available) * 100) / u128::from(total)) as u8)
}
fn label(power: Option<Power>, memory: Option<(u64, u64)>) -> String {
    let ac = match power.map(|p| p.ac) {
        Some(1) => "AC",
        Some(0) => "NO AC",
        _ => "AC ?",
    };
    let battery = match power {
        Some(p) if p.battery_flag != 255 && p.battery_flag & 128 != 0 => "NO BAT".to_owned(),
        Some(p) if p.battery_flag != 255 && p.percent <= 100 => format!("BAT {}%", p.percent),
        _ => "BAT ?".to_owned(),
    };
    let ram = free_percent(memory)
        .map_or_else(|| "SYS RAM ?".to_owned(), |p| format!("SYS RAM {p}% free"));
    format!("{ac}  {battery}  |  {ram}")
}
#[cfg(windows)]
pub(crate) fn read_label() -> String {
    use windows_sys::Win32::System::{
        Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS},
        SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
    };
    unsafe {
        let mut p: SYSTEM_POWER_STATUS = std::mem::zeroed();
        let power = (GetSystemPowerStatus(&mut p) != 0).then_some(Power {
            ac: p.ACLineStatus,
            battery_flag: p.BatteryFlag,
            percent: p.BatteryLifePercent,
        });
        let mut m: MEMORYSTATUSEX = std::mem::zeroed();
        m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        let memory =
            (GlobalMemoryStatusEx(&mut m) != 0).then_some((m.ullAvailPhys, m.ullTotalPhys));
        label(power, memory)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn system_ram_and_power_are_explicit() {
        assert_eq!(
            label(
                Some(Power {
                    ac: 1,
                    battery_flag: 128,
                    percent: 255
                }),
                Some((240, 400))
            ),
            "AC  NO BAT  |  SYS RAM 60% free"
        );
        assert_eq!(
            label(
                Some(Power {
                    ac: 0,
                    battery_flag: 0,
                    percent: 12
                }),
                Some((99, 100))
            ),
            "NO AC  BAT 12%  |  SYS RAM 99% free"
        );
        assert_eq!(
            label(
                Some(Power {
                    ac: 1,
                    battery_flag: 8,
                    percent: 100
                }),
                Some((0, 100))
            ),
            "AC  BAT 100%  |  SYS RAM 0% free"
        );
    }
    #[test]
    fn unknown_or_invalid_never_invents_measurements() {
        assert_eq!(label(None, None), "AC ?  BAT ?  |  SYS RAM ?");
        assert_eq!(
            label(
                Some(Power {
                    ac: 255,
                    battery_flag: 255,
                    percent: 255
                }),
                Some((1, 0))
            ),
            "AC ?  BAT ?  |  SYS RAM ?"
        );
        assert_eq!(
            label(
                Some(Power {
                    ac: 0,
                    battery_flag: 0,
                    percent: 101
                }),
                Some((101, 100))
            ),
            "NO AC  BAT ?  |  SYS RAM ?"
        );
    }
    #[test]
    fn percent_calculation_cannot_overflow() {
        assert_eq!(free_percent(Some((u64::MAX, u64::MAX))), Some(100));
        assert_eq!(free_percent(Some((u64::MAX / 2, u64::MAX))), Some(49));
        assert_eq!(free_percent(Some((0, 0))), None);
        assert_eq!(free_percent(Some((2, 1))), None);
    }
}
