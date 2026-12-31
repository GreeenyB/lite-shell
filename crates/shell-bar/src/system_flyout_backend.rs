//! On-demand calendar, audio and optional local Bluetooth battery queries.
//! Nothing here creates a background service, discovers devices, starts a
//! connection, subscribes to notifications, or retains COM/SetupAPI handles.

use std::io;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Volume {
    /// Windows endpoint scalar, not decibels (0.0..=1.0).
    pub scalar: f32,
    pub muted: bool,
}

/// Only explicit user gestures may request a change to the current default endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VolumeAction {
    Down,
    ToggleMute,
    Up,
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg(any(test, all(windows, feature = "audio")))]
enum AudioWrite {
    Scalar(f32),
    Mute(bool),
}

#[cfg(any(test, all(windows, feature = "audio")))]
fn gesture(current: Volume, action: VolumeAction) -> io::Result<AudioWrite> {
    let current = observed_volume(current.scalar, current.muted)?;
    match action {
        VolumeAction::Down => Ok(AudioWrite::Scalar(requested_volume(current.scalar - 0.05)?)),
        VolumeAction::Up => Ok(AudioWrite::Scalar(requested_volume(current.scalar + 0.05)?)),
        VolumeAction::ToggleMute => Ok(AudioWrite::Mute(!current.muted)),
    }
}

/// Reject unknown/corrupt observations instead of presenting a fake reading.
#[cfg(any(test, all(windows, feature = "audio")))]
fn observed_volume(scalar: f32, muted: bool) -> io::Result<Volume> {
    if !scalar.is_finite() || !(0.0..=1.0).contains(&scalar) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unknown audio volume",
        ));
    }
    Ok(Volume { scalar, muted })
}

#[cfg(any(test, all(windows, feature = "audio")))]
fn requested_volume(scalar: f32) -> io::Result<f32> {
    if !scalar.is_finite() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid audio volume",
        ));
    }
    Ok(scalar.clamp(0.0, 1.0))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CalendarMonth {
    pub year: i32,
    pub month: u8,
    /// Monday first; six rows of seven cells. Zero means no day.
    pub days: [u8; 42],
}

fn leap(year: i32) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

fn days_in_month(year: i32, month: u8) -> Option<u8> {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => Some(31),
        4 | 6 | 9 | 11 => Some(30),
        2 if leap(year) => Some(29),
        2 => Some(28),
        _ => None,
    }
}

pub fn calendar_month(year: i32, month: u8) -> Option<CalendarMonth> {
    // Range used by the flyout's Windows SYSTEMTIME reader; arithmetic stays
    // positive and fits comfortably in i32.
    if !(1601..=9999).contains(&year) {
        return None;
    }
    let length = days_in_month(year, month)?;
    let y = year - 1;
    let mut elapsed = 365 * y + y / 4 - y / 100 + y / 400;
    for m in 1..month {
        elapsed += i32::from(days_in_month(year, m)?);
    }
    // 0001-01-01 in the proleptic Gregorian calendar is Monday.
    let start = (elapsed % 7) as usize;
    let mut days = [0; 42];
    for day in 1..=length {
        days[start + usize::from(day) - 1] = day;
    }
    Some(CalendarMonth { year, month, days })
}

