//! The 196-byte settings snapshot returned by 0x710C (GetSettings).
//!
//! The device answers with 49 frames; each data word is stored
//! little-endian at `4 * index`. Field offsets come from Topping's web app
//! and were checked against the front panel on firmware V1.69.

use serde::Serialize;

use crate::types::{
    Balance, BluetoothMode, DecodeMode, Input, OptionMask, Output, OutputLevel, Polarity, RemoteLr,
    RemoteMute, ResidentDisplay, SampleRate, UacMode, version_label,
};
use crate::volume::Volume;

pub const SETTINGS_LEN: usize = 196;
pub const SETTINGS_FRAMES: usize = SETTINGS_LEN / 4;

/// Option masks reported by the device (which choices it offers).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OptionMasks {
    pub input: OptionMask,
    pub brightness: OptionMask,
    pub pcm_filter: OptionMask,
    pub dsd_filter: OptionMask,
    pub peq: OptionMask,
    pub output: OptionMask,
}

/// Firmware versions embedded in the snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Versions {
    /// XMOS USB firmware, e.g. 0x01690169.
    pub xmos: u32,
    /// MCU firmware, e.g. 0x169 for V1.69.
    pub mcu: u32,
    /// Bluetooth module firmware.
    pub bluetooth: u32,
}

impl Versions {
    pub fn mcu_label(&self) -> String {
        version_label(self.mcu)
    }
    pub fn bluetooth_label(&self) -> String {
        version_label(self.bluetooth)
    }
    pub fn xmos_label(&self) -> String {
        format!(
            "{}/{}",
            version_label(self.xmos >> 16),
            version_label(self.xmos & 0xFFFF)
        )
    }
}

/// Decoded settings.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Settings {
    pub powered: bool,
    pub device_name: String,
    pub volume: Volume,
    pub muted: bool,
    pub input: Input,
    pub output: Output,
    /// Bit flags; bit 0 is "EQ on".
    pub eq_enabled: i32,
    pub eq_config_index: i32,
    pub bluetooth_mode: BluetoothMode,
    pub aptx_adaptive: bool,
    pub bluetooth_connected: bool,
    pub remote_enabled: bool,
    pub uac_mode: UacMode,
    /// Raw 0..=2; the panel shows level `raw + 1`.
    pub screen_brightness: i32,
    /// Raw 0..=2 meaning 1x, 2x, 4x.
    pub adat_rate: i32,
    pub adat_channel: i32,
    pub pcm_filter: i32,
    pub dsd_filter: i32,
    pub decode_mode: DecodeMode,
    /// Minutes; 0 means never.
    pub auto_power_timeout: i32,
    pub sample_rate: SampleRate,
    /// 0 = off, otherwise preset index + 1.
    pub peq: i32,
    pub output_level: OutputLevel,
    pub versions: Versions,
    pub balance: Balance,
    pub polarity: Polarity,
    /// Seconds; 0 means never.
    pub dim_screen_timeout: i32,
    pub resident_display: ResidentDisplay,
    pub remote_lr: RemoteLr,
    pub remote_mute: RemoteMute,
    pub key_action: i32,
    pub key_double_action: i32,
    pub remote_c1_action: i32,
    pub remote_c2_action: i32,
    pub masks: OptionMasks,
    /// Fields whose raw values fall outside what the web app accepts.
    /// Empty on a healthy snapshot.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub anomalies: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SettingsError {
    #[error("expected {SETTINGS_FRAMES} words, got {0}")]
    WrongLength(usize),
}

struct Reader<'a>(&'a [u8; SETTINGS_LEN]);

impl Reader<'_> {
    fn i32(&self, off: usize) -> i32 {
        i32::from_le_bytes(self.0[off..off + 4].try_into().expect("4 bytes"))
    }
    fn u32(&self, off: usize) -> u32 {
        u32::from_le_bytes(self.0[off..off + 4].try_into().expect("4 bytes"))
    }
}

