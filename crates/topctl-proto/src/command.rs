//! Command IDs, the deny list, and the only ways to build outgoing frames.
//!
//! Safety model: an outgoing frame can only be made through [`Request`],
//! whose constructors accept an allow-listed read ID, a [`Setting`] (an
//! enum with no variant for any denied command), or a fixed session frame.
//! [`check_outgoing`] re-checks the final bytes before they reach a
//! transport. There is no override.

use serde::Serialize;

use crate::frame::{FRAME_LEN, Frame, FrameKind, WRITE_LEN};
use crate::settings::Settings;
use crate::types::{Balance, OptionMask};
use crate::volume::Volume;

/// Known command IDs: the E50 II `0x71xx` set plus the legacy IDs used by
/// the handshake and connect-time pushes.
pub mod id {
    pub const CONNECT_STATE: u16 = 0x1101;
    pub const PEQ_PRESETS: u16 = 0x1106;
    /// Select PEQ preset: data 0..=2 (EQ1 to EQ3) or -1 (off). Write only.
    pub const SWITCH_MCU_CONFIG: u16 = 0x110E;
    pub const LEGACY_SAMPLING: u16 = 0x1107;
    pub const AGREEMENT_CONFIG: u16 = 0x1120;
    pub const HARDWARE_VERSION: u16 = 0x1201;
    pub const SOFTWARE_VERSION: u16 = 0x1202;
    pub const DEVICE_ID: u16 = 0x1203;
    pub const MCU_EQ_ENABLE_STATE: u16 = 0x1204;
    pub const MCU_EQ_CURRENT_CONFIG: u16 = 0x1206;
    pub const LEGACY_USB_SERIAL: u16 = 0x1207;

    pub const POWER_ON: u16 = 0x7101;
    pub const VOLUME: u16 = 0x7102;
    pub const MUTE: u16 = 0x7103;
    pub const INPUT_TYPE: u16 = 0x7104;
    pub const OUTPUT_TYPE: u16 = 0x7105;
    pub const AUDIO_BLUETOOTH: u16 = 0x7106;
    pub const BLUETOOTH_APTX: u16 = 0x7107;
    pub const REMOTE: u16 = 0x7108;
    pub const UAC_MODE: u16 = 0x7109;
    pub const SCREEN_BRIGHTNESS: u16 = 0x710A;
    pub const FACTORY_RESET: u16 = 0x710B;
    pub const GET_SETTINGS: u16 = 0x710C;
    pub const PCM_FILTER: u16 = 0x710D;
    pub const LINE_MODE: u16 = 0x710E;
    pub const GET_SAMPLING: u16 = 0x710F;
    pub const DISABLE_CONTROLLER: u16 = 0x7110;
    pub const CALL_C1: u16 = 0x7111;
    pub const CALL_C2: u16 = 0x7112;
    pub const BLUETOOTH_MODE: u16 = 0x7113;
    pub const CLEAR_BLUETOOTH_PAIRING: u16 = 0x7114;
    pub const ADAT_SAMPLING: u16 = 0x7115;
    pub const ADAT_CHANNEL: u16 = 0x7116;
    pub const DAC_VOLTAGE: u16 = 0x7117;
    pub const BALANCE: u16 = 0x7118;
    pub const POLARITY: u16 = 0x7119;
    pub const DSD_FILTER: u16 = 0x711A;
    pub const DIM_SCREEN_TIMEOUT: u16 = 0x711B;
    pub const RESIDENT_DISPLAY: u16 = 0x711C;
    pub const AUTO_POWER_TIMEOUT: u16 = 0x711D;
    pub const REMOTE_LR: u16 = 0x711E;
    pub const REMOTE_MUTE: u16 = 0x711F;
    pub const REMOTE_C1_ACTION: u16 = 0x7120;
    pub const REMOTE_C2_ACTION: u16 = 0x7121;
    pub const EXECUTE_REMOTE_C1: u16 = 0x7122;
    pub const EXECUTE_REMOTE_C2: u16 = 0x7123;
    pub const KEY_ACTION: u16 = 0x7124;
    pub const KEY_DOUBLE_ACTION: u16 = 0x7125;
    pub const EXECUTE_KEY_ACTION: u16 = 0x7126;
    pub const EXECUTE_KEY_DOUBLE_ACTION: u16 = 0x7127;
    pub const INPUT_OPTION_MASK: u16 = 0x7128;
    pub const BRIGHTNESS_OPTION_MASK: u16 = 0x7129;
    pub const PCM_FILTER_OPTION_MASK: u16 = 0x712A;
    pub const DSD_FILTER_OPTION_MASK: u16 = 0x712B;
    pub const PEQ_OPTION_MASK: u16 = 0x712C;
    pub const OUTPUT_OPTION_MASK: u16 = 0x712D;
    pub const SAVE_C1: u16 = 0x712E;
    pub const SAVE_C2: u16 = 0x712F;
    pub const SAVE_SYSTEM: u16 = 0x7130;
    pub const BLUETOOTH_STATE: u16 = 0x7131;
    pub const USB_SERIAL: u16 = 0x7132;
    pub const PEQ_PREVIEW_STATE: u16 = 0x7133;
    pub const SYSTEM_STATUS: u16 = 0x7134;
    pub const SCREEN_STATE: u16 = 0x7135;
    pub const HEARTBEAT: u16 = 0x7136;
}

