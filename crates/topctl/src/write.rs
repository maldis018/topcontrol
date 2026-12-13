//! Write subcommands: argument types, safety checks, and dispatch.

use std::time::Duration;

use anyhow::{Result, anyhow};
use clap::{Args, Subcommand, ValueEnum};
use topctl_device::Session;
use topctl_device::guard::{self, Refusal};
use topctl_proto::command::{Setting, dsd_filter_name, pcm_filter_name};
use topctl_proto::frame::to_hex;
use topctl_proto::types::{Balance, DecodeMode, Input, Output, OutputLevel, Polarity};
use topctl_proto::{Settings, Volume};

use crate::output;

/// Largest volume increase allowed in one command without `--allow-jump`.
pub use topctl_device::guard::MAX_JUMP_DB;

/// A write refused by topctl's own safety rules (exit code 4).
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct SafetyRefusal(pub String);

#[derive(Subcommand, Debug, Clone)]
pub enum VolumeAction {
    /// Set an absolute level in dB (0 to -99), e.g. `volume set -20`
    Set {
        #[arg(allow_negative_numbers = true)]
        db: f64,
    },
    /// Louder by DB (default 0.5)
    Up {
        #[arg(default_value_t = 0.5)]
        db: f64,
    },
    /// Quieter by DB (default 0.5)
    Down {
        #[arg(default_value_t = 0.5)]
        db: f64,
    },
    /// Set the raw step (0..=149)
    Raw { raw: u8 },
}

#[derive(ValueEnum, Clone, Copy, Debug)]
pub enum MuteArg {
    On,
    Off,
    Toggle,
}

#[derive(ValueEnum, Clone, Copy, Debug)]
pub enum PowerArg {
    On,
    /// standby
    Off,
    Toggle,
}

#[derive(Subcommand, Debug)]
pub enum FilterKind {
    /// PCM digital filter, raw 0..=5 for F-1 to F-6 (0 = F-1: Sharp Roll-Off)
    Pcm { n: Option<i32> },
    /// DSD filter, raw 0..=1 for F-1: 37kHz and F-2: 65kHz
    Dsd { n: Option<i32> },
}

#[derive(Args, Debug, Clone, Copy)]
pub struct WriteFlags {
    /// allow volume increases over 6 dB, DAC mode or high output level
    /// while unmuted
    #[arg(long, global = true)]
    pub allow_jump: bool,
    /// validate and print the frame instead of sending it
    #[arg(long, global = true)]
    pub dry_run: bool,
}

/// Human label for a raw value of a setting.
pub fn label(setting: Setting, raw: i32) -> String {
    let on_off = |v| if v != 0 { "on" } else { "off" }.to_owned();
    let never = |v: i32, unit: &str| {
        if v == 0 {
            "never".to_owned()
        } else {
            format!("{v} {unit}")
        }
    };
    match setting {
        Setting::Volume => Volume::from_raw(i64::from(raw))
            .map(|v| format!("{v} (raw {raw})"))
            .unwrap_or_else(|_| format!("raw {raw}")),
        Setting::Mute => on_off(raw),
        Setting::Power => if raw != 0 { "on" } else { "standby" }.to_owned(),
        Setting::PeqPreset if raw < 0 => "off".to_owned(),
        Setting::PeqPreset => format!("EQ{}", raw + 1),
        Setting::Input => Input::from_raw(raw).to_string(),
        Setting::Output => Output::from_raw(raw).to_string(),
        Setting::PcmFilter => output::filter_text(raw, pcm_filter_name),
        Setting::DsdFilter => output::filter_text(raw, dsd_filter_name),
        Setting::Brightness => format!("{} of 3", raw + 1),
        Setting::Balance => format!("{:+.1} dB", Balance(raw).db()),
        Setting::Polarity => Polarity::from_raw(raw).to_string(),
        Setting::DecodeMode => DecodeMode::from_raw(raw).to_string(),
        Setting::OutputLevel => OutputLevel::from_raw(raw).to_string(),
        Setting::AutoPowerTimeout => never(raw, "min"),
        Setting::DimScreenTimeout => never(raw, "s"),
    }
}

/// Computes a target value from the current settings.
pub type Compute = Box<dyn Fn(&Settings) -> Result<i32>>;