#[cfg(all(windows, feature = "audio"))]
mod audio {
    use super::{gesture, observed_volume, AudioWrite, Volume, VolumeAction};
    use std::{io, ptr};
    use windows::Win32::{
        Foundation::RPC_E_CHANGED_MODE,
        Media::Audio::{
            eMultimedia, eRender, Endpoints::IAudioEndpointVolume, IMMDeviceEnumerator,
            MMDeviceEnumerator,
        },
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
            COINIT_APARTMENTTHREADED,
        },
    };

    fn error(e: windows::core::Error) -> io::Error {
        io::Error::other(format!(
            "Audio endpoint unavailable ({:#010x})",
            e.code().0 as u32
        ))
    }

    struct Apartment {
        initialized: bool,
    }

    impl Apartment {
        fn enter() -> io::Result<Self> {
            // CoInitializeEx S_OK and S_FALSE each acquire one reference.
            // RPC_E_CHANGED_MODE means an existing different apartment: do
            // not add an unmatched CoUninitialize to that thread.
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            if hr == RPC_E_CHANGED_MODE {
                return Ok(Self { initialized: false });
            }
            hr.ok().map_err(error)?;
            Ok(Self { initialized: true })
        }
    }

    impl Drop for Apartment {
        fn drop(&mut self) {
            if self.initialized {
                unsafe { CoUninitialize() };
            }
        }
    }

    // Microsoft MMDevice::Activate and IAudioEndpointVolume contracts. The
    // typed SDK bindings own interface references (Release in Drop). Only
    // this thread accesses them; each drops before its apartment guard.
    // https://learn.microsoft.com/windows/win32/api/mmdeviceapi/nf-mmdeviceapi-immdevice-activate
    // https://learn.microsoft.com/windows/win32/api/endpointvolume/nn-endpointvolume-iaudioendpointvolume
    fn with_default_endpoint<T>(
        operation: impl FnOnce(&IAudioEndpointVolume) -> io::Result<T>,
    ) -> io::Result<T> {
        let _apartment = Apartment::enter()?;
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER) }
                .map_err(error)?;
        let endpoint =
            unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia) }.map_err(error)?;
        let volume =
            unsafe { endpoint.Activate::<IAudioEndpointVolume>(CLSCTX_INPROC_SERVER, None) }
                .map_err(error)?;
        operation(&volume)
    }

    fn read_endpoint(endpoint: &IAudioEndpointVolume) -> io::Result<Volume> {
        let scalar = unsafe { endpoint.GetMasterVolumeLevelScalar() }.map_err(error)?;
        let muted = unsafe { endpoint.GetMute() }.map_err(error)?.as_bool();
        observed_volume(scalar, muted)
    }

    pub fn read_volume() -> io::Result<Volume> {
        with_default_endpoint(read_endpoint)
    }

    /// One interface acquisition per explicit user gesture. Read current,
    /// apply the requested action and re-read on this very same endpoint.
    /// If the default switches mid-gesture, never apply the old endpoint's
    /// scalar or mute state to the new endpoint.
    pub fn change_volume(action: VolumeAction) -> io::Result<Volume> {
        with_default_endpoint(|endpoint| {
            match gesture(read_endpoint(endpoint)?, action)? {
                AudioWrite::Scalar(scalar) => {
                    unsafe { endpoint.SetMasterVolumeLevelScalar(scalar, ptr::null()) }
                        .map_err(error)?
                }
                AudioWrite::Mute(value) => {
                    unsafe { endpoint.SetMute(value, ptr::null()) }.map_err(error)?
                }
            }
            read_endpoint(endpoint)
        })
    }
}

#[cfg(all(windows, feature = "audio"))]
pub use audio::{change_volume, read_volume};

