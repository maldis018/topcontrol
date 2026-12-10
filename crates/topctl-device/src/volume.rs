//! Volume targets for the apps built on this crate (today the desktop GUI;
//! kept here so other front ends, such as a planned Android app, can share
//! them): the user's floor and ceiling, their jump limit, and scale steps.
//! Pure functions, so they are unit tested.
//!
//! Rules (docs/gui-design.md):
//! - The ceiling is a hard limit: no change the app makes ends above it.
//! - Keys, scroll and the slider stop at the floor; mute is for silence.
//! - Going quieter is always allowed, even from above the ceiling.
//! - While the jump limit is on (the default), no raise is larger than the
//!   user's number ([`MAX_JUMP_DB`] unless they change it) in one write.
//!   Turned off, one write can go straight to the ceiling.

use crate::guard::MAX_JUMP_DB;
use topctl_proto::Volume;

const EPS: f64 = 1e-9;

/// Smallest jump limit a user can set. Below -50 dB the DAC's scale steps
/// are 1 dB, so a smaller limit would leave no raise possible down there.
pub const JUMP_MIN_DB: f64 = 1.0;
/// Largest jump limit a user can set.
pub const JUMP_MAX_DB: f64 = 30.0;

fn on() -> bool {
    true
}

fn default_jump() -> f64 {
    MAX_JUMP_DB
}

/// The user's volume floor and ceiling, in dB, and their jump limit.
/// Serialized into the apps' config files, so the field names are a file
/// format; the defaults are what an app uses when no limits have been saved.
/// Files saved before the jump limit existed load with it on at
/// [`MAX_JUMP_DB`].
///
/// The fields are public, so any value can arrive here (reversed, NaN). The
/// functions in this module treat such values as the nearest sane limits
/// instead of panicking: NaN becomes the default, both markers are held to
/// the DAC's -99 to 0 dB range, a floor above the ceiling drops to it, and
/// a jump limit is held to at least [`JUMP_MIN_DB`] (never switched off).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Limits {
    /// Quietest level the app's keys, scroll and slider go to.
    pub floor_db: f64,
    /// Hard ceiling for raises: nothing the app does ends above it. Going
    /// quieter is still allowed from a level above it.
    pub ceiling_db: f64,
    /// Cap each raise at [`Limits::max_jump_db`]. Off lets one write go
    /// straight to the ceiling.
    #[serde(default = "on")]
    pub jump_limit: bool,
    /// Largest raise in one write while [`Limits::jump_limit`] is on. Kept
    /// while it is off, so turning it back on restores the user's number.
    #[serde(default = "default_jump")]
    pub max_jump_db: f64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            floor_db: -60.0,
            ceiling_db: -20.0,
            jump_limit: true,
            max_jump_db: MAX_JUMP_DB,
        }
    }
}

