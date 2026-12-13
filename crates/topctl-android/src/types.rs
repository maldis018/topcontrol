//! The records and enums Kotlin sees, and their mapping from
//! `topctl-proto` and `topctl-device` types. Mapping only: every value
//! comes from a decoded settings snapshot or a decoded push.

use topctl_device::volume::{Limit, Limits};
use topctl_proto::command::Setting;
use topctl_proto::types as proto;
use topctl_proto::{Change, Settings};

/// A raw-valued settings enum from `topctl_proto::types`, with the same
/// variants plus `Unknown` for values this version doesn't know. `writable`
/// ones also get `raw()`, the value written to the device.
macro_rules! raw_enum {
    ($(#[$m:meta])* $name:ident { $($variant:ident),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
        pub enum $name {
            $($variant,)+
            /// A raw value this version doesn't know.
            Unknown { raw: i32 },
        }

        impl From<proto::$name> for $name {
            fn from(p: proto::$name) -> Self {
                match p {
                    $(proto::$name::$variant => Self::$variant,)+
                    proto::$name::Unknown(raw) => Self::Unknown { raw },
                }
            }
        }
    };
    (writable $(#[$m:meta])* $name:ident { $($variant:ident),+ $(,)? }) => {
        raw_enum!($(#[$m])* $name { $($variant),+ });

        impl $name {
            pub(crate) fn raw(self) -> i32 {
                match self {
                    $(Self::$variant => proto::$name::$variant.raw(),)+
                    Self::Unknown { raw } => raw,
                }
            }
        }
    };
}

raw_enum!(writable
    /// Audio input.
    Input { Usb, Optical, Coaxial, Bluetooth }
);
raw_enum!(writable
    /// Analog output.
    Output { Rca, Trs, Both }
);
raw_enum!(writable
    /// Preamp (variable volume) or DAC mode (fixed, full-level output).
    DecodeMode { Preamp, Dac }
);
raw_enum!(writable
    /// Output voltage.
    OutputLevel { Low, High }
);
raw_enum!(writable
    /// Output polarity.
    Polarity { Normal, Reverse }
);
raw_enum!(
    /// Bluetooth radio mode. Shown only: there is no Bluetooth write.
    BluetoothMode {
        Always,
        InputOnly,
        Off
    }
);

/// PEQ preset. `Unknown.raw` is in the write value space of
/// `Setting::PeqPreset` (-1 off, 0..=2 EQ1 to EQ3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PeqPreset {
    Off,
    Eq1,
    Eq2,
    Eq3,
    Unknown { raw: i32 },
}

impl PeqPreset {
    /// From the `Setting::PeqPreset` value (what `Setting::current`
    /// returns and what is written).
    pub(crate) fn from_value(v: i32) -> Self {
        match v {
            -1 => Self::Off,
            0 => Self::Eq1,
            1 => Self::Eq2,
            2 => Self::Eq3,
            raw => Self::Unknown { raw },
        }
    }

    pub(crate) fn value(self) -> i32 {
        match self {
            Self::Off => -1,
            Self::Eq1 => 0,
            Self::Eq2 => 1,
            Self::Eq3 => 2,
            Self::Unknown { raw } => raw,
        }
    }
}

/// The remaining writable settings whose values are plain numbers. Volume,
/// mute, power, input, output, PEQ preset, decode mode, output level and
/// polarity have typed calls of their own. There is deliberately no volume
/// variant: volume is only written through the planned volume calls, which
/// apply the caller's floor and ceiling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SettingKind {
    /// Raw 0..=5 (F-1 to F-6, see `pcmFilterNames`), within the option mask.
    PcmFilter,
    /// Raw 0..=1 (see `dsdFilterNames`), within the option mask. Refused at
    /// the high output level, where the DAC fixes it to F-1.
    DsdFilter,
    /// Raw 0..=2; the panel shows level raw + 1.
    Brightness,
    /// Tenths of a dB, -95..=95 in steps of 5.
    Balance,
    /// Minutes, one of `autoPowerTimeouts` (0 = never).
    AutoPowerTimeout,
    /// Seconds, one of `dimScreenTimeouts` (0 = never).
    DimScreenTimeout,
}

impl SettingKind {
    pub(crate) fn setting(self) -> Setting {
        match self {
            Self::PcmFilter => Setting::PcmFilter,
            Self::DsdFilter => Setting::DsdFilter,
            Self::Brightness => Setting::Brightness,
            Self::Balance => Setting::Balance,
            Self::AutoPowerTimeout => Setting::AutoPowerTimeout,
            Self::DimScreenTimeout => Setting::DimScreenTimeout,
        }
    }
}

/// The user's volume floor and ceiling in dB, and their jump limit. Rust
/// enforces them; Kotlin only passes them in. Out-of-range or reversed
/// values are treated as the nearest sane limits (see
/// `topctl_device::volume::Limits`); a jump limit is never switched off by
/// a bad number, only by `jump_limit = false`.
///
/// The jump fields default to on at 6 dB in Kotlin's constructor, which
/// keeps tests short. App code builds limits with `copy` from saved or
/// default limits, so it never drops the user's jump setting.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct VolumeLimits {
    pub floor_db: f64,
    pub ceiling_db: f64,
    /// Cap each raise at `max_jump_db`. Off lets one write go straight to
    /// the ceiling.
    #[uniffi(default = true)]
    pub jump_limit: bool,
    /// Largest raise in one write while `jump_limit` is on, 1 to 30 dB
    /// once normalized. Kept while it is off.
    #[uniffi(default = 6.0)]
    pub max_jump_db: f64,
}

impl From<Limits> for VolumeLimits {
    fn from(l: Limits) -> Self {
        Self {
            floor_db: l.floor_db,
            ceiling_db: l.ceiling_db,
            jump_limit: l.jump_limit,
            max_jump_db: l.max_jump_db,
        }
    }
}

impl From<VolumeLimits> for Limits {
    fn from(l: VolumeLimits) -> Self {
        Self {
            floor_db: l.floor_db,
            ceiling_db: l.ceiling_db,
            jump_limit: l.jump_limit,
            max_jump_db: l.max_jump_db,
        }
    }
}

/// Which limit cut a volume request short.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum VolumeLimit {
    /// The user's ceiling.
    Ceiling,
    /// The user's floor.
    Floor,
    /// The user's jump limit (`VolumeLimits.maxJumpDb`).
    Jump,
}