/// What a write command resolved to.
pub enum Target {
    /// Print the current value.
    Show,
    /// Absolute raw value.
    Value(i32),
    /// Computed from the current settings (toggle, relative volume).
    From(Compute),
}

fn check_safety(setting: Setting, value: i32, s: &Settings, flags: WriteFlags) -> Result<()> {
    if flags.allow_jump {
        return Ok(());
    }
    // The rules are shared with the GUI (topctl_device::guard); only the CLI's
    // wording, with its --allow-jump hint, lives here. The CLI's jump limit
    // is always MAX_JUMP_DB; only the apps let the user change it.
    guard::check(setting, value, s, Some(MAX_JUMP_DB)).map_err(|r| {
        let msg = match r {
            Refusal::VolumeJump { gain_db, limit_db } => format!(
                "refusing to raise volume by {gain_db:.1} dB in one step (limit {limit_db} dB); \
                 pass --allow-jump, or step up in smaller increments"
            ),
            Refusal::DacModeUnmuted => {
                "DAC mode sets a fixed, full-level output; mute first or pass --allow-jump".into()
            }
            Refusal::HighLevelUnmuted => {
                "high output level is louder; mute first or pass --allow-jump".into()
            }
        };
        SafetyRefusal(msg).into()
    })
}

pub fn run(
    s: &Session,
    json: bool,
    timeout: Duration,
    setting: Setting,
    target: Target,
    flags: WriteFlags,
) -> Result<()> {
    let current = s.get_settings(timeout)?;
    let value = match target {
        Target::Show => {
            return output::setting_value(json, setting, setting.current(&current));
        }
        Target::Value(v) => v,
        Target::From(f) => f(&current)?,
    };
    check_safety(setting, value, &current, flags)?;
    if flags.dry_run {
        let (_, req) = s.plan_write(setting, value, timeout)?;
        return output::dry_run(json, setting, value, &to_hex(&req.to_hidraw(false)));
    }
    let outcome = s.write(setting, value, timeout)?;
    output::write_outcome(json, &outcome)
}

/// Relative or absolute volume target, clamped to the valid range.
pub fn volume_target(action: VolumeAction) -> Result<Target> {
    Ok(match action {
        VolumeAction::Raw { raw } => {
            Target::Value(i32::from(Volume::from_raw(i64::from(raw))?.raw()))
        }
        VolumeAction::Set { db } => Target::Value(i32::from(Volume::from_db(db)?.raw())),
        VolumeAction::Up { db } | VolumeAction::Down { db } if !(db.is_finite() && db > 0.0) => {
            return Err(anyhow!("step must be a positive number of dB"));
        }
        VolumeAction::Up { db } => Target::From(Box::new(move |s| {
            let v = Volume::from_db((s.volume.db() + db).min(0.0))?;
            Ok(i32::from(v.raw()))
        })),
        VolumeAction::Down { db } => Target::From(Box::new(move |s| {
            let v = Volume::from_db((s.volume.db() - db).max(-99.0))?;
            Ok(i32::from(v.raw()))
        })),
    })
}

pub fn mute_target(arg: Option<MuteArg>) -> Target {
    match arg {
        None => Target::Show,
        Some(MuteArg::On) => Target::Value(1),
        Some(MuteArg::Off) => Target::Value(0),
        Some(MuteArg::Toggle) => Target::From(Box::new(|s| Ok(i32::from(!s.muted)))),
    }
}

pub fn power_target(arg: Option<PowerArg>) -> Target {
    match arg {
        None => Target::Show,
        Some(PowerArg::On) => Target::Value(1),
        Some(PowerArg::Off) => Target::Value(0),
        Some(PowerArg::Toggle) => Target::From(Box::new(|s| Ok(i32::from(!s.powered)))),
    }
}

/// `off` or a preset number 1..=3 (EQ1 to EQ3), sent as -1 or 0..=2.
pub fn peq_target(arg: Option<&str>) -> Result<Target> {
    Ok(match arg {
        None => Target::Show,
        Some(a) if a.eq_ignore_ascii_case("off") => Target::Value(-1),
        Some(a) => match a.trim_start_matches(['e', 'E', 'q', 'Q']).parse::<i32>() {
            Ok(n @ 1..=3) => Target::Value(n - 1),
            _ => {
                return Err(topctl_proto::types::UnknownName {
                    kind: "PEQ preset",
                    value: a.to_owned(),
                    expected: &["off", "1", "2", "3"],
                }
                .into());
            }
        },
    })
}