/// Never sent, read or write: factory reset, UAC mode switch, disable
/// controller, scene call/save, clear Bluetooth pairing, execute key or
/// remote actions, save system.
pub const DENY_LIST: &[u16] = &[
    id::UAC_MODE,
    id::FACTORY_RESET,
    id::DISABLE_CONTROLLER,
    id::CALL_C1,
    id::CALL_C2,
    id::CLEAR_BLUETOOTH_PAIRING,
    id::EXECUTE_REMOTE_C1,
    id::EXECUTE_REMOTE_C2,
    id::EXECUTE_KEY_ACTION,
    id::EXECUTE_KEY_DOUBLE_ACTION,
    id::SAVE_C1,
    id::SAVE_C2,
    id::SAVE_SYSTEM,
];

/// Legacy IDs that are safe to read (version and status queries). Every
/// other legacy ID (config delete/rename/switch, shutdown, ...) is refused.
const LEGACY_READABLE: &[u16] = &[
    id::LEGACY_SAMPLING,
    id::HARDWARE_VERSION,
    id::SOFTWARE_VERSION,
    id::DEVICE_ID,
    id::MCU_EQ_ENABLE_STATE,
    id::MCU_EQ_CURRENT_CONFIG,
    id::LEGACY_USB_SERIAL,
];

/// How a command may be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Safety {
    /// On the deny list: never sent.
    Denied,
    /// May be read; writes only through [`Setting`] or [`SessionWrite`].
    Read,
    /// Not known to be safe: never sent.
    Unknown,
}

pub fn is_denied(cmd: u16) -> bool {
    DENY_LIST.contains(&cmd)
}

pub fn safety(cmd: u16) -> Safety {
    if is_denied(cmd) {
        Safety::Denied
    } else if (id::POWER_ON..=id::HEARTBEAT).contains(&cmd) || LEGACY_READABLE.contains(&cmd) {
        Safety::Read
    } else {
        Safety::Unknown
    }
}