impl From<Limit> for VolumeLimit {
    fn from(l: Limit) -> Self {
        match l {
            Limit::Ceiling => Self::Ceiling,
            Limit::Floor => Self::Floor,
            Limit::Jump => Self::Jump,
        }
    }
}

/// Result of a volume call.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct VolumeOutcome {
    /// The confirmed volume after the write, or the current one if nothing
    /// was sent.
    pub volume_db: f64,
    /// False when nothing was sent (already there, or held by a limit).
    pub sent: bool,
    /// Set when a limit cut the request short.
    pub limited: Option<VolumeLimit>,
}

/// Result of a setting write.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SettingOutcome {
    /// False when the value was already set and nothing was sent.
    pub sent: bool,
}

/// Which options the device offers: bit `i` set means raw value `i` is
/// available.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OptionMasks {
    pub input: u32,
    pub output: u32,
    pub brightness: u32,
    pub pcm_filter: u32,
    pub dsd_filter: u32,
    pub peq: u32,
}

/// The device's settings, from a snapshot plus the pushes since.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct DeviceState {
    pub volume_db: f64,
    pub muted: bool,
    /// False in standby.
    pub powered: bool,
    /// MCU firmware version, such as "1.69".
    pub firmware: String,
    pub device_name: String,
    pub input: Input,
    pub output: Output,
    pub peq_preset: PeqPreset,
    /// In DAC mode the volume is fixed and volume writes are refused.
    pub decode_mode: DecodeMode,
    pub output_level: OutputLevel,
    pub polarity: Polarity,
    /// Raw PCM filter (see `pcmFilterNames`).
    pub pcm_filter: i32,
    /// Raw DSD filter (see `dsdFilterNames`).
    pub dsd_filter: i32,
    /// Raw 0..=2; the panel shows level raw + 1.
    pub brightness: i32,
    /// Tenths of a dB; negative favors the left channel.
    pub balance_tenths_db: i32,
    /// 0 = never.
    pub auto_power_timeout_minutes: i32,
    /// 0 = never.
    pub dim_screen_timeout_seconds: i32,
    /// "48 kHz", "DSD64", "none".
    pub sample_rate: String,
    pub sample_rate_hz: Option<u32>,
    pub bluetooth_mode: BluetoothMode,
    pub bluetooth_connected: bool,
    pub aptx_adaptive: bool,
    pub bluetooth_firmware: String,
    /// XMOS USB firmware, such as "1.69/1.69".
    pub usb_firmware: String,
    pub masks: OptionMasks,
}

