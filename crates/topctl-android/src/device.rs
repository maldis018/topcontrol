//! The `Device` object: one session over the callback transport, typed
//! operations, and the event thread.
//!
//! Locks: `phase` is only held for short state changes, never across I/O
//! or a foreign call. `ops` serializes operations (connect, reads, writes),
//! as the desktop app's single device thread does, so every write is
//! planned and guarded on a snapshot no other write of ours can make stale.
//! Neither is held while the listener runs, so the listener may call back
//! into the `Device` (even `shutdown`).

use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::thread;
use std::time::Duration;

use topctl_device::guard;
use topctl_device::transport::{ReportFeeder, callback_transport};
use topctl_device::volume::{self, Limit, Limits, Plan};
use topctl_device::{Incoming, Session, SessionConfig, SessionError};
use topctl_proto::command::Setting;
use topctl_proto::frame::FRAME_LEN;
use topctl_proto::types::OutputLevel as ProtoOutputLevel;
use topctl_proto::{Event, Settings, Volume};
use tracing::{debug, warn};

use crate::error::{DeviceError, reason};
use crate::types::{
    DecodeMode, DeviceEvent, DeviceState, Input, Output, OutputLevel, PeqPreset, Polarity,
    SettingChange, SettingKind, SettingOutcome, VolumeLimits, VolumeOutcome, apply_change,
};

/// Kotlin side of the write pipe.
#[uniffi::export(with_foreign)]
pub trait ReportSink: Send + Sync {
    /// Send `frame` (exactly 16 bytes) as one interrupt OUT transfer to
    /// endpoint 0x02. Return false if the transfer failed. Don't call back
    /// into the `Device` from here.
    fn send(&self, frame: Vec<u8>) -> bool;
}

/// Receives the `Device`'s events, on a Rust thread (never the Android
/// main thread), one at a time and in order. Don't throw from `onEvent`:
/// an exception is caught and that event is lost (even `Disconnected`, after
/// which every call fails with `DeviceException.Disconnected`), though the
/// session carries on.
#[uniffi::export(with_foreign)]
pub trait DeviceListener: Send + Sync {
    fn on_event(&self, event: DeviceEvent);
}

/// What the desktop app shows when it won't send a DSD filter change.
const DSD_LOCKED: &str =
    "high output level fixes the DSD filter to F-1; switch to low to choose a filter";

/// How long the session waits and how often the event thread checks it.
/// Only tests change these (through [`Device::with_timings`]); the app gets
/// the desktop app's values.
#[doc(hidden)]
#[derive(Debug, Clone)]
pub struct Timings {
    pub heartbeat_interval: Duration,
    pub handshake_gap: Duration,
    pub settle: Duration,
    pub handshake_timeout: Duration,
    /// Each snapshot read and confirmed write.
    pub op_timeout: Duration,
    /// How often the event thread checks for a heartbeat failure.
    pub health_poll: Duration,
}

impl Default for Timings {
    fn default() -> Self {
        let c = SessionConfig::default();
        Self {
            heartbeat_interval: c.heartbeat_interval,
            handshake_gap: c.handshake_gap,
            settle: c.settle,
            handshake_timeout: c.handshake_timeout,
            op_timeout: Duration::from_secs(3),
            health_poll: Duration::from_millis(500),
        }
    }
}

impl Timings {
    fn session_config(&self) -> SessionConfig {
        SessionConfig {
            heartbeat_interval: self.heartbeat_interval,
            handshake_gap: self.handshake_gap,
            settle: self.settle,
            handshake_timeout: self.handshake_timeout,
            ..SessionConfig::default()
        }
    }
}

type Subscribed = Result<(Session, Receiver<Incoming>), SessionError>;
/// Opens the session on the transport made in `Device::new` (it owns the
/// reader and writer). Used once.
type Opener = Box<dyn FnOnce(SessionConfig) -> Subscribed + Send>;

enum Phase {
    Fresh(Opener),
    Connecting,
    Live(Arc<Session>),
    Ended(String),
}

struct Core {
    phase: Mutex<Phase>,
    ops: Mutex<()>,
    feeder: ReportFeeder,
    listener: Arc<dyn DeviceListener>,
    timings: Timings,
}

/// Lock, ignoring poisoning: every value behind these locks stays valid if
/// a holder panics.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One TOPPING E50 II session. Single use: one `connect`, then `shutdown`
/// or a disconnect ends it; make a new `Device` to reconnect.
#[derive(uniffi::Object)]
pub struct Device {
    core: Arc<Core>,
}

