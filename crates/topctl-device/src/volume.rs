//! Volume targets for the apps built on this crate (today the desktop GUI;
//! kept here so other front ends, such as a planned Android app, can share
//! them): the user's floor and ceiling, scale steps, and the shared jump
//! limit. Pure functions, so they are unit tested.
//!
//! Rules (docs/gui-design.md):
//! - The ceiling is a hard limit: no change the app makes ends above it.
//! - Keys, scroll and the slider stop at the floor; mute is for silence.
//! - Going quieter is always allowed, even from above the ceiling.
//! - No raise is larger than [`MAX_JUMP_DB`] in one write.

use crate::guard::MAX_JUMP_DB;
use topctl_proto::Volume;

const EPS: f64 = 1e-9;

/// The user's volume floor and ceiling, in dB. Serialized into the apps'
/// config files, so the field names are a file format; the defaults are what
/// an app uses when no limits have been saved.
///
/// The fields are public, so any value can arrive here (reversed, NaN). The
/// functions in this module treat such values as the nearest sane limits
/// instead of panicking: NaN becomes the default, both markers are held to
/// the DAC's -99 to 0 dB range, and a floor above the ceiling drops to it.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Limits {
    /// Quietest level the app's keys, scroll and slider go to.
    pub floor_db: f64,
    /// Hard ceiling for raises: nothing the app does ends above it. Going
    /// quieter is still allowed from a level above it.
    pub ceiling_db: f64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            floor_db: -60.0,
            ceiling_db: -20.0,
        }
    }
}

impl Limits {
    /// Snap both markers onto the DAC's scale and keep them in order, at
    /// least 1 dB apart.
    pub fn normalized(self) -> Self {
        let defaults = Self::default();
        let or_default = |db: f64, d: f64| if db.is_nan() { d } else { db };
        let this = Self {
            floor_db: or_default(self.floor_db, defaults.floor_db),
            ceiling_db: or_default(self.ceiling_db, defaults.ceiling_db),
        };
        let snap = |db: f64| vol(db).db();
        let mut ceiling = snap(this.ceiling_db.clamp(-98.0, 0.0));
        let mut floor = snap(this.floor_db.clamp(-99.0, -1.0));
        if floor > ceiling - 1.0 {
            floor = snap((ceiling - 1.0).max(-99.0));
            if floor > ceiling - 1.0 {
                ceiling = snap(floor + 1.0);
            }
        }
        Self {
            floor_db: floor,
            ceiling_db: ceiling,
        }
    }

    /// First-run limits: the ceiling at the level the DAC is at now (so the
    /// app never makes it louder than where the user left it), the floor
    /// 40 dB lower or at -60 dB, whichever is lower.
    pub fn first_run(current: Volume) -> Self {
        let c = current.db().min(-1.0);
        Self {
            floor_db: (c - 40.0).min(-60.0),
            ceiling_db: c,
        }
        .normalized()
    }

    /// Whether `v` is above the ceiling or below the floor.
    pub fn outside(&self, v: Volume) -> bool {
        let lim = self.sane();
        v.db() > lim.ceiling_db + EPS || v.db() < lim.floor_db - EPS
    }

    /// The limits the rules below act on: unlike [`Limits::normalized`] this
    /// keeps values as given (no snapping, no minimum gap) and only repairs
    /// what would panic or switch a limit off (NaN, out of range, reversed).
    fn sane(self) -> Self {
        let defaults = Self::default();
        let hold = |db: f64, d: f64| if db.is_nan() { d } else { db.clamp(-99.0, 0.0) };
        let ceiling = hold(self.ceiling_db, defaults.ceiling_db);
        let floor = hold(self.floor_db, defaults.floor_db).min(ceiling);
        Self {
            floor_db: floor,
            ceiling_db: ceiling,
        }
    }
}

/// What to do for a volume request.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Plan {
    /// Write this raw value. `limited` says the request was cut short (by
    /// the ceiling, the floor or the jump limit).
    Write { raw: u8, limited: Option<Limit> },
    /// Nothing to do: already at the limit or the same value.
    Stay(Option<Limit>),
}

/// Which limit cut a request short.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    /// The user's ceiling.
    Ceiling,
    /// The user's floor.
    Floor,
    /// The largest single raise the guard allows ([`MAX_JUMP_DB`]).
    Jump,
}

fn vol(db: f64) -> Volume {
    Volume::from_db(db.clamp(-99.0, 0.0)).expect("clamped")
}

fn raw_vol(raw: i64) -> Volume {
    Volume::from_raw(raw.clamp(0, i64::from(Volume::MAX_RAW))).expect("clamped")
}