impl Settings {
    /// Build the buffer from 49 data words in frame order.
    pub fn from_words(words: &[u32]) -> Result<Self, SettingsError> {
        if words.len() != SETTINGS_FRAMES {
            return Err(SettingsError::WrongLength(words.len()));
        }
        let mut buf = [0u8; SETTINGS_LEN];
        for (i, w) in words.iter().enumerate() {
            buf[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
        }
        Ok(Self::parse(&buf))
    }

    /// Decode the buffer. Never fails: unexpected values are kept raw and
    /// listed in `anomalies`.
    pub fn parse(buf: &[u8; SETTINGS_LEN]) -> Self {
        let r = Reader(buf);
        let mut anomalies = Vec::new();
        let mut flag = |name: &str, off: usize| {
            let v = r.i32(off);
            if v != 0 && v != 1 {
                anomalies.push(format!("{name}={v}"));
            }
            v != 0
        };
        let powered = flag("powered", 0);
        let muted = flag("muted", 40);
        let aptx_adaptive = flag("aptx_adaptive", 64);
        let bluetooth_connected = flag("bluetooth_connected", 68);
        let remote_enabled = flag("remote_enabled", 72);

        let name_bytes = &buf[4..36];
        let end = name_bytes.iter().position(|&b| b == 0).unwrap_or(32);
        let device_name = String::from_utf8_lossy(&name_bytes[..end])
            .trim()
            .to_owned();

        let raw_volume = r.i32(36);
        let volume = Volume::from_raw(i64::from(raw_volume)).unwrap_or_else(|_| {
            anomalies.push(format!("volume={raw_volume}"));
            Volume::ZERO_DB
        });

        let mask = |off| OptionMask(r.u32(off));
        let s = Settings {
            powered,
            device_name,
            volume,
            muted,
            input: Input::from_raw(r.i32(44)),
            output: Output::from_raw(r.i32(48)),
            eq_enabled: r.i32(52),
            eq_config_index: r.i32(56),
            bluetooth_mode: BluetoothMode::from_raw(r.i32(60)),
            aptx_adaptive,
            bluetooth_connected,
            remote_enabled,
            uac_mode: UacMode::from_raw(r.i32(76)),
            screen_brightness: r.i32(80),
            adat_rate: r.i32(84),
            adat_channel: r.i32(88),
            pcm_filter: r.i32(92),
            dsd_filter: r.i32(96),
            decode_mode: DecodeMode::from_raw(r.i32(100)),
            auto_power_timeout: r.i32(104),
            sample_rate: SampleRate(r.i32(108)),
            peq: r.i32(112),
            output_level: OutputLevel::from_raw(r.i32(116)),
            versions: Versions {
                xmos: r.u32(120),
                mcu: r.u32(124),
                bluetooth: r.u32(128),
            },
            balance: Balance(r.i32(132)),
            polarity: Polarity::from_raw(r.i32(136)),
            dim_screen_timeout: r.i32(140),
            resident_display: ResidentDisplay::from_raw(r.i32(144)),
            remote_lr: RemoteLr::from_raw(r.i32(148)),
            remote_mute: RemoteMute::from_raw(r.i32(152)),
            key_action: r.i32(156),
            key_double_action: r.i32(160),
            remote_c1_action: r.i32(164),
            remote_c2_action: r.i32(168),
            masks: OptionMasks {
                input: mask(172),
                brightness: mask(176),
                pcm_filter: mask(180),
                dsd_filter: mask(184),
                peq: mask(188),
                output: mask(192),
            },
            anomalies,
        };
        s.with_range_checks()
    }

    fn with_range_checks(mut self) -> Self {
        let mut bad = |name: &str, v: i32, ok: bool| {
            if !ok {
                self.anomalies.push(format!("{name}={v}"));
            }
        };
        let r = |v: i32, lo: i32, hi: i32| (lo..=hi).contains(&v);
        bad("input", self.input.raw(), self.input.label().is_some());
        bad("output", self.output.raw(), self.output.label().is_some());
        bad(
            "eq_config_index",
            self.eq_config_index,
            r(self.eq_config_index, 0, 2),
        );
        bad(
            "bluetooth_mode",
            self.bluetooth_mode.raw(),
            self.bluetooth_mode.label().is_some(),
        );
        bad(
            "uac_mode",
            self.uac_mode.raw(),
            self.uac_mode.label().is_some(),
        );
        bad(
            "screen_brightness",
            self.screen_brightness,
            r(self.screen_brightness, 0, 2),
        );
        bad("adat_rate", self.adat_rate, r(self.adat_rate, 0, 2));
        bad(
            "adat_channel",
            self.adat_channel,
            r(self.adat_channel, 0, 3),
        );
        bad("pcm_filter", self.pcm_filter, r(self.pcm_filter, 0, 5));
        bad("dsd_filter", self.dsd_filter, r(self.dsd_filter, 0, 1));
        bad(
            "decode_mode",
            self.decode_mode.raw(),
            self.decode_mode.label().is_some(),
        );
        bad(
            "auto_power_timeout",
            self.auto_power_timeout,
            crate::command::AUTO_POWER_TIMEOUTS.contains(&self.auto_power_timeout),
        );
        bad(
            "sample_rate",
            self.sample_rate.0,
            r(self.sample_rate.0, 0, 16),
        );
        bad("peq", self.peq, r(self.peq, 0, 3));
        bad(
            "output_level",
            self.output_level.raw(),
            self.output_level.label().is_some(),
        );
        bad("balance", self.balance.0, self.balance.is_valid());
        bad(
            "polarity",
            self.polarity.raw(),
            self.polarity.label().is_some(),
        );
        bad(
            "dim_screen_timeout",
            self.dim_screen_timeout,
            crate::command::DIM_SCREEN_TIMEOUTS.contains(&self.dim_screen_timeout),
        );
        self
    }

    /// The display brightness level as shown on the panel (1..=3).
    pub fn brightness_level(&self) -> i32 {
        self.screen_brightness + 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrong_length() {
        assert_eq!(
            Settings::from_words(&[0; 48]),
            Err(SettingsError::WrongLength(48))
        );
    }

    #[test]
    fn unknown_values_kept_and_flagged() {
        let mut words = [0u32; SETTINGS_FRAMES];
        words[11] = 7; // input
        words[9] = 500; // volume
        words[26] = 1; // auto power
        words[35] = 5; // dim
        let s = Settings::from_words(&words).unwrap();
        assert_eq!(s.input, Input::Unknown(7));
        assert!(s.anomalies.contains(&"input=7".to_owned()));
        assert!(s.anomalies.contains(&"volume=500".to_owned()));
    }
}