/// Short name for logs and `watch` output.
pub fn name(cmd: u16) -> Option<&'static str> {
    use id::*;
    Some(match cmd {
        CONNECT_STATE => "connect_state",
        PEQ_PRESETS => "peq_presets",
        SWITCH_MCU_CONFIG => "peq_preset",
        LEGACY_SAMPLING => "legacy_sampling",
        0x1112 => "eq_ui",
        0x1116 => "legacy_1116",
        AGREEMENT_CONFIG => "agreement_config",
        HARDWARE_VERSION => "hardware_version",
        SOFTWARE_VERSION => "software_version",
        DEVICE_ID => "device_id",
        MCU_EQ_ENABLE_STATE => "mcu_eq_enable_state",
        MCU_EQ_CURRENT_CONFIG => "mcu_eq_current_config",
        LEGACY_USB_SERIAL => "legacy_usb_serial",
        POWER_ON => "power",
        VOLUME => "volume",
        MUTE => "mute",
        INPUT_TYPE => "input",
        OUTPUT_TYPE => "output",
        AUDIO_BLUETOOTH => "audio_bluetooth",
        BLUETOOTH_APTX => "aptx_adaptive",
        REMOTE => "remote",
        UAC_MODE => "uac_mode",
        SCREEN_BRIGHTNESS => "brightness",
        FACTORY_RESET => "factory_reset",
        GET_SETTINGS => "settings",
        PCM_FILTER => "pcm_filter",
        LINE_MODE => "decode_mode",
        GET_SAMPLING => "sample_rate",
        DISABLE_CONTROLLER => "disable_controller",
        CALL_C1 => "call_c1",
        CALL_C2 => "call_c2",
        BLUETOOTH_MODE => "bluetooth_mode",
        CLEAR_BLUETOOTH_PAIRING => "clear_bluetooth_pairing",
        ADAT_SAMPLING => "adat_rate",
        ADAT_CHANNEL => "adat_channel",
        DAC_VOLTAGE => "output_level",
        BALANCE => "balance",
        POLARITY => "polarity",
        DSD_FILTER => "dsd_filter",
        DIM_SCREEN_TIMEOUT => "dim_screen_timeout",
        RESIDENT_DISPLAY => "resident_display",
        AUTO_POWER_TIMEOUT => "auto_power_timeout",
        REMOTE_LR => "remote_lr",
        REMOTE_MUTE => "remote_mute",
        REMOTE_C1_ACTION => "remote_c1_action",
        REMOTE_C2_ACTION => "remote_c2_action",
        EXECUTE_REMOTE_C1 => "execute_remote_c1",
        EXECUTE_REMOTE_C2 => "execute_remote_c2",
        KEY_ACTION => "key_action",
        KEY_DOUBLE_ACTION => "key_double_action",
        EXECUTE_KEY_ACTION => "execute_key_action",
        EXECUTE_KEY_DOUBLE_ACTION => "execute_key_double_action",
        INPUT_OPTION_MASK => "input_mask",
        BRIGHTNESS_OPTION_MASK => "brightness_mask",
        PCM_FILTER_OPTION_MASK => "pcm_filter_mask",
        DSD_FILTER_OPTION_MASK => "dsd_filter_mask",
        PEQ_OPTION_MASK => "peq_mask",
        OUTPUT_OPTION_MASK => "output_mask",
        SAVE_C1 => "save_c1",
        SAVE_C2 => "save_c2",
        SAVE_SYSTEM => "save_system",
        BLUETOOTH_STATE => "bluetooth_state",
        USB_SERIAL => "usb_serial",
        PEQ_PREVIEW_STATE => "peq_preview_state",
        SYSTEM_STATUS => "system_status",
        SCREEN_STATE => "screen_state",
        HEARTBEAT => "heartbeat",
        _ => return None,
    })
}

/// Everyday settings that may be written. No variant maps to a denied ID,
/// so a denied write cannot be expressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Setting {
    Power,
    Volume,
    Mute,
    Input,
    Output,
    PcmFilter,
    DsdFilter,
    Brightness,
    Balance,
    Polarity,
    DecodeMode,
    OutputLevel,
    AutoPowerTimeout,
    DimScreenTimeout,
    /// PEQ preset: 0..=2 for EQ1 to EQ3, -1 for off. Sent as legacy 0x110E.
    PeqPreset,
}