/// Loudest step at or below `db`.
fn loudest_at_or_below(db: f64) -> Volume {
    let mut v = vol(db);
    while v.db() > db + EPS && v.raw() < Volume::MAX_RAW {
        v = raw_vol(i64::from(v.raw()) + 1);
    }
    v
}

/// Quietest step at or above `db`.
fn quietest_at_or_above(db: f64) -> Volume {
    let mut v = vol(db);
    while v.db() < db - EPS && v.raw() > 0 {
        v = raw_vol(i64::from(v.raw()) - 1);
    }
    v
}

/// Apply the ceiling and the jump limit to a raise from `cur` to `new`.
fn cap_raise(cur: Volume, new: Volume, lim: Limits) -> Plan {
    let mut new = new;
    let mut limited = None;
    if new.db() > lim.ceiling_db + EPS {
        new = loudest_at_or_below(lim.ceiling_db);
        limited = Some(Limit::Ceiling);
    }
    if new.db() - cur.db() > MAX_JUMP_DB + EPS {
        new = loudest_at_or_below(cur.db() + MAX_JUMP_DB);
        limited = Some(Limit::Jump);
    }
    if new.db() <= cur.db() + EPS {
        return Plan::Stay(limited);
    }
    Plan::Write {
        raw: new.raw(),
        limited,
    }
}

/// Relative change by scale steps (positive is louder). Above -50 dB a
/// step is 0.5 dB, below it 1 dB, as on the DAC's own scale.
pub fn step(cur: Volume, steps: i32, lim: Limits) -> Plan {
    let lim = lim.sane();
    if steps == 0 {
        return Plan::Stay(None);
    }
    let new = raw_vol(i64::from(cur.raw()) - i64::from(steps));
    if steps > 0 {
        return cap_raise(cur, new, lim);
    }
    // Quieter: stop at the floor.
    if cur.db() <= lim.floor_db + EPS {
        return Plan::Stay(Some(Limit::Floor));
    }
    if new.db() < lim.floor_db - EPS {
        return Plan::Write {
            raw: quietest_at_or_above(lim.floor_db).raw(),
            limited: Some(Limit::Floor),
        };
    }
    Plan::Write {
        raw: new.raw(),
        limited: None,
    }
}

/// Absolute target from the slider, which spans floor to ceiling.
pub fn absolute(cur: Volume, db: f64, lim: Limits) -> Plan {
    let lim = lim.sane();
    if !db.is_finite() {
        return Plan::Stay(None);
    }
    let target = vol(db.clamp(lim.floor_db, lim.ceiling_db));
    if target.raw() == cur.raw() {
        return Plan::Stay(None);
    }
    if target.db() > cur.db() {
        cap_raise(cur, target, lim)
    } else {
        Plan::Write {
            raw: target.raw(),
            limited: None,
        }
    }
}