impl From<&Settings> for DeviceState {
    fn from(s: &Settings) -> Self {
        Self {
            volume_db: s.volume.db(),
            muted: s.muted,
            powered: s.powered,
            firmware: s.versions.mcu_label(),
            device_name: s.device_name.clone(),
            input: s.input.into(),
            output: s.output.into(),
            peq_preset: PeqPreset::from_value(Setting::PeqPreset.current(s)),
            decode_mode: s.decode_mode.into(),
            output_level: s.output_level.into(),
            polarity: s.polarity.into(),
            pcm_filter: s.pcm_filter,
            dsd_filter: s.dsd_filter,
            brightness: s.screen_brightness,
            balance_tenths_db: s.balance.0,
            auto_power_timeout_minutes: s.auto_power_timeout,
            dim_screen_timeout_seconds: s.dim_screen_timeout,
            sample_rate: s.sample_rate.label(),
            sample_rate_hz: s.sample_rate.hz(),
            bluetooth_mode: s.bluetooth_mode.into(),
            bluetooth_connected: s.bluetooth_connected,
            aptx_adaptive: s.aptx_adaptive,
            bluetooth_firmware: s.versions.bluetooth_label(),
            usb_firmware: s.versions.xmos_label(),
            masks: OptionMasks {
                input: s.masks.input.0,
                output: s.masks.output.0,
                brightness: s.masks.brightness.0,
                pcm_filter: s.masks.pcm_filter.0,
                dsd_filter: s.masks.dsd_filter.0,
                peq: s.masks.peq.0,
            },
        }
    }
}

/// One setting the device pushed (front panel, remote, or the echo of a
/// write), decoded by `topctl_proto::Event`.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum SettingChange {
    /// `on = false` is standby.
    Power {
        on: bool,
    },
    Volume {
        db: f64,
    },
    Mute {
        muted: bool,
    },
    Input {
        input: Input,
    },
    Output {
        output: Output,
    },
    PeqPreset {
        preset: PeqPreset,
    },
    DecodeMode {
        mode: DecodeMode,
    },
    OutputLevel {
        level: OutputLevel,
    },
    Polarity {
        polarity: Polarity,
    },
    PcmFilter {
        raw: i32,
    },
    DsdFilter {
        raw: i32,
    },
    Brightness {
        raw: i32,
    },
    Balance {
        tenths_db: i32,
    },
    AutoPowerTimeout {
        minutes: i32,
    },
    DimScreenTimeout {
        seconds: i32,
    },
    SampleRate {
        label: String,
        hz: Option<u32>,
    },
    BluetoothMode {
        mode: BluetoothMode,
    },
    BluetoothConnected {
        connected: bool,
    },
    AptxAdaptive {
        on: bool,
    },
}