/// PCM filter names by raw value (0x710D, snapshot offset 92), as TOPPING
/// Home shows them. Raw `n` is filter F-(n+1): TOPPING Home builds its list
/// with value `i` for label `e50iiPcmFilterF{i + 1}` and uses the snapshot
/// value unchanged (docs/protocol-findings.md).
pub const PCM_FILTER_NAMES: [&str; 6] = [
    "F-1: Sharp Roll-Off",
    "F-2: Slow Roll-Off",
    "F-3: SD Sharp Roll-Off",
    "F-4: SD Slow Roll-Off",
    "F-5: Super Slow Roll-Off",
    "F-6: LD Short Delay",
];
/// DSD filter names by raw value (0x711A, snapshot offset 96), as for
/// [`PCM_FILTER_NAMES`].
pub const DSD_FILTER_NAMES: [&str; 2] = ["F-1: 37kHz", "F-2: 65kHz"];

/// Name of a PCM filter raw value, if it is one.
pub fn pcm_filter_name(raw: i32) -> Option<&'static str> {
    usize::try_from(raw)
        .ok()
        .and_then(|i| PCM_FILTER_NAMES.get(i).copied())
}

/// Name of a DSD filter raw value, if it is one.
pub fn dsd_filter_name(raw: i32) -> Option<&'static str> {
    usize::try_from(raw)
        .ok()
        .and_then(|i| DSD_FILTER_NAMES.get(i).copied())
}

/// Valid auto power-off timeouts in minutes (0 = never).
pub const AUTO_POWER_TIMEOUTS: &[i32] = &[0, 1, 5, 10];
/// Valid screen dim timeouts in seconds (0 = never).
pub const DIM_SCREEN_TIMEOUTS: &[i32] = &[0, 5, 10, 30, 60];

/// A write value that the device would not accept, or that the current
/// state does not allow.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WriteError {
    #[error("{setting:?} value {value} is out of range ({expected})")]
    OutOfRange {
        setting: Setting,
        value: i32,
        expected: String,
    },
    #[error("{setting:?} option {value} is not offered by this device (option mask {mask:#x})")]
    NotOffered {
        setting: Setting,
        value: i32,
        mask: u32,
    },
    #[error("volume is fixed in DAC mode; switch to preamp mode first")]
    FixedVolume,
}

impl Setting {
    pub fn cmd(self) -> u16 {
        use id::*;
        match self {
            Self::Power => POWER_ON,
            Self::PeqPreset => SWITCH_MCU_CONFIG,
            Self::Volume => VOLUME,
            Self::Mute => MUTE,
            Self::Input => INPUT_TYPE,
            Self::Output => OUTPUT_TYPE,
            Self::PcmFilter => PCM_FILTER,
            Self::DsdFilter => DSD_FILTER,
            Self::Brightness => SCREEN_BRIGHTNESS,
            Self::Balance => BALANCE,
            Self::Polarity => POLARITY,
            Self::DecodeMode => LINE_MODE,
            Self::OutputLevel => DAC_VOLTAGE,
            Self::AutoPowerTimeout => AUTO_POWER_TIMEOUT,
            Self::DimScreenTimeout => DIM_SCREEN_TIMEOUT,
        }
    }

    /// The raw value of this setting in a settings snapshot.
    pub fn current(self, s: &Settings) -> i32 {
        match self {
            Self::Power => i32::from(s.powered),
            // Snapshot `peq` is 0 for off, 1..=3 for EQ1 to EQ3 (as the web
            // app reads it). `eq_enabled` does not stay set and is not used.
            Self::PeqPreset => s.peq - 1,
            Self::Volume => i32::from(s.volume.raw()),
            Self::Mute => i32::from(s.muted),
            Self::Input => s.input.raw(),
            Self::Output => s.output.raw(),
            Self::PcmFilter => s.pcm_filter,
            Self::DsdFilter => s.dsd_filter,
            Self::Brightness => s.screen_brightness,
            Self::Balance => s.balance.0,
            Self::Polarity => s.polarity.raw(),
            Self::DecodeMode => s.decode_mode.raw(),
            Self::OutputLevel => s.output_level.raw(),
            Self::AutoPowerTimeout => s.auto_power_timeout,
            Self::DimScreenTimeout => s.dim_screen_timeout,
        }
    }

