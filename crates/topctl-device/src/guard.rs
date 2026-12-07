//! Safety rules shared by every topctl front end (CLI and GUI).
//!
//! These sit on top of [`Setting::validate`], which only checks what the
//! device would accept. The rules here refuse writes that the device would
//! accept but that could be suddenly loud:
//!
//! - a volume increase of more than [`MAX_JUMP_DB`] in one write (also when
//!   muted, because any volume write unmutes the device);
//! - switching to DAC mode (fixed, full-level output) while unmuted;
//! - switching to the high output level while unmuted.
//!
//! The CLI can override them with `--allow-jump`; the GUI never does.

use std::time::Duration;

use topctl_proto::Settings;
use topctl_proto::command::Setting;
use topctl_proto::types::{DecodeMode, OutputLevel};
use topctl_proto::volume::Volume;

use crate::session::{Session, SessionError, WriteOutcome};

/// Largest volume increase allowed in one write.
pub const MAX_JUMP_DB: f64 = 6.0;

/// Why a write was refused by the safety rules.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum Refusal {
    #[error("refusing to raise volume by {gain_db:.1} dB in one step (limit {MAX_JUMP_DB} dB)")]
    VolumeJump { gain_db: f64 },
    #[error("DAC mode sets a fixed, full-level output; mute first")]
    DacModeUnmuted,
    #[error("high output level is louder; mute first")]
    HighLevelUnmuted,
}

/// Check one write against the current settings. Values the device itself
/// would reject (out of range) are left to [`Setting::validate`].
pub fn check(setting: Setting, value: i32, current: &Settings) -> Result<(), Refusal> {
    match setting {
        Setting::Volume => {
            let Ok(new) = Volume::from_raw(i64::from(value)) else {
                return Ok(());
            };
            let gain_db = new.db() - current.volume.db();
            // No exemption when muted: any volume write unmutes the device.
            if gain_db > MAX_JUMP_DB + 1e-9 {
                return Err(Refusal::VolumeJump { gain_db });
            }
        }
        Setting::DecodeMode if value == DecodeMode::Dac.raw() && !current.muted => {
            return Err(Refusal::DacModeUnmuted);
        }
        Setting::OutputLevel if value == OutputLevel::High.raw() && !current.muted => {
            return Err(Refusal::HighLevelUnmuted);
        }
        _ => {}
    }
    Ok(())
}

/// A guarded write failed: refused by the rules, or by the session.
#[derive(Debug, thiserror::Error)]
pub enum GuardedError {
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error(transparent)]
    Session(#[from] SessionError),
}

/// Check a write against `current` (a fresh snapshot the caller already
/// holds), then send it through [`Session::write`], which validates it
/// against another fresh snapshot and confirms it by echo and readback.
pub fn write(
    session: &Session,
    current: &Settings,
    setting: Setting,
    value: i32,
    timeout: Duration,
) -> Result<WriteOutcome, GuardedError> {
    check(setting, value, current)?;
    Ok(session.write(setting, value, timeout)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(muted: bool, raw: u8) -> Settings {
        let mut words = [0u32; 49];
        words[9] = u32::from(raw);
        words[10] = u32::from(muted);
        Settings::from_words(&words).unwrap()
    }

    #[test]
    fn volume_jump_limit_applies_even_when_muted() {
        for muted in [false, true] {
            let s = settings(muted, 40); // -20 dB
            assert!(check(Setting::Volume, 28, &s).is_ok()); // -14 dB, +6
            assert!(matches!(
                check(Setting::Volume, 26, &s),
                Err(Refusal::VolumeJump { .. })
            )); // -13 dB, +7
            assert!(check(Setting::Volume, 149, &s).is_ok()); // quieter
        }
    }

    #[test]
    fn loud_modes_need_mute() {
        let s = settings(false, 40);
        assert_eq!(
            check(Setting::DecodeMode, 1, &s),
            Err(Refusal::DacModeUnmuted)
        );
        assert_eq!(
            check(Setting::OutputLevel, 1, &s),
            Err(Refusal::HighLevelUnmuted)
        );
        assert!(check(Setting::DecodeMode, 0, &s).is_ok());
        assert!(check(Setting::OutputLevel, 0, &s).is_ok());
        let muted = settings(true, 40);
        assert!(check(Setting::DecodeMode, 1, &muted).is_ok());
        assert!(check(Setting::OutputLevel, 1, &muted).is_ok());
    }

    #[test]
    fn other_settings_pass() {
        let s = settings(false, 40);
        for setting in [Setting::Input, Setting::Mute, Setting::Balance] {
            assert!(check(setting, 1, &s).is_ok());
        }
    }
}
