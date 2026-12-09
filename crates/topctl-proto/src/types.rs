//! Typed values for settings fields. Every enum keeps unknown raw values
//! (`Unknown(i32)`) instead of failing, so newer firmware still decodes.

use std::fmt;
use std::str::FromStr;

use serde::Serialize;

/// A name given on the command line did not match any option.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown {kind} {value:?}; expected one of: {}", expected.join(", "))]
pub struct UnknownName {
    pub kind: &'static str,
    pub value: String,
    pub expected: &'static [&'static str],
}

macro_rules! raw_enum {
    ($(#[$m:meta])* $name:ident, $kind:literal { $($variant:ident = $raw:literal => $label:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name {
            $($variant,)+
            /// A raw value this version does not know.
            Unknown(i32),
        }

        impl $name {
            /// Every known option, in raw-value order.
            pub const ALL: &'static [$name] = &[$($name::$variant),+];
            /// Labels of every known option.
            pub const LABELS: &'static [&'static str] = &[$($label),+];

            pub fn from_raw(raw: i32) -> Self {
                match raw {
                    $($raw => Self::$variant,)+
                    other => Self::Unknown(other),
                }
            }

            pub fn raw(self) -> i32 {
                match self {
                    $(Self::$variant => $raw,)+
                    Self::Unknown(r) => r,
                }
            }

            pub fn label(self) -> Option<&'static str> {
                match self {
                    $(Self::$variant => Some($label),)+
                    Self::Unknown(_) => None,
                }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                match self.label() {
                    Some(l) => f.write_str(l),
                    None => write!(f, "unknown({})", self.raw()),
                }
            }
        }

        impl FromStr for $name {
            type Err = UnknownName;
            fn from_str(s: &str) -> Result<Self, UnknownName> {
                $(if s.eq_ignore_ascii_case($label) {
                    return Ok(Self::$variant);
                })+
                Err(UnknownName { kind: $kind, value: s.to_owned(), expected: Self::LABELS })
            }
        }

        impl Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                match self.label() {
                    Some(l) => s.serialize_str(l),
                    None => s.serialize_i32(self.raw()),
                }
            }
        }
    };
}

raw_enum!(
    /// Audio input (settings offset 44, command 0x7104).
    Input, "input" {
        Usb = 0 => "usb",
        Optical = 1 => "optical",
        Coaxial = 2 => "coaxial",
        Bluetooth = 3 => "bluetooth",
    }
);

raw_enum!(
    /// Analogue output (offset 48, command 0x7105).
    Output, "output" {
        Rca = 0 => "rca",
        Trs = 1 => "trs",
        Both = 2 => "both",
    }
);

raw_enum!(
    /// Preamp (variable volume) or fixed-level DAC mode (offset 100, 0x710E).
    DecodeMode, "mode" {
        Preamp = 0 => "preamp",
        Dac = 1 => "dac",
    }
);

raw_enum!(
    /// Output voltage (offset 116, command 0x7117 "DacVoltage").
    OutputLevel, "level" {
        Low = 0 => "low",
        High = 1 => "high",
    }
);

raw_enum!(
    /// Output polarity (offset 136, command 0x7119).
    Polarity, "polarity" {
        Normal = 0 => "normal",
        Reverse = 1 => "reverse",
    }
);

raw_enum!(
    /// Bluetooth radio mode (offset 60, command 0x7113).
    BluetoothMode, "bluetooth mode" {
        Always = 0 => "always",
        InputOnly = 1 => "input",
        Off = 2 => "off",
    }
);

raw_enum!(
    /// What the idle screen shows (offset 144, command 0x711C).
    ResidentDisplay, "resident display" {
        Volume = 0 => "volume",
        Sampling = 1 => "sampling",
    }
);

raw_enum!(
    /// Remote left/right key behavior (offset 148, command 0x711E).
    RemoteLr, "remote lr mode" {
        InputOutput = 0 => "input-output",
        PreviousNext = 1 => "previous-next",
    }
);