    /// Check a value against fixed ranges and the device's option masks
    /// from a fresh snapshot.
    pub fn validate(self, value: i32, current: &Settings) -> Result<(), WriteError> {
        let range = |lo: i32, hi: i32| {
            if (lo..=hi).contains(&value) {
                Ok(())
            } else {
                Err(WriteError::OutOfRange {
                    setting: self,
                    value,
                    expected: format!("{lo}..={hi}"),
                })
            }
        };
        let one_of = |set: &[i32]| {
            if set.contains(&value) {
                Ok(())
            } else {
                Err(WriteError::OutOfRange {
                    setting: self,
                    value,
                    expected: format!("one of {set:?}"),
                })
            }
        };
        let masked = |lo: i32, hi: i32, mask: OptionMask| {
            range(lo, hi)?;
            if mask.allows(value) {
                Ok(())
            } else {
                Err(WriteError::NotOffered {
                    setting: self,
                    value,
                    mask: mask.0,
                })
            }
        };
        let m = &current.masks;
        match self {
            Self::Volume => {
                if current.decode_mode == crate::types::DecodeMode::Dac {
                    return Err(WriteError::FixedVolume);
                }
                range(0, i32::from(Volume::MAX_RAW))
            }
            Self::Power | Self::Mute | Self::Polarity | Self::DecodeMode | Self::OutputLevel => {
                range(0, 1)
            }
            Self::PeqPreset => range(-1, 2),
            Self::Input => masked(0, 3, m.input),
            Self::Output => masked(0, 2, m.output),
            Self::PcmFilter => masked(0, 5, m.pcm_filter),
            Self::DsdFilter => masked(0, 1, m.dsd_filter),
            Self::Brightness => masked(0, 2, m.brightness),
            Self::Balance => {
                if Balance(value).is_valid() {
                    Ok(())
                } else {
                    Err(WriteError::OutOfRange {
                        setting: self,
                        value,
                        expected: "-95..=95 in steps of 5".into(),
                    })
                }
            }
            Self::AutoPowerTimeout => one_of(AUTO_POWER_TIMEOUTS),
            Self::DimScreenTimeout => one_of(DIM_SCREEN_TIMEOUTS),
        }
    }
}

/// Fixed writes the session itself needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionWrite {
    /// 0x1101 = 1, first handshake frame.
    ConnectState,
    /// 0x1120 = 1, second handshake frame.
    AgreementConfig,
    /// 0x7136 = 1, sent every second.
    Heartbeat,
}

/// The read the handshake ends with.
pub const HANDSHAKE_READ: u16 = id::MCU_EQ_ENABLE_STATE;

/// A frame the device may be sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Request(Frame);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RefusedError {
    #[error("command {0:#06x} is on the deny list")]
    Denied(u16),
    #[error("command {0:#06x} is not known to be safe to read")]
    UnknownCommand(u16),
    #[error("outgoing bytes are not a valid frame")]
    Malformed,
    #[error("write to {0:#06x} is not on the write allow list")]
    WriteNotAllowed(u16),
}

fn single(kind: FrameKind, cmd: u16, data: u32) -> Frame {
    Frame {
        kind,
        total: 1,
        cur: 1,
        cmd,
        data,
    }
}

impl Request {
    /// A read (type 0x10, data 0). Only allow-listed IDs.
    pub fn read(cmd: u16) -> Result<Self, RefusedError> {
        match safety(cmd) {
            Safety::Read => Ok(Self(single(FrameKind::ReadNack, cmd, 0))),
            Safety::Denied => Err(RefusedError::Denied(cmd)),
            Safety::Unknown => Err(RefusedError::UnknownCommand(cmd)),
        }
    }