#[uniffi::export]
impl Device {
    /// Make the transport. Nothing is sent until `connect`.
    #[uniffi::constructor]
    pub fn new(sink: Arc<dyn ReportSink>, listener: Arc<dyn DeviceListener>) -> Arc<Self> {
        Self::with_timings(sink, listener, Timings::default())
    }

    /// Pass one interrupt IN report from endpoint 0x83. Returns false once
    /// the session is gone.
    pub fn push_report(&self, bytes: Vec<u8>) -> bool {
        self.core.feeder.push(&bytes)
    }

    /// Handshake, start the heartbeat and read the settings. Blocks, so
    /// call it off the main thread, with reports already flowing through
    /// `pushReport`. On failure the `Device` is over.
    pub fn connect(&self) -> Result<DeviceState, DeviceError> {
        self.core.connect()
    }

    /// A fresh full settings read.
    pub fn refresh(&self) -> Result<DeviceState, DeviceError> {
        self.core
            .with_session(|s, t| Ok(DeviceState::from(&s.get_settings(t)?)))
    }

    /// Move the volume by `steps` scale steps (positive is louder; 0.5 dB
    /// each above -50 dB, 1 dB below), within `limits` and, while its jump
    /// limit is on, at most `limits.maxJumpDb` up in one write.
    pub fn volume_step(
        &self,
        steps: i32,
        limits: VolumeLimits,
    ) -> Result<VolumeOutcome, DeviceError> {
        let limits = Limits::from(limits);
        self.core
            .volume(|cur| volume::step(cur, steps, limits), None, limits)
    }

    /// Go to `db`, held within `limits` and, while its jump limit is on, at
    /// most `limits.maxJumpDb` up in one write. `limited` says which limit
    /// held the request: the jump limit if it cut the write, else the
    /// ceiling or floor `db` was beyond.
    pub fn set_volume_db(
        &self,
        db: f64,
        limits: VolumeLimits,
    ) -> Result<VolumeOutcome, DeviceError> {
        let limits = Limits::from(limits);
        let cut = absolute_cut(db, limits);
        self.core
            .volume(|cur| volume::absolute(cur, db, limits), cut, limits)
    }

    /// Lower the volume by at least `db` (which must be positive), keeping
    /// mute as it was. Not held by the floor.
    pub fn lower_volume_by(&self, db: f64) -> Result<VolumeOutcome, DeviceError> {
        self.core.lower_by(db)
    }

    pub fn set_muted(&self, muted: bool) -> Result<SettingOutcome, DeviceError> {
        self.core.write_setting(Setting::Mute, i32::from(muted))
    }

    /// `on = false` puts the DAC in standby.
    pub fn set_power(&self, on: bool) -> Result<SettingOutcome, DeviceError> {
        self.core.write_setting(Setting::Power, i32::from(on))
    }

    pub fn set_input(&self, input: Input) -> Result<SettingOutcome, DeviceError> {
        self.core.write_setting(Setting::Input, input.raw())
    }

    pub fn set_output(&self, output: Output) -> Result<SettingOutcome, DeviceError> {
        self.core.write_setting(Setting::Output, output.raw())
    }

    pub fn set_peq_preset(&self, preset: PeqPreset) -> Result<SettingOutcome, DeviceError> {
        self.core.write_setting(Setting::PeqPreset, preset.value())
    }

    /// DAC mode (fixed, full-level output) is refused unless muted.
    pub fn set_decode_mode(&self, mode: DecodeMode) -> Result<SettingOutcome, DeviceError> {
        self.core.write_setting(Setting::DecodeMode, mode.raw())
    }

    /// The high level is refused unless muted.
    pub fn set_output_level(&self, level: OutputLevel) -> Result<SettingOutcome, DeviceError> {
        self.core.write_setting(Setting::OutputLevel, level.raw())
    }

    pub fn set_polarity(&self, polarity: Polarity) -> Result<SettingOutcome, DeviceError> {
        self.core.write_setting(Setting::Polarity, polarity.raw())
    }

    /// One of the remaining number-valued settings (see `SettingKind`).
    pub fn set_setting(
        &self,
        kind: SettingKind,
        value: i32,
    ) -> Result<SettingOutcome, DeviceError> {
        self.core.write_setting(kind.setting(), value)
    }

    /// Stop the heartbeat and reader and end the session. Idempotent. Waits
    /// for a running operation, which fails quickly once the reader stops.
    /// The listener gets `Disconnected` if `connect` had succeeded.
    pub fn shutdown(&self) {
        self.core.shutdown();
    }
}