raw_enum!(
    /// Remote mute key behavior (offset 152, command 0x711F).
    RemoteMute, "remote mute mode" {
        Device = 0 => "device",
        Auto = 1 => "auto",
    }
);

raw_enum!(
    /// USB audio class (offset 76). Read-only here: 0x7109 is denied.
    UacMode, "uac mode" {
        Uac2 = 0 => "uac2",
        Uac1 = 1 => "uac1",
    }
);

raw_enum!(
    /// Push 0x7134.
    SystemStatus, "system status" {
        Normal = 0 => "normal",
        Settings = 1 => "settings",
    }
);

raw_enum!(
    /// Push 0x7135.
    ScreenState, "screen state" {
        On = 0 => "on",
        Off = 1 => "off",
    }
);

/// Sample-rate code (offset 108, command 0x710F).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SampleRate(pub i32);

/// PCM or DSD stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SampleFormat {
    Pcm,
    Dsd,
}

const RATES: [u32; 16] = [
    44_100, 48_000, 88_200, 96_000, 176_400, 192_000, 352_800, 384_000, 705_600, 768_000,
    2_822_400, 5_644_800, 11_289_600, 22_579_200, 45_158_400, 49_152_000,
];
// Named from the rate in the table above: code 15 is 1024 x 44.1 kHz, code 16
// (49.152 MHz) is 1024 x 48 kHz. The E50 II's web app shows these as MHz.
const DSD_LABELS: [&str; 6] = [
    "DSD64",
    "DSD128",
    "DSD256",
    "DSD512",
    "DSD1024",
    "DSD1024 (48 kHz)",
];

impl SampleRate {
    /// Rate in Hz, or `None` for code 0 (no signal) and unknown codes.
    pub fn hz(self) -> Option<u32> {
        usize::try_from(self.0 - 1)
            .ok()
            .and_then(|i| RATES.get(i).copied())
    }

    pub fn format(self) -> Option<SampleFormat> {
        match self.0 {
            1..=10 => Some(SampleFormat::Pcm),
            11..=16 => Some(SampleFormat::Dsd),
            _ => None,
        }
    }

    /// Human label: "48 kHz", "DSD64", "none".
    pub fn label(self) -> String {
        match (self.format(), self.hz()) {
            (Some(SampleFormat::Pcm), Some(hz)) => {
                let khz = f64::from(hz) / 1000.0;
                if hz % 1000 == 0 {
                    format!("{khz:.0} kHz")
                } else {
                    format!("{khz:.1} kHz")
                }
            }
            (Some(SampleFormat::Dsd), _) => DSD_LABELS[(self.0 - 11) as usize].to_owned(),
            _ if self.0 == 0 => "none".to_owned(),
            _ => format!("unknown({})", self.0),
        }
    }
}

impl fmt::Display for SampleRate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label())
    }
}

impl Serialize for SampleRate {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut st = s.serialize_struct("SampleRate", 4)?;
        st.serialize_field("code", &self.0)?;
        st.serialize_field("hz", &self.hz())?;
        st.serialize_field("format", &self.format())?;
        st.serialize_field("label", &self.label())?;
        st.end()
    }
}

/// Channel balance, raw value in tenths of a dB (-95..=95, steps of 5).
/// Negative values favor the left channel (to be confirmed on device).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Balance(pub i32);

impl Balance {
    pub const MIN: i32 = -95;
    pub const MAX: i32 = 95;
    pub const STEP: i32 = 5;

    pub fn db(self) -> f64 {
        f64::from(self.0) / 10.0
    }

    /// From dB in 0.5 dB steps (-9.5..=9.5).
    pub fn from_db(db: f64) -> Option<Self> {
        if !db.is_finite() || db.abs() > 10.0 {
            return None;
        }
        let tenths = db * 10.0;
        let raw = tenths.round() as i32;
        let b = Balance(raw);
        ((tenths - f64::from(raw)).abs() < 1e-6 && b.is_valid()).then_some(b)
    }