    /// A settings write (type 0x20). Call [`Setting::validate`] first; this
    /// only builds the frame.
    pub fn write(setting: Setting, value: i32) -> Self {
        Self(single(FrameKind::WriteNack, setting.cmd(), value as u32))
    }

    pub fn session(w: SessionWrite) -> Self {
        let cmd = match w {
            SessionWrite::ConnectState => id::CONNECT_STATE,
            SessionWrite::AgreementConfig => id::AGREEMENT_CONFIG,
            SessionWrite::Heartbeat => id::HEARTBEAT,
        };
        Self(single(FrameKind::WriteNack, cmd, 1))
    }

    pub fn frame(&self) -> &Frame {
        &self.0
    }

    /// The 17 bytes written to hidraw: report ID 0, then the frame.
    pub fn to_hidraw(&self, crc: bool) -> [u8; WRITE_LEN] {
        let mut out = [0u8; WRITE_LEN];
        out[1..].copy_from_slice(&self.0.encode(crc));
        out
    }
}

fn write_allowed(cmd: u16, data: u32) -> bool {
    use id::*;
    if cmd == SWITCH_MCU_CONFIG {
        return (-1..=2).contains(&(data as i32));
    }
    matches!(
        cmd,
        CONNECT_STATE
            | AGREEMENT_CONFIG
            | HEARTBEAT
            | POWER_ON
            | VOLUME
            | MUTE
            | INPUT_TYPE
            | OUTPUT_TYPE
            | PCM_FILTER
            | DSD_FILTER
            | SCREEN_BRIGHTNESS
            | BALANCE
            | POLARITY
            | LINE_MODE
            | DAC_VOLTAGE
            | AUTO_POWER_TIMEOUT
            | DIM_SCREEN_TIMEOUT
    )
}

