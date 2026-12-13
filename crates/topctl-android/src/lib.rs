//! UniFFI bindings for the Top Control Android app (Kotlin package
//! `dev.aldis.topcontrol.ffi`).
//!
//! This crate is the safety boundary between Kotlin and the DAC, and holds
//! no protocol logic of its own: the session, handshake, heartbeat, frame
//! checks, write validation and volume rules are `topctl-device`'s and
//! `topctl-proto`'s. Kotlin owns the USB I/O only. It pushes interrupt IN
//! reports in through [`Device::push_report`] and supplies a [`ReportSink`]
//! that sends the 16-byte frames the callback transport hands it (each
//! re-checked with `check_outgoing`).
//!
//! Kotlin can't build a request, send bytes of its own or pick a command:
//! there are only typed operations. Every setting write reads a fresh
//! snapshot and goes through `topctl_device::guard::write` (jump guard, DAC
//! mode and high output level only when muted, then range, option mask,
//! echo and readback checks). Volume is only written through
//! [`Device::volume_step`], [`Device::set_volume_db`] and
//! [`Device::lower_volume_by`], planned with `topctl_device::volume` and
//! the caller's limits. `tests/no_raw_writes.rs` checks the source for
//! anything that would bypass this.

mod device;
mod error;
mod types;

pub use device::{Device, DeviceListener, ReportSink, Timings};
pub use error::DeviceError;
pub use types::{
    BluetoothMode, DecodeMode, DeviceEvent, DeviceState, Input, OptionMasks, Output, OutputLevel,
    PeqPreset, Polarity, SettingChange, SettingKind, SettingOutcome, VolumeLimit, VolumeLimits,
    VolumeOutcome,
};

use topctl_device::volume::{JUMP_MAX_DB, JUMP_MIN_DB, Limits};
use topctl_proto::Volume;
use topctl_proto::command::{
    AUTO_POWER_TIMEOUTS, DIM_SCREEN_TIMEOUTS, DSD_FILTER_NAMES, PCM_FILTER_NAMES,
};

uniffi::setup_scaffolding!();

/// The limits an app uses when none have been saved.
#[uniffi::export]
pub fn default_limits() -> VolumeLimits {
    Limits::default().into()
}

/// First-run limits: the ceiling at the current level `volume_db`, the
/// floor 40 dB lower or at -60 dB, whichever is lower. The default limits
/// if `volume_db` isn't on the DAC's scale.
#[uniffi::export]
pub fn first_run_limits(volume_db: f64) -> VolumeLimits {
    Volume::from_db(volume_db)
        .map(Limits::first_run)
        .unwrap_or_default()
        .into()
}

/// `limits` snapped onto the DAC's scale and kept in order, at least 1 dB
/// apart (for saving what the user picked).
#[uniffi::export]
pub fn normalized_limits(limits: VolumeLimits) -> VolumeLimits {
    Limits::from(limits).normalized().into()
}

/// The range a user can set the jump limit to, in dB: `[min, max]`.
#[uniffi::export]
pub fn jump_limit_range_db() -> Vec<f64> {
    vec![JUMP_MIN_DB, JUMP_MAX_DB]
}

/// PCM filter names by raw value.
#[uniffi::export]
pub fn pcm_filter_names() -> Vec<String> {
    PCM_FILTER_NAMES.iter().map(|&s| s.to_owned()).collect()
}

/// DSD filter names by raw value.
#[uniffi::export]
pub fn dsd_filter_names() -> Vec<String> {
    DSD_FILTER_NAMES.iter().map(|&s| s.to_owned()).collect()
}

/// Valid auto power-off timeouts in minutes (0 = never).
#[uniffi::export]
pub fn auto_power_timeouts() -> Vec<i32> {
    AUTO_POWER_TIMEOUTS.to_vec()
}

/// Valid screen dim timeouts in seconds (0 = never).
#[uniffi::export]
pub fn dim_screen_timeouts() -> Vec<i32> {
    DIM_SCREEN_TIMEOUTS.to_vec()
}