#[cfg(all(windows, not(feature = "audio")))]
pub fn read_volume() -> io::Result<Volume> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(all(windows, not(feature = "audio")))]
pub fn change_volume(_action: VolumeAction) -> io::Result<Volume> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(any(test, all(windows, feature = "bluetooth")))]
mod battery {
    /// Confirmed locally connected Bluetooth endpoint. The battery can be
    /// missing or malformed; None means no valid percentage was reported.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct BluetoothBattery {
        pub name: String,
        pub percent: Option<u8>,
    }

    // Exact DEVPROPTYPE values from devpropdef.h (and generated SDK bindings).
    // No masking off ARRAY/LIST modifiers: the expected property is scalar.
    const BYTE: u32 = 3;
    const BOOLEAN: u32 = 17;
    const GUID: u32 = 13;
    const STRING: u32 = 18;

    const fn guid_bytes(g: u128) -> [u8; 16] {
        // GUID struct uses three little-endian integer fields, followed by
        // eight bytes in textual order; SetupAPI returns raw GUID bytes.
        let be = g.to_be_bytes();
        [
            be[3], be[2], be[1], be[0], be[5], be[4], be[7], be[6], be[8], be[9], be[10], be[11],
            be[12], be[13], be[14], be[15],
        ]
    }

    // Microsoft public AEP protocol identifiers, not invented device-class
    // or registry keys:
    // https://learn.microsoft.com/windows/apps/develop/devices-sensors/aep-service-class-ids
    const CLASSIC: [u8; 16] = guid_bytes(0xe0cbf06c_cd8b_4647_bb8a_263b43f0f974);
    const LE: [u8; 16] = guid_bytes(0xbb7bb05e_5972_42b5_94fc_76eaa7084d49);
    const MAX_NAME_BYTES: usize = 512;
    const MAX_NAME_CHARS: usize = 80;

    #[derive(Clone, Copy)]
    enum Property<'a> {
        Missing,
        Invalid,
        Value { ty: u32, bytes: &'a [u8] },
    }

    fn protocol_is_bluetooth(protocol: Property<'_>) -> bool {
        matches!(protocol, Property::Value { ty: GUID, bytes } if bytes == CLASSIC || bytes == LE)
    }

    fn connection(property: Property<'_>) -> Result<Option<bool>, ()> {
        match property {
            Property::Missing => Ok(None),
            // DEVPROP_BOOLEAN is a single signed byte. TRUE is -1/0xff,
            // not an arbitrary nonzero integer or a Win32 four-byte BOOL.
            Property::Value {
                ty: BOOLEAN,
                bytes: [0xff],
            } => Ok(Some(true)),
            Property::Value {
                ty: BOOLEAN,
                bytes: [0],
            } => Ok(Some(false)),
            _ => Err(()),
        }
    }

    fn connected(aep: Property<'_>, device: Property<'_>) -> bool {
        matches!(
            (connection(aep), connection(device)),
            (Ok(Some(true)), Ok(None | Some(true))) | (Ok(None), Ok(Some(true)))
        )
    }

    fn percent(property: Property<'_>) -> Option<u8> {
        match property {
            Property::Value {
                ty: BYTE,
                bytes: [n],
            } if *n <= 100 => Some(*n),
            // PKEY_Devices_BatteryLife 101 = unknown; reject all >100.
            _ => None,
        }
    }

    fn name(property: Property<'_>) -> Option<String> {
        let Property::Value { ty: STRING, bytes } = property else {
            return None;
        };
        if bytes.len() < 4 || bytes.len() > MAX_NAME_BYTES || bytes.len() % 2 != 0 {
            return None;
        }
        // Property buffers are byte-aligned. Decode explicitly; never cast
        // them to UTF-16 slices with stronger alignment requirements.
        let mut utf16: Vec<_> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_le_bytes(*b))
            .collect();
        if utf16.pop() != Some(0) || utf16.contains(&0) {
            return None;
        }
        let text = String::from_utf16(&utf16).ok()?;
        // Bluetooth names are untrusted. Remove line breaks and bidi
        // controls from a single-line label; never interpret them as markup.
        let text: String = text
            .trim()
            .chars()
            .filter(|&c| {
                !c.is_control()
                    && !matches!(
                        c,
                        '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}'
                            | '\u{2066}'..='\u{2069}'
                    )
            })
            .take(MAX_NAME_CHARS)
            .collect();
        (!text.trim().is_empty()).then_some(text)
    }

    fn observation(
        protocol: Property<'_>,
        aep: Property<'_>,
        device: Property<'_>,
        level: Property<'_>,
        label: Property<'_>,
    ) -> Option<BluetoothBattery> {
        if !protocol_is_bluetooth(protocol) || !connected(aep, device) {
            return None;
        }
        Some(BluetoothBattery {
            name: name(label)?,
            percent: percent(level),
        })
    }

    #[cfg(all(windows, feature = "bluetooth"))]
    mod native {
        use super::*;
        use std::{
            io,
            mem::{size_of, zeroed},
            ptr::{null, null_mut},
            time::{Duration, Instant},
        };
        use windows_sys::{
            core::GUID,
            Win32::{
                Devices::{
                    DeviceAndDriverInstallation::*,
                    Properties::{DEVPKEY_Device_FriendlyName, DEVPROPKEY},
                },
                Foundation::{GetLastError, ERROR_NOT_FOUND, ERROR_NO_MORE_ITEMS},
            },
        };

        const CANDIDATE_CAP: u32 = 64;
        const RESULT_CAP: usize = 8;

        // Exact public property identifiers from propkey.h and Microsoft Learn,
        // used as DEVPROPKEY with the same format ID and property ID.
        // https://learn.microsoft.com/windows/win32/properties/props-system-devices-batterylife
        // https://learn.microsoft.com/windows/win32/properties/props-system-devices-aep-isconnected
        // https://learn.microsoft.com/windows/win32/properties/props-system-devices-connected
        // https://learn.microsoft.com/windows/win32/properties/props-system-devices-aep-protocolid
        const BATTERY: DEVPROPKEY = DEVPROPKEY {
            fmtid: GUID::from_u128(0x49cd1f76_5626_4b17_a4e8_18b4aa1a2213),
            pid: 10,
        };
        const AEP_CONNECTED: DEVPROPKEY = DEVPROPKEY {
            fmtid: GUID::from_u128(0xa35996ab_11cf_4935_8b61_a6761081ecdf),
            pid: 7,
        };
        const DEVICE_CONNECTED: DEVPROPKEY = DEVPROPKEY {
            fmtid: GUID::from_u128(0x78c34fc8_104a_4aca_9ea4_524d52996e57),
            pid: 55,
        };
        const PROTOCOL: DEVPROPKEY = DEVPROPKEY {
            fmtid: GUID::from_u128(0x3b2ce006_5e61_4fde_bab8_9b8aac9b26df),
            pid: 5,
        };

        struct Devices(HDEVINFO);

        impl Drop for Devices {
            fn drop(&mut self) {
                unsafe { SetupDiDestroyDeviceInfoList(self.0) };
            }
        }

        fn property<'a>(
            devices: &Devices,
            dev: &SP_DEVINFO_DATA,
            key: &DEVPROPKEY,
            buf: &'a mut [u8],
        ) -> Property<'a> {
            let mut ty = 0;
            let mut required = 0;
            // All queried properties have a small fixed upper bound. Never
            // dynamically allocate according to driver-supplied byte counts.
            let ok = unsafe {
                SetupDiGetDevicePropertyW(
                    devices.0,
                    dev,
                    key,
                    &mut ty,
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    &mut required,
                    0,
                )
            };
            if ok == 0 {
                return if unsafe { GetLastError() } == ERROR_NOT_FOUND {
                    Property::Missing
                } else {
                    Property::Invalid
                };
            }
            match buf.get(..required as usize) {
                Some(bytes) => Property::Value { ty, bytes },
                None => Property::Invalid,
            }
        }

        pub fn connected_bluetooth_batteries() -> io::Result<Vec<BluetoothBattery>> {
            // Local setup class only; DIGCF_PRESENT is just a coarse filter,
            // NOT proof of an active link. No inquiry, GATT operation, radio
            // changes, driver install, pairing or remote-machine enumeration.
            let raw = unsafe {
                SetupDiGetClassDevsW(&GUID_DEVCLASS_BLUETOOTH, null(), null_mut(), DIGCF_PRESENT)
            };
            // HDEVINFO uses INVALID_HANDLE_VALUE (-1) rather than NULL.
            if raw == -1 {
                return Err(io::Error::last_os_error());
            }
            let devices = Devices(raw);
            let deadline = Instant::now() + Duration::from_millis(150);
            let mut result = Vec::new();
            for i in 0..CANDIDATE_CAP {
                // Bounded work *between* SetupAPI calls; this is not a
                // hard Windows-driver call timeout.
                if result.len() >= RESULT_CAP || Instant::now() >= deadline {
                    break;
                }
                let mut dev = SP_DEVINFO_DATA {
                    cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
                    ..unsafe { zeroed() }
                };
                if unsafe { SetupDiEnumDeviceInfo(devices.0, i, &mut dev) } == 0 {
                    if unsafe { GetLastError() } == ERROR_NO_MORE_ITEMS {
                        break;
                    }
                    return Err(io::Error::last_os_error());
                }
                let mut p = [0u8; 16];
                let protocol = property(&devices, &dev, &PROTOCOL, &mut p);
                if !protocol_is_bluetooth(protocol) {
                    continue;
                }
                let mut a = [0u8; 1];
                let mut d = [0u8; 1];
                let aep = property(&devices, &dev, &AEP_CONNECTED, &mut a);
                let device = property(&devices, &dev, &DEVICE_CONNECTED, &mut d);
                if !connected(aep, device) {
                    continue;
                }
                let mut b = [0u8; 1];
                let level = property(&devices, &dev, &BATTERY, &mut b);
                let mut s = [0u8; MAX_NAME_BYTES];
                let label = property(&devices, &dev, &DEVPKEY_Device_FriendlyName, &mut s);
                let Some(found) = observation(protocol, aep, device, level, label) else {
                    continue;
                };
                // Verify again after the other reads. A devnode may remain
                // installed while the accessory has already disconnected.
                let mut a = [0u8; 1];
                let mut d = [0u8; 1];
                if connected(
                    property(&devices, &dev, &AEP_CONNECTED, &mut a),
                    property(&devices, &dev, &DEVICE_CONNECTED, &mut d),
                ) && !result.contains(&found)
                {
                    result.push(found);
                }
            }
            // Empty result is unavailable/unknown, never proof of no
            // connected devices. Some drivers publish AEP properties only
            // outside the PnP property store. We intentionally do not query
            // by active radio discovery or open an accessory connection.
            result.sort_by(|a, b| a.name.cmp(&b.name).then(a.percent.cmp(&b.percent)));
            Ok(result)
        }
    }

    #[cfg(all(windows, feature = "bluetooth"))]
    pub use native::connected_bluetooth_batteries;

    #[cfg(test)]
    mod tests {
        use super::*;
        fn value(ty: u32, bytes: &[u8]) -> Property<'_> {
            Property::Value { ty, bytes }
        }
        #[test]
        fn native_guid_and_connected_only() {
            assert_eq!(
                CLASSIC,
                [
                    0x6c, 0xf0, 0xcb, 0xe0, 0x8b, 0xcd, 0x47, 0x46, 0xbb, 0x8a, 0x26, 0x3b, 0x43,
                    0xf0, 0xf9, 0x74
                ]
            );
            assert!(protocol_is_bluetooth(value(GUID, &CLASSIC)));
            assert!(protocol_is_bluetooth(value(GUID, &LE)));
            assert!(!protocol_is_bluetooth(value(GUID, &[0; 16])));
            assert!(!protocol_is_bluetooth(value(GUID | 0x1000, &LE)));
            assert!(!protocol_is_bluetooth(Property::Missing));
            let yes = value(BOOLEAN, &[255]);
            let no = value(BOOLEAN, &[0]);
            assert!(connected(yes, Property::Missing));
            assert!(connected(Property::Missing, yes));
            assert!(connected(yes, yes));
            assert!(!connected(no, yes));
            assert!(!connected(yes, no));
            assert!(!connected(Property::Missing, Property::Missing));
            assert!(!connected(Property::Invalid, yes));
            assert!(!connected(value(BOOLEAN, &[1]), Property::Missing));
            assert!(!connected(value(BYTE, &[255]), yes));
            assert!(!connected(value(BOOLEAN, &[255, 0]), yes));
        }

        #[test]
        fn invalid_or_unknown_battery_is_not_zero() {
            for x in [0, 64, 100] {
                assert_eq!(percent(value(BYTE, &[x])), Some(x));
            }
            for x in [101, 127, 255] {
                assert_eq!(percent(value(BYTE, &[x])), None);
            }
            assert_eq!(percent(value(7, &[64, 0, 0, 0])), None);
            assert_eq!(percent(value(BYTE | 0x1000, &[64])), None);
            assert_eq!(percent(value(BYTE, &[])), None);
            assert_eq!(percent(Property::Missing), None);
            let label = [b'M', 0, 0, 0];
            for missing in [
                Property::Missing,
                Property::Invalid,
                value(BYTE, &[101]),
                value(BYTE, &[255]),
                value(BOOLEAN, &[255]),
            ] {
                assert_eq!(
                    observation(
                        value(GUID, &LE),
                        value(BOOLEAN, &[255]),
                        Property::Missing,
                        missing,
                        value(STRING, &label),
                    ),
                    Some(BluetoothBattery {
                        name: "M".into(),
                        percent: None
                    })
                );
            }
            assert_eq!(
                observation(
                    value(GUID, &LE),
                    value(BOOLEAN, &[255]),
                    Property::Missing,
                    value(BYTE, &[80]),
                    value(STRING, &label),
                ),
                Some(BluetoothBattery {
                    name: "M".into(),
                    percent: Some(80)
                })
            );
            assert!(observation(
                value(GUID, &LE),
                Property::Missing,
                Property::Missing,
                value(BYTE, &[80]),
                value(STRING, &label),
            )
            .is_none());
        }

        #[test]
        fn bluetooth_names_are_bounded_valid_plain_utf16() {
            fn data(text: &str) -> Vec<u8> {
                text.encode_utf16()
                    .chain(Some(0))
                    .flat_map(u16::to_le_bytes)
                    .collect()
            }
            assert_eq!(
                name(value(STRING, &data("  Tai nghe Việt 🎧\n\u{202e} "))).as_deref(),
                Some("Tai nghe Việt 🎧")
            );
            assert_eq!(
                name(value(STRING, &data(&"a".repeat(100))))
                    .unwrap()
                    .chars()
                    .count(),
                MAX_NAME_CHARS
            );
            assert!(name(value(STRING, &data(&"a".repeat(300)))).is_none());
            assert!(name(value(STRING, &[0, 0xd8, 0, 0])).is_none());
            assert!(name(value(STRING, &[b'a', 0, b'b', 0])).is_none());
            assert!(name(value(STRING, &[b'a', 0, 0, 0, b'b', 0, 0, 0])).is_none());
            assert!(name(value(STRING, &[b'a', 0, 0])).is_none());
        }
    }
}