/// Last check on the exact bytes about to be written. Transports call this
/// on every write, independent of how the bytes were built.
pub fn check_outgoing(bytes: &[u8; WRITE_LEN]) -> Result<(), RefusedError> {
    if bytes[0] != 0 {
        return Err(RefusedError::Malformed);
    }
    let frame: &[u8; FRAME_LEN] = bytes[1..].try_into().map_err(|_| RefusedError::Malformed)?;
    let f = match Frame::decode(frame) {
        Ok(Some(f)) => f,
        _ => return Err(RefusedError::Malformed),
    };
    if is_denied(f.cmd) {
        return Err(RefusedError::Denied(f.cmd));
    }
    if f.total != 1 {
        return Err(RefusedError::Malformed);
    }
    match f.kind {
        FrameKind::ReadNack if safety(f.cmd) == Safety::Read && f.data == 0 => Ok(()),
        FrameKind::ReadNack => Err(RefusedError::UnknownCommand(f.cmd)),
        FrameKind::WriteNack if write_allowed(f.cmd, f.data) => Ok(()),
        _ => Err(RefusedError::WriteNotAllowed(f.cmd)),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn filter_names_are_zero_based() {
        use super::{dsd_filter_name, pcm_filter_name};
        assert_eq!(pcm_filter_name(0), Some("F-1: Sharp Roll-Off"));
        assert_eq!(pcm_filter_name(3), Some("F-4: SD Slow Roll-Off"));
        assert_eq!(pcm_filter_name(5), Some("F-6: LD Short Delay"));
        assert_eq!(pcm_filter_name(6), None);
        assert_eq!(pcm_filter_name(-1), None);
        assert_eq!(dsd_filter_name(1), Some("F-2: 65kHz"));
        assert_eq!(dsd_filter_name(2), None);
    }

    use super::*;

    const ALL_SETTINGS: &[Setting] = &[
        Setting::Power,
        Setting::PeqPreset,
        Setting::Volume,
        Setting::Mute,
        Setting::Input,
        Setting::Output,
        Setting::PcmFilter,
        Setting::DsdFilter,
        Setting::Brightness,
        Setting::Balance,
        Setting::Polarity,
        Setting::DecodeMode,
        Setting::OutputLevel,
        Setting::AutoPowerTimeout,
        Setting::DimScreenTimeout,
    ];

    #[test]
    fn deny_list_is_unreachable() {
        for &cmd in DENY_LIST {
            assert_eq!(safety(cmd), Safety::Denied);
            assert_eq!(Request::read(cmd), Err(RefusedError::Denied(cmd)));
            for kind in [
                FrameKind::ReadNack,
                FrameKind::WriteNack,
                FrameKind::WriteAck,
            ] {
                for crc in [false, true] {
                    let mut bytes = [0u8; WRITE_LEN];
                    bytes[1..].copy_from_slice(&single(kind, cmd, 1).encode(crc));
                    assert_eq!(check_outgoing(&bytes), Err(RefusedError::Denied(cmd)));
                }
            }
        }
        for &s in ALL_SETTINGS {
            assert!(!is_denied(s.cmd()), "{s:?}");
            assert!(write_allowed(s.cmd(), 1), "{s:?}");
        }
    }

    #[test]
    fn every_built_request_passes_the_guard() {
        for &s in ALL_SETTINGS {
            for crc in [false, true] {
                assert_eq!(check_outgoing(&Request::write(s, 1).to_hidraw(crc)), Ok(()));
            }
        }
        for w in [
            SessionWrite::ConnectState,
            SessionWrite::AgreementConfig,
            SessionWrite::Heartbeat,
        ] {
            assert_eq!(
                check_outgoing(&Request::session(w).to_hidraw(false)),
                Ok(())
            );
        }
        for cmd in 0..=u16::MAX {
            if let Ok(r) = Request::read(cmd) {
                assert_eq!(check_outgoing(&r.to_hidraw(false)), Ok(()));
            }
        }
    }

    #[test]
    fn unknown_and_dangerous_legacy_refused() {
        // deleteConfig, shutdownState, configSwitch.
        for cmd in [0x110A, 0x1111, 0x9E01, 0x0000, 0x7137] {
            assert!(Request::read(cmd).is_err(), "{cmd:#x}");
        }
        let mut bytes = [0u8; WRITE_LEN];
        bytes[1..].copy_from_slice(&single(FrameKind::WriteNack, id::REMOTE, 1).encode(false));
        assert_eq!(
            check_outgoing(&bytes),
            Err(RefusedError::WriteNotAllowed(id::REMOTE))
        );
        // Legacy writes: only 0x110E, and only with data -1..=2.
        for (cmd, data, ok) in [
            (id::SWITCH_MCU_CONFIG, u32::MAX, true),
            (id::SWITCH_MCU_CONFIG, 0, true),
            (id::SWITCH_MCU_CONFIG, 2, true),
            (id::SWITCH_MCU_CONFIG, 3, false),
            (id::SWITCH_MCU_CONFIG, (-2i32) as u32, false),
            (0x110A, 0, false),
        ] {
            let mut b = [0u8; WRITE_LEN];
            b[1..].copy_from_slice(&single(FrameKind::WriteNack, cmd, data).encode(false));
            assert_eq!(check_outgoing(&b).is_ok(), ok, "{cmd:#x}={data:#x}");
        }
        assert!(Request::read(id::SWITCH_MCU_CONFIG).is_err());
        bytes[0] = 1;
        assert_eq!(check_outgoing(&bytes), Err(RefusedError::Malformed));
    }

    #[test]
    fn hidraw_layout_matches_probe() {
        let r = Request::read(id::GET_SETTINGS).unwrap();
        assert_eq!(
            crate::frame::to_hex(&r.to_hidraw(false)),
            "002233100101710c000000000000667700"
        );
        assert_eq!(
            crate::frame::to_hex(&Request::session(SessionWrite::ConnectState).to_hidraw(false)),
            "0022332001011101000000010000667700"
        );
    }
}