impl Device {
    /// [`Device::new`] with other timings, for tests. Not exported to
    /// Kotlin.
    #[doc(hidden)]
    pub fn with_timings(
        sink: Arc<dyn ReportSink>,
        listener: Arc<dyn DeviceListener>,
        timings: Timings,
    ) -> Arc<Self> {
        // The foreign sink lives only in this closure, which only the
        // callback transport's writer calls, after `check_outgoing`.
        let to_usb = move |frame: &[u8; FRAME_LEN]| {
            // A throwing Kotlin sink panics here (UniFFI's handling of an
            // unexpected callback exception). Unwinding through the
            // session would poison its writer lock and could kill the
            // heartbeat without marking the session dead.
            match catch_unwind(AssertUnwindSafe(|| sink.send(frame.to_vec()))) {
                Ok(true) => Ok(()),
                Ok(false) => Err(io::Error::other("interrupt OUT transfer failed")),
                Err(_) => Err(io::Error::other("report sink threw")),
            }
        };
        let (reader, writer, feeder) = callback_transport(Box::new(to_usb));
        let opener: Opener = Box::new(move |config| {
            Session::open_subscribed(Box::new(reader), Box::new(writer), config)
        });
        Arc::new(Self {
            core: Arc::new(Core {
                phase: Mutex::new(Phase::Fresh(opener)),
                ops: Mutex::new(()),
                feeder,
                listener,
                timings,
            }),
        })
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        self.core.shutdown();
    }
}

impl Core {
    fn connect(self: &Arc<Self>) -> Result<DeviceState, DeviceError> {
        let _op = lock(&self.ops);
        let opener = {
            let mut phase = lock(&self.phase);
            match std::mem::replace(&mut *phase, Phase::Connecting) {
                Phase::Fresh(opener) => opener,
                other => {
                    let err = match &other {
                        Phase::Ended(reason) => DeviceError::Disconnected {
                            reason: reason.clone(),
                        },
                        _ => DeviceError::AlreadyConnected,
                    };
                    *phase = other;
                    return Err(err);
                }
            }
        };
        let t = self.timings.op_timeout;
        let opened = opener(self.timings.session_config()).and_then(|(session, rx)| {
            let first = session.get_settings(t)?;
            Ok((session, rx, first))
        });
        let (session, rx, first) = match opened {
            Ok(v) => v,
            Err(e) => {
                let err = DeviceError::from(e);
                return Err(self.end_connect(err));
            }
        };
        let session = Arc::new(session);
        {
            let mut phase = lock(&self.phase);
            if let Phase::Ended(reason) = &*phase {
                // `shutdown` ran while connecting.
                let reason = reason.clone();
                drop(phase);
                drop(session);
                return Err(DeviceError::Disconnected { reason });
            }
            *phase = Phase::Live(session.clone());
        }
        let state = DeviceState::from(&first);
        let core = self.clone();
        let weak = Arc::downgrade(&session);
        drop(session);
        let spawned = thread::Builder::new()
            .name("topctl-events".into())
            .spawn(move || core.events(weak, rx, first));
        if let Err(e) = spawned {
            let err = DeviceError::Failed {
                reason: format!("couldn't start the event thread: {e}"),
            };
            return Err(self.end_connect(err));
        }
        Ok(state)
    }

    /// A failed connect ends the `Device`. Returns the error to report: the
    /// `shutdown` reason if one ran meanwhile.
    fn end_connect(&self, err: DeviceError) -> DeviceError {
        let taken = {
            let mut phase = lock(&self.phase);
            match &*phase {
                Phase::Ended(reason) => {
                    return DeviceError::Disconnected {
                        reason: reason.clone(),
                    };
                }
                _ => std::mem::replace(&mut *phase, Phase::Ended(err.to_string())),
            }
        };
        drop(taken);
        err
    }

    /// Run one operation on the live session, serialized with the others.
    fn with_session<T>(
        &self,
        op: impl FnOnce(&Session, Duration) -> Result<T, DeviceError>,
    ) -> Result<T, DeviceError> {
        let _op = lock(&self.ops);
        let session = match &*lock(&self.phase) {
            Phase::Live(s) => s.clone(),
            Phase::Fresh(_) | Phase::Connecting => return Err(DeviceError::NotConnected),
            Phase::Ended(reason) => {
                return Err(DeviceError::Disconnected {
                    reason: reason.clone(),
                });
            }
        };
        op(&session, self.timings.op_timeout)
    }