/// Parse an enum name (or its raw number) into a target.
pub fn named<T>(value: Option<&str>) -> Result<Target>
where
    T: std::str::FromStr<Err = topctl_proto::types::UnknownName> + RawValue,
{
    match value {
        None => Ok(Target::Show),
        Some(v) => Ok(Target::Value(v.parse::<T>()?.raw_value())),
    }
}

pub trait RawValue {
    fn raw_value(&self) -> i32;
}

macro_rules! raw_value {
    ($($t:ty),*) => { $(impl RawValue for $t { fn raw_value(&self) -> i32 { self.raw() } })* };
}
raw_value!(Input, Output, Polarity, DecodeMode, OutputLevel);

pub fn optional(v: Option<i32>) -> Target {
    v.map_or(Target::Show, Target::Value)
}

pub fn brightness(level: Option<i32>) -> Result<Target> {
    match level {
        None => Ok(Target::Show),
        Some(l @ 1..=3) => Ok(Target::Value(l - 1)),
        Some(l) => Err(anyhow!("brightness level {l} out of range 1..=3")),
    }
}

pub fn balance(db: Option<f64>) -> Result<Target> {
    match db {
        None => Ok(Target::Show),
        Some(db) => Balance::from_db(db)
            .map(|b| Target::Value(b.0))
            .ok_or_else(|| anyhow!("balance {db} dB invalid; use -9.5 to 9.5 in 0.5 dB steps")),
    }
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

    const NO_FLAGS: WriteFlags = WriteFlags {
        allow_jump: false,
        dry_run: false,
    };

    #[test]
    fn peq_and_power_targets() {
        let v = |t: Target| match t {
            Target::Value(v) => Some(v),
            _ => None,
        };
        assert_eq!(v(peq_target(Some("off")).unwrap()), Some(-1));
        assert_eq!(v(peq_target(Some("1")).unwrap()), Some(0));
        assert_eq!(v(peq_target(Some("EQ3")).unwrap()), Some(2));
        for bad in ["0", "4", "-1", "eq", "on"] {
            assert!(peq_target(Some(bad)).is_err(), "{bad}");
        }
        assert!(matches!(peq_target(None).unwrap(), Target::Show));
        assert_eq!(v(power_target(Some(PowerArg::Off))), Some(0));
        assert_eq!(label(Setting::PeqPreset, -1), "off");
        assert_eq!(label(Setting::PeqPreset, 1), "EQ2");
        assert_eq!(label(Setting::Power, 0), "standby");
    }

    #[test]
    fn volume_jump_guard_applies_even_when_muted() {
        for muted in [false, true] {
            let s = settings(muted, 40); // -20 dB
            assert!(check_safety(Setting::Volume, 28, &s, NO_FLAGS).is_ok()); // -14 dB
            assert!(check_safety(Setting::Volume, 26, &s, NO_FLAGS).is_err()); // -13 dB
            assert!(check_safety(Setting::Volume, 100, &s, NO_FLAGS).is_ok()); // quieter
        }
        let s = settings(false, 40);
        let flags = WriteFlags {
            allow_jump: true,
            ..NO_FLAGS
        };
        assert!(check_safety(Setting::Volume, 0, &s, flags).is_ok());
    }

    #[test]
    fn loud_modes_need_mute_or_flag() {
        let s = settings(false, 40);
        assert!(check_safety(Setting::DecodeMode, 1, &s, NO_FLAGS).is_err());
        assert!(check_safety(Setting::OutputLevel, 1, &s, NO_FLAGS).is_err());
        assert!(check_safety(Setting::DecodeMode, 0, &s, NO_FLAGS).is_ok());
        let muted = settings(true, 40);
        assert!(check_safety(Setting::DecodeMode, 1, &muted, NO_FLAGS).is_ok());
        assert!(check_safety(Setting::OutputLevel, 1, &muted, NO_FLAGS).is_ok());
    }
}
