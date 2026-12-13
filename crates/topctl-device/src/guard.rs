//! Safety rules shared by every topctl front end (CLI, desktop and Android).
//!
//! These sit on top of [`Setting::validate`], which only checks what the
//! device would accept. The rules here refuse writes that the device would
//! accept but that could be suddenly loud:
//!
//! - a volume increase of more than the caller's jump limit in one write
//!   (also when muted, because any volume write unmutes the device). The
//!   CLI always uses [`MAX_JUMP_DB`]; the apps use the user's
//!   [`Limits::max_raise`](crate::volume::Limits::max_raise), which is
//!   [`MAX_JUMP_DB`] unless they change it, and `None` if they turn it off;
//! - switching to DAC mode (fixed, full-level output) while unmuted;
//! - switching to the high output level while unmuted.
//!
//! The CLI can skip them with `--allow-jump`. The apps always check them:
//! turning the jump limit off passes `None`, and the desktop app mutes
//! before the two switches instead of skipping the check.

use std::time::Duration;

use topctl_proto::Settings;
use topctl_proto::command::Setting;
use topctl_proto::types::{DecodeMode, OutputLevel};
use topctl_proto::volume::Volume;

use crate::session::{Session, SessionError, WriteOutcome};

/// Largest volume increase allowed in one write by default: the CLI's
/// fixed limit, and the apps' until the user changes it.
pub const MAX_JUMP_DB: f64 = 6.0;

/// Why a write was refused by the safety rules.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum Refusal {
    #[error("refusing to raise volume by {gain_db:.1} dB in one step (limit {limit_db} dB)")]
    VolumeJump { gain_db: f64, limit_db: f64 },
    #[error("DAC mode sets a fixed, full-level output; mute first")]
    DacModeUnmuted,
    #[error("high output level is louder; mute first")]
    HighLevelUnmuted,
}

/// Check one write against the current settings. `max_raise` is the
/// largest volume increase allowed in this write, or `None` for no jump
/// limit; it only applies to volume writes. It fails closed: a NaN or
/// infinite limit, or a NaN gain, refuses any raise. Values the device itself would
/// reject (out of range) are left to [`Setting::validate`].
pub fn check(
    setting: Setting,
    value: i32,
    current: &Settings,
    max_raise: Option<f64>,
) -> Result<(), Refusal> {
    match setting {
        Setting::Volume => {
            let Ok(new) = Volume::from_raw(i64::from(value)) else {
                return Ok(());
            };
            let gain_db = new.db() - current.volume.db();
            // No exemption when muted: any volume write unmutes the device.
            if let Some(limit_db) = max_raise
                && !raise_allowed(gain_db, limit_db)
            {
                return Err(Refusal::VolumeJump { gain_db, limit_db });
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

/// Whether a volume change of `gain_db` is within `limit_db`. Fails
/// closed: true only when the change is known to be quieter (or no change)
/// or within a finite limit, so a NaN gain or a NaN or infinite limit
/// refuses any raise. Going quieter is always allowed.
fn raise_allowed(gain_db: f64, limit_db: f64) -> bool {
    gain_db <= 0.0 || (limit_db.is_finite() && gain_db <= limit_db + 1e-9)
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
/// holds) and `max_raise` (see [`check`]), then send it through
/// [`Session::write`], which validates it against another fresh snapshot
/// and confirms it by echo and readback.
pub fn write(
    session: &Session,
    current: &Settings,
    setting: Setting,
    value: i32,
    max_raise: Option<f64>,
    timeout: Duration,
) -> Result<WriteOutcome, GuardedError> {
    check(setting, value, current, max_raise)?;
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

    const SIX: Option<f64> = Some(MAX_JUMP_DB);

    #[test]
    fn volume_jump_limit_applies_even_when_muted() {
        for muted in [false, true] {
            let s = settings(muted, 40); // -20 dB
            assert!(check(Setting::Volume, 28, &s, SIX).is_ok()); // -14 dB, +6
            assert!(matches!(
                check(Setting::Volume, 26, &s, SIX),
                Err(Refusal::VolumeJump { .. })
            )); // -13 dB, +7
            assert!(check(Setting::Volume, 149, &s, SIX).is_ok()); // quieter
        }
    }

    #[test]
    fn volume_jump_limit_follows_the_callers_limit() {
        let s = settings(false, 40); // -20 dB
        // 3 dB: -17 allowed, -16.5 refused.
        assert!(check(Setting::Volume, 34, &s, Some(3.0)).is_ok());
        assert_eq!(
            check(Setting::Volume, 33, &s, Some(3.0)),
            Err(Refusal::VolumeJump {
                gain_db: 3.5,
                limit_db: 3.0
            })
        );
        // 12 dB: -8 allowed, -7.5 refused.
        assert!(check(Setting::Volume, 16, &s, Some(12.0)).is_ok());
        assert!(check(Setting::Volume, 15, &s, Some(12.0)).is_err());
        // No limit: straight to 0 dB, muted or not.
        assert!(check(Setting::Volume, 0, &s, None).is_ok());
        assert!(check(Setting::Volume, 0, &settings(true, 40), None).is_ok());
    }

    #[test]
    fn volume_jump_limit_fails_closed() {
        for muted in [false, true] {
            let s = settings(muted, 40); // -20 dB
            for limit in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
                // Any raise is refused, even a small one or straight to 0 dB.
                for raw in [39, 28, 0] {
                    assert!(
                        matches!(
                            check(Setting::Volume, raw, &s, Some(limit)),
                            Err(Refusal::VolumeJump { .. })
                        ),
                        "limit {limit}, raw {raw}"
                    );
                }
                // Going quieter or staying put still works.
                assert!(check(Setting::Volume, 149, &s, Some(limit)).is_ok());
                assert!(check(Setting::Volume, 40, &s, Some(limit)).is_ok());
            }
        }
    }

    #[test]
    fn nan_gain_is_refused() {
        // Volume::db() never gives NaN, so test the comparison `check` uses.
        let refuses = |gain_db, limit_db| !raise_allowed(gain_db, limit_db);
        assert!(refuses(f64::NAN, MAX_JUMP_DB));
        assert!(refuses(f64::NAN, f64::NAN));
        assert!(!refuses(MAX_JUMP_DB, MAX_JUMP_DB));
        assert!(refuses(MAX_JUMP_DB + 0.5, MAX_JUMP_DB));
    }

    #[test]
    fn loud_modes_need_mute() {
        let s = settings(false, 40);
        // With the jump limit on or off: it doesn't touch these rules.
        for max_raise in [SIX, None] {
            assert_eq!(
                check(Setting::DecodeMode, 1, &s, max_raise),
                Err(Refusal::DacModeUnmuted)
            );
            assert_eq!(
                check(Setting::OutputLevel, 1, &s, max_raise),
                Err(Refusal::HighLevelUnmuted)
            );
            assert!(check(Setting::DecodeMode, 0, &s, max_raise).is_ok());
            assert!(check(Setting::OutputLevel, 0, &s, max_raise).is_ok());
            let muted = settings(true, 40);
            assert!(check(Setting::DecodeMode, 1, &muted, max_raise).is_ok());
            assert!(check(Setting::OutputLevel, 1, &muted, max_raise).is_ok());
        }
    }

    #[test]
    fn other_settings_pass() {
        let s = settings(false, 40);
        for setting in [Setting::Input, Setting::Mute, Setting::Balance] {
            assert!(check(setting, 1, &s, SIX).is_ok());
        }
    }
}