    /// Plan a volume write on a fresh snapshot and send it through the
    /// guard with that same snapshot and the jump limit of the `limits` it
    /// was planned with, so the two agree. `cut` is a limit the request was
    /// already held by before planning; a limit the planner reports (a jump
    /// cut) wins over it.
    fn volume(
        &self,
        plan: impl FnOnce(Volume) -> Plan,
        cut: Option<Limit>,
        limits: Limits,
    ) -> Result<VolumeOutcome, DeviceError> {
        self.with_session(|s, t| {
            let cur = s.get_settings(t)?;
            let (raw, limited) = match plan(cur.volume) {
                Plan::Stay(limited) => {
                    return Ok(VolumeOutcome {
                        volume_db: cur.volume.db(),
                        sent: false,
                        limited: limited.or(cut).map(Into::into),
                    });
                }
                Plan::Write { raw, limited } => (raw, limited.or(cut)),
            };
            let out = guard::write(
                s,
                &cur,
                Setting::Volume,
                i32::from(raw),
                limits.max_raise(),
                t,
            )?;
            Ok(VolumeOutcome {
                volume_db: db_of(out.after)?,
                sent: out.sent,
                limited: limited.map(Into::into),
            })
        })
    }

    /// The desktop app's `lower_by`: at least `db` quieter, then mute again
    /// if it was muted (any volume write unmutes the DAC).
    fn lower_by(&self, db: f64) -> Result<VolumeOutcome, DeviceError> {
        // A negative amount would be a raise past the ceiling (the jump
        // guard alone would let up to 6 dB through).
        if !(db.is_finite() && db > 0.0) {
            return Err(DeviceError::refused(format!(
                "lowering needs a positive amount in dB, got {db}"
            )));
        }
        self.with_session(|s, t| {
            let cur = s.get_settings(t)?;
            let target = volume::lowered_by(cur.volume, db).ok_or_else(|| {
                DeviceError::refused(format!("the DAC can't go {db:.1} dB below {}", cur.volume))
            })?;
            // Quieter only, so the default jump limit never cuts it.
            let out = guard::write(
                s,
                &cur,
                Setting::Volume,
                i32::from(target.raw()),
                Some(guard::MAX_JUMP_DB),
                t,
            )?;
            if cur.muted {
                let now = s.get_settings(t)?;
                guard::write(s, &now, Setting::Mute, 1, Some(guard::MAX_JUMP_DB), t)?;
            }
            Ok(VolumeOutcome {
                volume_db: db_of(out.after)?,
                sent: out.sent,
                limited: None,
            })
        })
    }

    /// Every non-volume write: a fresh snapshot, the desktop app's DSD
    /// filter lock, then the guard.
    fn write_setting(&self, setting: Setting, value: i32) -> Result<SettingOutcome, DeviceError> {
        self.with_session(|s, t| {
            let cur = s.get_settings(t)?;
            if setting == Setting::DsdFilter && cur.output_level == ProtoOutputLevel::High {
                return Err(DeviceError::refused(DSD_LOCKED));
            }
            // Not meant for volume (that goes through `volume`); the default
            // jump limit keeps it safe if one ever comes this way.
            let out = guard::write(s, &cur, setting, value, Some(guard::MAX_JUMP_DB), t)?;
            Ok(SettingOutcome { sent: out.sent })
        })
    }

    fn shutdown(&self) {
        let taken = {
            let mut phase = lock(&self.phase);
            match &*phase {
                Phase::Ended(_) => None,
                _ => Some(std::mem::replace(
                    &mut *phase,
                    Phase::Ended("shut down".into()),
                )),
            }
        };
        // Ends the session's reader (or a connect in progress), so a running
        // operation fails fast instead of waiting out its timeout.
        self.feeder.close();
        drop(lock(&self.ops));
        // The last strong reference: dropping it joins the heartbeat and
        // reader threads.
        drop(taken);
    }