impl Limits {
    /// Snap both markers onto the DAC's scale and keep them in order, at
    /// least 1 dB apart, and snap the jump limit to 0.5 dB within
    /// [`JUMP_MIN_DB`] to [`JUMP_MAX_DB`].
    pub fn normalized(self) -> Self {
        let defaults = Self::default();
        let or_default = |db: f64, d: f64| if db.is_nan() { d } else { db };
        let this = Self {
            floor_db: or_default(self.floor_db, defaults.floor_db),
            ceiling_db: or_default(self.ceiling_db, defaults.ceiling_db),
            ..self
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
        let jump = or_default(self.max_jump_db, defaults.max_jump_db);
        Self {
            floor_db: floor,
            ceiling_db: ceiling,
            jump_limit: self.jump_limit,
            max_jump_db: ((jump * 2.0).round() / 2.0).clamp(JUMP_MIN_DB, JUMP_MAX_DB),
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
            ..Self::default()
        }
        .normalized()
    }

    /// The largest raise allowed in one write: `None` when the user turned
    /// the jump limit off. This is what [`crate::guard::check`] takes, so
    /// the guard and the plans here agree.
    pub fn max_raise(&self) -> Option<f64> {
        let lim = self.sane();
        lim.jump_limit.then_some(lim.max_jump_db)
    }

    /// Whether `v` is above the ceiling or below the floor.
    pub fn outside(&self, v: Volume) -> bool {
        let lim = self.sane();
        v.db() > lim.ceiling_db + EPS || v.db() < lim.floor_db - EPS
    }

    /// The limits the rules below act on: unlike [`Limits::normalized`] this
    /// keeps values as given (no snapping, no minimum gap) and only repairs
    /// what would panic or switch a limit off (NaN, out of range, reversed,
    /// a jump limit too small to allow any raise).
    fn sane(self) -> Self {
        let defaults = Self::default();
        let hold = |db: f64, d: f64| if db.is_nan() { d } else { db.clamp(-99.0, 0.0) };
        let ceiling = hold(self.ceiling_db, defaults.ceiling_db);
        let floor = hold(self.floor_db, defaults.floor_db).min(ceiling);
        let jump = if self.max_jump_db.is_nan() {
            defaults.max_jump_db
        } else {
            self.max_jump_db.clamp(JUMP_MIN_DB, 99.0)
        };
        Self {
            floor_db: floor,
            ceiling_db: ceiling,
            jump_limit: self.jump_limit,
            max_jump_db: jump,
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
    /// The user's jump limit ([`Limits::max_jump_db`]).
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

/// Apply the ceiling and the jump limit (if on) to a raise from `cur` to
/// `new`.
fn cap_raise(cur: Volume, new: Volume, lim: Limits) -> Plan {
    let mut new = new;
    let mut limited = None;
    if new.db() > lim.ceiling_db + EPS {
        new = loudest_at_or_below(lim.ceiling_db);
        limited = Some(Limit::Ceiling);
    }
    if let Some(max) = lim.max_raise()
        && new.db() - cur.db() > max + EPS
    {
        new = loudest_at_or_below(cur.db() + max);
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
            ..Limits::default()
        }
    }

    fn jump(floor: f64, ceiling: f64, max: Option<f64>) -> Limits {
        Limits {
            jump_limit: max.is_some(),
            max_jump_db: max.unwrap_or(MAX_JUMP_DB),
            ..lim(floor, ceiling)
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
    fn jump_limit_follows_the_users_number() {
        for max in [3.0, 12.0] {
            let l = jump(-99.0, 0.0, Some(max));
            assert_eq!(
                absolute(v(-40.0), 0.0, l),
                Plan::Write {
                    raw: v(-40.0 + max).raw(),
                    limited: Some(Limit::Jump)
                }
            );
            assert_eq!(written(step(v(-40.0), 100, l)), Some(-40.0 + max));
            // Exactly the limit is not cut.
            assert_eq!(
                absolute(v(-40.0), -40.0 + max, l),
                Plan::Write {
                    raw: v(-40.0 + max).raw(),
                    limited: None
                }
            );
        }
    }

    #[test]
    fn smallest_jump_limit_still_raises_below_minus_50() {
        // Steps are 1 dB down here; a 1 dB limit must still allow one.
        let l = jump(-99.0, 0.0, Some(JUMP_MIN_DB));
        assert_eq!(written(step(v(-60.0), 1, l)), Some(-59.0));
        assert_eq!(written(step(v(-60.0), 5, l)), Some(-59.0));
        assert_eq!(written(step(v(-20.0), 5, l)), Some(-19.0));
        // A saved value below the minimum is held to it, not to "no raise".
        let tiny = jump(-99.0, 0.0, Some(0.3));
        assert_eq!(written(step(v(-60.0), 1, tiny)), Some(-59.0));
    }

    #[test]
    fn jump_limit_off_goes_straight_to_the_ceiling() {
        let l = jump(-60.0, -20.0, None);
        assert_eq!(l.max_raise(), None);
        assert_eq!(
            absolute(v(-60.0), -20.0, l),
            Plan::Write {
                raw: v(-20.0).raw(),
                limited: None
            }
        );
        // The ceiling still holds (the slider's target is clamped to it).
        assert_eq!(written(absolute(v(-60.0), 0.0, l)), Some(-20.0));
        assert_eq!(
            step(v(-50.0), 200, l),
            Plan::Write {
                raw: v(-20.0).raw(),
                limited: Some(Limit::Ceiling)
            }
        );
    }

    #[test]
    fn odd_jump_values_never_panic_or_switch_the_limit_off() {
        for bad in [
            f64::NAN,
            0.0,
            0.3,
            -5.0,
            200.0,
            f64::INFINITY,
            f64::NEG_INFINITY,
        ] {
            let l = jump(-99.0, 0.0, Some(bad));
            let max = l.max_raise().expect("still on");
            assert!((JUMP_MIN_DB..=99.0).contains(&max), "{bad} -> {max}");
            let _ = absolute(v(-99.0), 0.0, l);
            let _ = step(v(-99.0), 300, l);
            let n = l.normalized();
            assert!(n.jump_limit);
            assert!(
                (JUMP_MIN_DB..=JUMP_MAX_DB).contains(&n.max_jump_db),
                "{bad}"
            );
        }
        assert_eq!(
            jump(-99.0, 0.0, Some(f64::NAN)).max_raise(),
            Some(MAX_JUMP_DB)
        );
    }

    #[test]
    fn jump_limit_normalizes() {
        let n = |max| jump(-60.0, -20.0, Some(max)).normalized().max_jump_db;
        assert_eq!(n(4.3), 4.5);
        assert_eq!(n(4.2), 4.0);
        assert_eq!(n(45.0), JUMP_MAX_DB);
        assert_eq!(n(0.0), JUMP_MIN_DB);
        // The number is kept while the limit is off.
        let off = Limits {
            jump_limit: false,
            max_jump_db: 3.0,
            ..lim(-60.0, -20.0)
        }
        .normalized();
        assert_eq!((off.jump_limit, off.max_jump_db), (false, 3.0));
        let first = Limits::first_run(v(-30.0));
        assert_eq!((first.jump_limit, first.max_jump_db), (true, MAX_JUMP_DB));
        assert_eq!(Limits::default().max_raise(), Some(MAX_JUMP_DB));
    }

    /// Every write the planner makes passes the guard with the same
    /// limits, so the apps never plan a write the guard then refuses.
    #[test]
    fn plans_always_pass_the_guard() {
        use crate::guard;
        use topctl_proto::Settings;
        use topctl_proto::command::Setting;
        let settings = |cur: Volume| {
            let mut words = [0u32; 49];
            words[9] = u32::from(cur.raw());
            Settings::from_words(&words).unwrap()
        };
        let maxes = [
            None,
            Some(1.0),
            Some(3.0),
            Some(6.0),
            Some(12.5),
            Some(30.0),
        ];
        for max in maxes {
            for (floor, ceiling) in [(-99.0, 0.0), (-60.0, -20.0), (-80.0, -55.5)] {
                let l = jump(floor, ceiling, max);
                for raw in (0..=Volume::MAX_RAW).step_by(7) {
                    let cur = raw_vol(i64::from(raw));
                    let s = settings(cur);
                    let mut plans = vec![absolute(cur, 0.0, l), absolute(cur, ceiling, l)];
                    plans.extend([1, 2, 10, 60, 200].map(|n| step(cur, n, l)));
                    for p in plans {
                        if let Plan::Write { raw, .. } = p {
                            assert!(
                                guard::check(Setting::Volume, i32::from(raw), &s, l.max_raise())
                                    .is_ok(),
                                "{max:?} {floor}..{ceiling} from {cur}: {p:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn lowering() {
        assert_eq!(lowered_by(v(-7.5), 27.36).map(|v| v.db()), Some(-35.0));
        assert_eq!(lowered_by(v(-40.0), 20.0).map(|v| v.db()), Some(-60.0));
        assert_eq!(lowered_by(v(-80.0), 27.0), None);
    }
}