/// Raw value at least `db` quieter than `cur`, or `None` if the DAC can't
/// go that low.
pub fn lowered_by(cur: Volume, db: f64) -> Option<Volume> {
    let goal = cur.db() - db;
    if goal < -99.0 - EPS {
        return None;
    }
    let v = loudest_at_or_below(goal);
    (v.db() <= goal + EPS).then_some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(db: f64) -> Volume {
        Volume::from_db(db).unwrap()
    }

    fn lim(floor: f64, ceiling: f64) -> Limits {
        Limits {
            floor_db: floor,
            ceiling_db: ceiling,
        }
    }

    fn written(p: Plan) -> Option<f64> {
        match p {
            Plan::Write { raw, .. } => Some(raw_vol(i64::from(raw)).db()),
            Plan::Stay(_) => None,
        }
    }

    #[test]
    fn steps_follow_the_scale() {
        let l = lim(-99.0, 0.0);
        assert_eq!(written(step(v(-20.0), 1, l)), Some(-19.5));
        assert_eq!(written(step(v(-20.0), -2, l)), Some(-21.0));
        assert_eq!(written(step(v(-50.0), -1, l)), Some(-51.0));
        assert_eq!(written(step(v(-51.0), 1, l)), Some(-50.0));
        assert_eq!(written(step(v(0.0), 1, l)), None);
    }

    #[test]
    fn ceiling_is_hard() {
        let l = lim(-60.0, -20.0);
        assert_eq!(written(step(v(-21.0), 1, l)), Some(-20.5));
        assert_eq!(
            step(v(-20.0), 1, l),
            Plan::Stay(Some(Limit::Ceiling)),
            "at the ceiling"
        );
        assert_eq!(
            step(v(-20.5), 4, l),
            Plan::Write {
                raw: v(-20.0).raw(),
                limited: Some(Limit::Ceiling)
            }
        );
        // Above the ceiling (set by the remote): up does nothing, down still works.
        assert_eq!(written(step(v(-10.0), 1, l)), None);
        assert_eq!(written(step(v(-10.0), -1, l)), Some(-10.5));
        assert_eq!(written(absolute(v(-30.0), 0.0, l)), Some(-24.0));
    }

    #[test]
    fn ceiling_between_steps_rounds_down() {
        // Below -50 dB steps are 1 dB: a -55.5 ceiling allows -56 at most.
        let l = lim(-90.0, -55.5);
        assert_eq!(written(step(v(-60.0), 10, l)), Some(-56.0));
    }

    #[test]
    fn floor_stops_keys_and_scroll() {
        let l = lim(-60.0, -20.0);
        assert_eq!(step(v(-60.0), -1, l), Plan::Stay(Some(Limit::Floor)));
        assert_eq!(written(step(v(-59.0), -3, l)), Some(-60.0));
        // Below the floor (set by the remote): down does nothing, up works.
        assert_eq!(written(step(v(-70.0), -1, l)), None);
        assert_eq!(written(step(v(-70.0), 1, l)), Some(-69.0));
    }

    #[test]
    fn jumps_are_capped() {
        let l = lim(-99.0, 0.0);
        assert_eq!(
            absolute(v(-40.0), -10.0, l),
            Plan::Write {
                raw: v(-34.0).raw(),
                limited: Some(Limit::Jump)
            }
        );
        assert_eq!(written(step(v(-40.0), 40, l)), Some(-34.0));
        // Below -50 dB, where steps are 1 dB.
        assert_eq!(written(step(v(-80.0), 20, l)), Some(-74.0));
        // Quieter is never capped.
        assert_eq!(written(absolute(v(-10.0), -60.0, l)), Some(-60.0));
    }

    #[test]
    fn slider_clamps_to_markers() {
        let l = lim(-60.0, -20.0);
        assert_eq!(written(absolute(v(-30.0), -80.0, l)), Some(-60.0));
        assert_eq!(written(absolute(v(-30.0), -27.3, l)), Some(-27.5));
        assert_eq!(written(absolute(v(-30.0), -30.1, l)), None);
    }

    #[test]
    fn limits_normalize() {
        let l = lim(-20.0, -20.2).normalized();
        assert!(l.ceiling_db - l.floor_db >= 1.0);
        let l = lim(-62.4, -7.3).normalized();
        assert_eq!((l.floor_db, l.ceiling_db), (-62.0, -7.5));
        let f = Limits::first_run(v(-7.5));
        assert_eq!((f.floor_db, f.ceiling_db), (-60.0, -7.5));
        let f = Limits::first_run(v(0.0));
        assert_eq!(f.ceiling_db, -1.0);
    }

    #[test]
    fn unsound_limits_do_not_panic_or_switch_a_limit_off() {
        // Reversed: the ceiling wins, so nothing ends above -40 dB.
        let rev = lim(-20.0, -40.0);
        assert_eq!(written(absolute(v(-45.0), -10.0, rev)), Some(-40.0));
        assert_eq!(written(step(v(-42.0), 10, rev)), Some(-40.0));
        // NaN markers act as the defaults (-60 floor, -20 ceiling).
        let nan = lim(f64::NAN, f64::NAN);
        assert_eq!(written(absolute(v(-22.0), 0.0, nan)), Some(-20.0));
        assert_eq!(written(step(v(-30.0), -200, nan)), Some(-60.0));
        assert!(nan.outside(v(-10.0)));
        // Past the DAC's range, or infinite: held to it.
        let wide = lim(f64::NEG_INFINITY, f64::INFINITY);
        assert_eq!(written(absolute(v(-22.0), 0.0, wide)), Some(-16.0));
        assert!(
            !lim(-200.0, -150.0).outside(v(-99.0)),
            "-99 dB is the lowest step"
        );
        // `normalized` also copes with NaN.
        let n = nan.normalized();
        assert_eq!((n.floor_db, n.ceiling_db), (-60.0, -20.0));
    }

    #[test]
    fn lowering() {
        assert_eq!(lowered_by(v(-7.5), 27.36).map(|v| v.db()), Some(-35.0));
        assert_eq!(lowered_by(v(-40.0), 20.0).map(|v| v.db()), Some(-60.0));
        assert_eq!(lowered_by(v(-80.0), 27.0), None);
    }
}