    /// The event thread: keeps a cached snapshot up to date from pushes and
    /// snapshots, reports changes, and ends the session when the reader or
    /// heartbeat dies.
    fn events(&self, session: Weak<Session>, rx: Receiver<Incoming>, first: Settings) {
        let mut cache = first;
        let mut shown = DeviceState::from(&cache);
        // Pushes queued before our first snapshot (handshake time) are older
        // than it; skip them until a snapshot arrives.
        let mut synced = false;
        let why = loop {
            let event = match rx.recv_timeout(self.timings.health_poll) {
                Ok(Incoming::Message { event, .. }) => event,
                Ok(_) => continue,
                Err(RecvTimeoutError::Timeout) => match session.upgrade() {
                    Some(s) => match s.health() {
                        Ok(()) => continue,
                        Err(e) => break reason(e),
                    },
                    None => break "session closed".to_owned(),
                },
                Err(RecvTimeoutError::Disconnected) => {
                    break match session.upgrade().map(|s| s.health()) {
                        Some(Err(e)) => reason(e),
                        _ => "session closed".to_owned(),
                    };
                }
            };
            let change = match event {
                Event::Settings { settings } => {
                    synced = true;
                    cache = *settings;
                    None
                }
                Event::Changed { change } if synced => {
                    apply_change(&mut cache, &change);
                    SettingChange::from_change(&change)
                }
                // The PEQ preset echo (0x110E): topctl_proto::Event has no
                // `Change` for it. Same value space as Setting::PeqPreset,
                // whose snapshot field is the value + 1.
                Event::Other { cmd, words, .. }
                    if synced && cmd == Setting::PeqPreset.cmd() && words.len() == 1 =>
                {
                    let value = words[0] as i32;
                    if !(-1..=2).contains(&value) {
                        continue;
                    }
                    cache.peq = value + 1;
                    Some(SettingChange::PeqPreset {
                        preset: PeqPreset::from_value(value),
                    })
                }
                _ => continue,
            };
            let state = DeviceState::from(&cache);
            if state == shown {
                continue;
            }
            let standby = (state.powered != shown.powered).then_some(!state.powered);
            shown = state.clone();
            self.emit(DeviceEvent::Changed { state, change });
            if let Some(standby) = standby {
                self.emit(DeviceEvent::Standby { standby });
            }
        };
        let why = self.end_session(&session, why);
        debug!("session ended: {why}");
        self.emit(DeviceEvent::Disconnected { reason: why });
    }

    /// Mark the session over and drop it (stopping the heartbeat) before the
    /// listener hears about it. Returns the reason to report: `shutdown`'s
    /// if it got there first.
    fn end_session(&self, session: &Weak<Session>, why: String) -> String {
        let taken = {
            let mut phase = lock(&self.phase);
            match &*phase {
                Phase::Live(s) if std::ptr::eq(Arc::as_ptr(s), session.as_ptr()) => {
                    std::mem::replace(&mut *phase, Phase::Ended(why.clone()))
                }
                Phase::Ended(reason) => return reason.clone(),
                _ => return why,
            }
        };
        drop(taken);
        why
    }

    fn emit(&self, event: DeviceEvent) {
        let listener = &self.listener;
        let what = format!("{event:?}");
        if let Err(panic) = catch_unwind(AssertUnwindSafe(|| listener.on_event(event))) {
            // UniFFI's panic message carries the Kotlin exception's text.
            let why = panic
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| panic.downcast_ref::<&str>().copied())
                .unwrap_or("unknown");
            warn!("the device listener threw ({why}); dropped {what}");
        }
    }
}

/// Which limit `volume::absolute` clamps a request for `db` to, if any. The
/// planner clamps the target into floor..=ceiling before planning and
/// reports no limit for that, so the cut is worked out here, on the limits
/// as the planner sees them. That is `Limits::sane`, which is private, so
/// it is mirrored: NaN becomes the default, both are held to -99..=0 dB,
/// and a floor above the ceiling drops to it. (Not `Limits::normalized`,
/// which also snaps and spaces the limits, so it would disagree with the
/// planner near them.) Non-finite requests aren't planned at all.
fn absolute_cut(db: f64, limits: Limits) -> Option<Limit> {
    const EPS: f64 = 1e-9;
    if !db.is_finite() {
        return None;
    }
    let defaults = Limits::default();
    let hold = |v: f64, d: f64| if v.is_nan() { d } else { v.clamp(-99.0, 0.0) };
    let ceiling = hold(limits.ceiling_db, defaults.ceiling_db);
    let floor = hold(limits.floor_db, defaults.floor_db).min(ceiling);
    if db > ceiling + EPS {
        Some(Limit::Ceiling)
    } else if db < floor - EPS {
        Some(Limit::Floor)
    } else {
        None
    }
}

/// dB of a raw volume the device confirmed.
fn db_of(raw: i32) -> Result<f64, DeviceError> {
    Volume::from_raw(i64::from(raw))
        .map(|v| v.db())
        .map_err(|e| DeviceError::Failed {
            reason: format!("device reported volume {raw}: {e}"),
        })
}
