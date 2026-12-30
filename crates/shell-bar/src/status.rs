//! Opt-in system-wide readings; neither value is this process's RAM use.
#[derive(Clone, Copy)]
struct Power {
    ac: u8,
    battery_flag: u8,
    percent: u8,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Battery {
    Level(u8),
    Absent,
    Unknown,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Reading {
    pub ac: Option<bool>,
    pub battery: Battery,
    pub ram_used: Option<u8>,
}
fn used_percent(memory: Option<(u64, u64)>) -> Option<u8> {
    let (available, total) = memory?;
    if total == 0 || available > total {
        return None;
    }
    let used = u128::from(total - available);
    Some(((used * 100 + u128::from(total) / 2) / u128::from(total)) as u8)
}
fn read(power: Option<Power>, memory: Option<(u64, u64)>) -> Reading {
    let ac = match power.map(|p| p.ac) {
        Some(1) => Some(true),
        Some(0) => Some(false),
        _ => None,
    };
    let battery = match power {
        Some(p) if p.battery_flag != 255 && p.battery_flag & 128 != 0 => Battery::Absent,
        Some(p) if p.battery_flag != 255 && p.percent <= 100 => Battery::Level(p.percent),
        _ => Battery::Unknown,
    };
    Reading {
        ac,
        battery,
        ram_used: used_percent(memory),
    }
}
impl Reading {
    pub fn battery_label(self) -> String {
        match self.battery {
            Battery::Level(n) => format!("{n}%"),
            Battery::Absent => match self.ac {
                Some(true) => "AC",
                Some(false) => "DC",
                None => "--",
            }
            .into(),
            Battery::Unknown => "--".into(),
        }
    }
    pub fn ram_label(self) -> String {
        self.ram_used
            .map_or_else(|| "RAM --".into(), |n| format!("RAM {n}%"))
    }
    pub fn tooltip(self) -> String {
        let ac = match self.ac {
            Some(true) => "AC connected",
            Some(false) => "AC disconnected",
            None => "AC unknown",
        };
        let battery = match self.battery {
            Battery::Level(n) => format!("battery {n}%"),
            Battery::Absent => "no battery".into(),
            Battery::Unknown => "battery unknown".into(),
        };
        let ram = self.ram_used.map_or_else(
            || "physical system RAM used: unknown".into(),
            |n| format!("physical system RAM used: {n}%"),
        );
        format!("{ac}; {battery}; {ram}")
    }
}
#[cfg(windows)]
pub(crate) fn read_status() -> Reading {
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
        read(power, memory)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn system_used_not_free_and_no_fiction() {
        let mains = read(
            Some(Power {
                ac: 1,
                battery_flag: 128,
                percent: 255,
            }),
            Some((240, 400)),
        );
        assert_eq!(mains.battery, Battery::Absent);
        assert_eq!(mains.battery_label(), "AC");
        assert_eq!(mains.ram_label(), "RAM 40%");
        assert_eq!(
            mains.tooltip(),
            "AC connected; no battery; physical system RAM used: 40%"
        );
        let disconnected = read(
            Some(Power {
                ac: 0,
                battery_flag: 0,
                percent: 12,
            }),
            Some((99, 100)),
        );
        assert_eq!(disconnected.battery_label(), "12%");
        assert_eq!(disconnected.ram_label(), "RAM 1%");
        assert_eq!(disconnected.ac, Some(false));
    }
    #[test]
    fn invalid_data_stays_unknown() {
        let unknown = read(None, None);
        assert_eq!(unknown.battery_label(), "--");
        assert_eq!(unknown.ram_label(), "RAM --");
        assert!(unknown.tooltip().contains("unknown"));
        let invalid = read(
            Some(Power {
                ac: 255,
                battery_flag: 255,
                percent: 255,
            }),
            Some((1, 0)),
        );
        assert_eq!(unknown, invalid);
        let bad = read(
            Some(Power {
                ac: 0,
                battery_flag: 0,
                percent: 101,
            }),
            Some((101, 100)),
        );
        assert_eq!(bad.battery, Battery::Unknown);
        assert_eq!(bad.ram_used, None);
    }
    #[test]
    fn bounded_and_rounded_used_percent() {
        assert_eq!(used_percent(Some((u64::MAX, u64::MAX))), Some(0));
        assert_eq!(used_percent(Some((0, u64::MAX))), Some(100));
        assert_eq!(used_percent(Some((u64::MAX / 2, u64::MAX))), Some(50));
        assert_eq!(used_percent(Some((0, 0))), None);
        assert_eq!(used_percent(Some((2, 1))), None);
    }
}