#[cfg(all(windows, feature = "bluetooth"))]
pub use battery::connected_bluetooth_batteries;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn month_grid_monday_first_leap_and_rollover() {
        let jan = calendar_month(2024, 1).unwrap();
        assert_eq!(jan.days[..7], [1, 2, 3, 4, 5, 6, 7]);
        let feb = calendar_month(2024, 2).unwrap();
        assert_eq!(feb.days[..7], [0, 0, 0, 1, 2, 3, 4]);
        assert_eq!(feb.days.iter().copied().max(), Some(29));
        assert_eq!(
            calendar_month(1900, 2).unwrap().days.into_iter().max(),
            Some(28)
        );
        assert_eq!(
            calendar_month(2000, 2).unwrap().days.into_iter().max(),
            Some(29)
        );
        let six_weeks = calendar_month(2026, 3).unwrap();
        assert_eq!(six_weeks.days[6], 1); // Sunday
        assert_eq!(six_weeks.days[36], 31);
        for month in [0, 13, u8::MAX] {
            assert!(calendar_month(2024, month).is_none());
        }
        for year in [i32::MIN, 1600, 10000, i32::MAX] {
            assert!(calendar_month(year, 1).is_none());
        }
        for y in [1601, 1900, 2000, 2024, 2100, 9999] {
            for m in 1..=12 {
                let cal = calendar_month(y, m).unwrap();
                let days: Vec<_> = cal.days.into_iter().filter(|n| *n > 0).collect();
                assert_eq!(days, (1..=days_in_month(y, m).unwrap()).collect::<Vec<_>>());
            }
        }
    }

    #[test]
    fn read_data_is_not_fabricated_and_explicit_write_is_clamped() {
        for value in [f32::INFINITY, f32::NEG_INFINITY, f32::NAN] {
            assert!(observed_volume(value, false).is_err());
            assert!(requested_volume(value).is_err());
        }
        assert!(observed_volume(-0.1, false).is_err());
        assert!(observed_volume(1.1, false).is_err());
        assert_eq!(
            observed_volume(0.5, true).unwrap(),
            Volume {
                scalar: 0.5,
                muted: true
            }
        );
        assert_eq!(requested_volume(-0.5).unwrap(), 0.0);
        assert_eq!(requested_volume(1.5).unwrap(), 1.0);
        assert_eq!(requested_volume(0.5).unwrap(), 0.5);
        let max = Volume {
            scalar: 0.99,
            muted: false,
        };
        let min = Volume {
            scalar: 0.01,
            muted: true,
        };
        assert_eq!(
            gesture(max, VolumeAction::Up).unwrap(),
            AudioWrite::Scalar(1.0)
        );
        assert_eq!(
            gesture(min, VolumeAction::Down).unwrap(),
            AudioWrite::Scalar(0.0)
        );
        assert_eq!(
            gesture(max, VolumeAction::ToggleMute).unwrap(),
            AudioWrite::Mute(true)
        );
        assert_eq!(
            gesture(min, VolumeAction::ToggleMute).unwrap(),
            AudioWrite::Mute(false)
        );
        let corrupt = Volume {
            scalar: f32::NAN,
            muted: false,
        };
        assert!(gesture(corrupt, VolumeAction::Up).is_err());
        assert!(gesture(corrupt, VolumeAction::ToggleMute).is_err());
    }
}