    pub fn is_valid(self) -> bool {
        (Self::MIN..=Self::MAX).contains(&self.0) && self.0 % Self::STEP == 0
    }
}

impl Serialize for Balance {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut st = s.serialize_struct("Balance", 2)?;
        st.serialize_field("raw", &self.0)?;
        st.serialize_field("db", &self.db())?;
        st.end()
    }
}

/// Bit set of available options; bit `i` set means option `i` exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct OptionMask(pub u32);

impl OptionMask {
    pub fn allows(self, index: i32) -> bool {
        (0..32).contains(&index) && self.0 & (1 << index) != 0
    }
}

/// Firmware version word as "major.minor" (0x169 is "1.69").
pub fn version_label(v: u32) -> String {
    format!("{:x}.{:02x}", (v >> 8) & 0xFF, v & 0xFF)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enums_round_trip() {
        for &i in Input::ALL {
            assert_eq!(Input::from_raw(i.raw()), i);
            assert_eq!(i.label().unwrap().parse::<Input>().unwrap(), i);
        }
        assert_eq!(Input::from_raw(9), Input::Unknown(9));
        assert_eq!(Input::from_raw(9).to_string(), "unknown(9)");
        assert_eq!("TRS".parse::<Output>().unwrap(), Output::Trs);
        let err = "hdmi".parse::<Input>().unwrap_err();
        assert!(err.to_string().contains("usb, optical, coaxial, bluetooth"));
    }

    #[test]
    fn sample_rates() {
        assert_eq!(SampleRate(0).label(), "none");
        assert_eq!(SampleRate(1).label(), "44.1 kHz");
        assert_eq!(SampleRate(2).label(), "48 kHz");
        assert_eq!(SampleRate(2).hz(), Some(48_000));
        assert_eq!(SampleRate(10).hz(), Some(768_000));
        assert_eq!(SampleRate(11).label(), "DSD64");
        assert_eq!(SampleRate(15).label(), "DSD1024");
        assert_eq!(SampleRate(16).label(), "DSD1024 (48 kHz)");
        assert_eq!(SampleRate(16).hz(), Some(49_152_000));
        assert_eq!(SampleRate(17).label(), "unknown(17)");
        assert_eq!(SampleRate(-1).hz(), None);
    }

    /// Each DSD label's multiplier times 44.1 kHz or 48 kHz is the code's rate.
    #[test]
    fn dsd_labels_match_their_rates() {
        for code in 11..=16 {
            let rate = SampleRate(code);
            let label = rate.label();
            let multiplier: u32 = label
                .trim_start_matches("DSD")
                .split(' ')
                .next()
                .unwrap()
                .parse()
                .unwrap();
            let hz = rate.hz().unwrap();
            assert!(
                hz == multiplier * 44_100 || hz == multiplier * 48_000,
                "code {code}: {label} is not {hz} Hz"
            );
        }
    }

    #[test]
    fn balance() {
        assert_eq!(Balance::from_db(-9.5), Some(Balance(-95)));
        assert_eq!(Balance::from_db(0.5), Some(Balance(5)));
        assert_eq!(Balance::from_db(0.3), None);
        assert_eq!(Balance::from_db(10.0), None);
        assert_eq!(Balance::from_db(f64::NAN), None);
        assert!(Balance(-95).is_valid());
        assert!(!Balance(3).is_valid());
        assert_eq!(Balance(-15).db(), -1.5);
    }

    #[test]
    fn masks_and_versions() {
        assert!(OptionMask(63).allows(5));
        assert!(!OptionMask(63).allows(6));
        assert!(!OptionMask(u32::MAX).allows(-1));
        assert!(!OptionMask(u32::MAX).allows(32));
        assert_eq!(version_label(0x169), "1.69");
        assert_eq!(version_label(0x102), "1.02");
        assert_eq!(version_label(0x130), "1.30");
    }
}