impl SettingChange {
    /// The change as the listener sees it, or `None` for the fields
    /// `DeviceState` doesn't show (remote, key actions, display, ADAT, UAC
    /// mode). Those still update the cached snapshot but aren't reported,
    /// since the visible state doesn't change.
    pub(crate) fn from_change(c: &Change) -> Option<Self> {
        Some(match *c {
            Change::Power(on) => Self::Power { on },
            Change::Volume(v) => Self::Volume { db: v.db() },
            Change::Mute(muted) => Self::Mute { muted },
            Change::Input(i) => Self::Input { input: i.into() },
            Change::Output(o) => Self::Output { output: o.into() },
            Change::DecodeMode(m) => Self::DecodeMode { mode: m.into() },
            Change::OutputLevel(l) => Self::OutputLevel { level: l.into() },
            Change::Polarity(p) => Self::Polarity { polarity: p.into() },
            Change::PcmFilter(raw) => Self::PcmFilter { raw },
            Change::DsdFilter(raw) => Self::DsdFilter { raw },
            Change::ScreenBrightness(raw) => Self::Brightness { raw },
            Change::Balance(b) => Self::Balance { tenths_db: b.0 },
            Change::AutoPowerTimeout(minutes) => Self::AutoPowerTimeout { minutes },
            Change::DimScreenTimeout(seconds) => Self::DimScreenTimeout { seconds },
            Change::SampleRate(r) => Self::SampleRate {
                label: r.label(),
                hz: r.hz(),
            },
            Change::BluetoothMode(m) => Self::BluetoothMode { mode: m.into() },
            Change::BluetoothConnected(connected) => Self::BluetoothConnected { connected },
            Change::AptxAdaptive(on) => Self::AptxAdaptive { on },
            Change::RemoteEnabled(_)
            | Change::UacMode(_)
            | Change::AdatRate(_)
            | Change::AdatChannel(_)
            | Change::ResidentDisplay(_)
            | Change::RemoteLr(_)
            | Change::RemoteMute(_)
            | Change::RemoteC1Action(_)
            | Change::RemoteC2Action(_)
            | Change::KeyAction(_)
            | Change::KeyDoubleAction(_) => return None,
        })
    }
}

/// Apply a pushed change to a cached snapshot. Exhaustive on purpose: a new
/// `Change` variant in `topctl-proto` fails the build here until it is
/// mapped.
pub(crate) fn apply_change(s: &mut Settings, c: &Change) {
    match *c {
        Change::Power(p) => s.powered = p,
        Change::Volume(v) => s.volume = v,
        Change::Mute(m) => s.muted = m,
        Change::Input(i) => s.input = i,
        Change::Output(o) => s.output = o,
        Change::AptxAdaptive(a) => s.aptx_adaptive = a,
        Change::RemoteEnabled(r) => s.remote_enabled = r,
        Change::UacMode(m) => s.uac_mode = m,
        Change::ScreenBrightness(b) => s.screen_brightness = b,
        Change::PcmFilter(f) => s.pcm_filter = f,
        Change::DecodeMode(m) => s.decode_mode = m,
        Change::SampleRate(r) => s.sample_rate = r,
        Change::BluetoothMode(m) => s.bluetooth_mode = m,
        Change::AdatRate(r) => s.adat_rate = r,
        Change::AdatChannel(c) => s.adat_channel = c,
        Change::OutputLevel(l) => s.output_level = l,
        Change::DsdFilter(f) => s.dsd_filter = f,
        Change::Balance(b) => s.balance = b,
        Change::Polarity(p) => s.polarity = p,
        Change::DimScreenTimeout(t) => s.dim_screen_timeout = t,
        Change::ResidentDisplay(d) => s.resident_display = d,
        Change::RemoteLr(m) => s.remote_lr = m,
        Change::RemoteMute(m) => s.remote_mute = m,
        Change::AutoPowerTimeout(t) => s.auto_power_timeout = t,
        Change::RemoteC1Action(a) => s.remote_c1_action = a,
        Change::RemoteC2Action(a) => s.remote_c2_action = a,
        Change::KeyAction(a) => s.key_action = a,
        Change::KeyDoubleAction(a) => s.key_double_action = a,
        Change::BluetoothConnected(c) => s.bluetooth_connected = c,
    }
}

/// What the device reported, as the listener receives it.
// UniFFI can't pass a boxed record, and an event is built once and moved
// across the FFI, so the size difference costs nothing.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum DeviceEvent {
    /// A push or snapshot changed the state. `change` is the decoded push,
    /// or null for a snapshot.
    Changed {
        state: DeviceState,
        #[uniffi(default = None)]
        change: Option<SettingChange>,
    },
    /// The device entered (`standby = true`) or left standby. Sent after
    /// the `Changed` that carries the new `powered` value.
    Standby { standby: bool },
    /// The session ended: the reader or heartbeat died, or `shutdown` was
    /// called. Always the last event of a `Device`.
    Disconnected { reason: String },
}
