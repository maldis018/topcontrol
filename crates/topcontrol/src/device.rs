//! Device thread: owns the `Session`, finds the DAC, reconnects after
//! unplugging, standby and system suspend, applies commands through the
//! shared guard (`topctl_device::guard`, which ends in `Session::write`), and
//! reports state changes.
//!
//! A confirmed write takes about 200 ms, longer than key repeat (40 ms on
//! KDE), so queued volume requests are merged into one write (G0).

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use topctl_device::guard::{self, GuardedError};
use topctl_device::{Incoming, Session, SessionConfig};
use topctl_proto::types::{DecodeMode, OutputLevel};
use topctl_proto::{Change, Event, Setting, Settings, Volume};
use tracing::{debug, info, warn};

use crate::scenes::{Field, Scene};
use topctl_device::volume::{self, Limit, Limits, Plan};

const TIMEOUT: Duration = Duration::from_secs(3);

/// Every DAC write the app makes goes through here, so the log at the
/// default level keeps a record of what was written and what came of it.
/// `max_raise` is the user's jump limit (`Limits::max_raise`).
fn write(
    s: &Session,
    cur: &Settings,
    setting: Setting,
    value: i32,
    max_raise: Option<f64>,
    timeout: Duration,
) -> Result<topctl_device::WriteOutcome, GuardedError> {
    let r = guard::write(s, cur, setting, value, max_raise, timeout);
    match &r {
        Ok(_) => info!(?setting, value, "write"),
        Err(e) => warn!(?setting, value, "write refused or failed: {e}"),
    }
    r
}
/// With a 1 s heartbeat the device answers something every second. After
/// this long with nothing, check with a snapshot read and reconnect if it
/// fails (catches a resume that logind didn't tell us about).
const SILENCE: Duration = Duration::from_secs(4);
const RETRY: Duration = Duration::from_secs(2);

pub enum Cmd {
    /// Move the volume by this many notches (keys, scroll, buttons);
    /// each notch is the preferred number of scale steps. Positive is
    /// louder.
    Step(i32),
    /// Absolute level from the slider, with the UI's request number. The
    /// number comes back in `DacState::volume_ack` once handled, so the
    /// window can show the requested level until then.
    SetVolume(f64, i32),
    ToggleMute,
    TogglePower,
    Set(Setting, i32),
    ApplyScene(Scene),
    /// Lower the volume by up to this many dB, no lower than the user's
    /// floor, keeping mute as it was, and confirm with a fresh snapshot. Used before the OS volume is
    /// raised by the same amount. In DAC mode the level can't be lowered,
    /// so the reply says whether raising is still silent (muted).
    // Sent only by the OS-volume hold (ctl.rs).
    LowerBy(f64, Sender<Result<Lowered>>),
    Limits(LimitsChange),
    StepSize(i32),
    /// logind (Linux): the system is about to sleep / has woken. The
    /// sleep detector (wake.rs, macOS and Windows) sends only Wake.
    // Sleep is sent by logind and the Unix test socket only.
    #[cfg_attr(not(unix), allow(dead_code))]
    Sleep,
    Wake,
    Quit,
}

/// The answer to `Cmd::LowerBy`: how far the OS volume may now be raised.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Lowered {
    /// Lowered by this many dB, confirmed by a fresh read: raise the OS
    /// volume by no more than that. Less than asked when the user's floor
    /// stopped it, 0 when the DAC was already at (or below) the floor.
    By(f64),
    /// DAC mode, muted: nothing was lowered, but raising is silent.
    Muted,
    /// DAC mode, unmuted: the level is fixed, so don't raise.
    Fixed,
}

/// A change to the user's limits from the UI.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LimitsChange {
    /// New floor and ceiling (the ruler's markers).
    Markers { floor_db: f64, ceiling_db: f64 },
    /// Jump limit on at this many dB (also a new number while on).
    JumpOn(f64),
    /// Jump limit off; the number is kept for turning it back on.
    JumpOff,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub enum Link {
    #[default]
    Searching,
    Connected,
    Lost(String),
    Suspended,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DacState {
    pub link: Link,
    pub settings: Option<Settings>,
    pub mcu_version: Option<String>,
    pub limits: Option<Limits>,
    pub note: String,
    pub note_is_error: bool,
    /// Highest slider request number handled (see `Cmd::SetVolume`).
    pub volume_ack: i32,
    /// Level of the volume write in flight, shown until it is confirmed.
    pub volume_target: Option<f64>,
    /// Counts volume changes ignored because DAC mode fixes the level. The
    /// window shows a short hint each time it goes up, instead of an error.
    pub fixed_hint: u32,
}

impl DacState {
    pub fn connected(&self) -> bool {
        self.link == Link::Connected && self.settings.is_some()
    }

    fn set_note(&mut self, text: impl Into<String>, error: bool) {
        self.note = text.into();
        self.note_is_error = error;
    }
}

enum Msg {
    Cmd(Cmd),
    /// A change the DAC pushed, and when it arrived. For the volume, these
    /// include the DAC's report of each write the app made, which can be
    /// handled after the next write was confirmed; see `Dev::fresh_at`.
    Change(Change, Instant),
    /// A settings reply seen on the event stream, and when it arrived. The
    /// session sends every reply to every subscriber, so these are copies of
    /// the device thread's own reads; see `Dev::fresh_at`.
    Snapshot(Box<Settings>, Instant),
    Lost(String),
}

#[derive(Clone)]
pub struct Handle {
    tx: Sender<Msg>,
}

#[cfg(test)]
impl Handle {
    /// A handle no device thread serves. Keep the second value alive: it
    /// holds the receiver, so commands wait unanswered (a `LowerBy` times
    /// out) instead of failing at once.
    pub fn for_test() -> (Self, Box<dyn std::any::Any>) {
        let (tx, rx) = channel::<Msg>();
        (Self { tx }, Box::new(rx))
    }

    /// A handle that answers every `LowerBy` with `answer`, as a device
    /// thread would.
    pub fn answering_lower_by(answer: Lowered) -> Self {
        let (tx, rx) = channel::<Msg>();
        thread::spawn(move || {
            for m in rx {
                if let Msg::Cmd(Cmd::LowerBy(_, reply)) = m {
                    let _ = reply.send(Ok(answer));
                }
            }
        });
        Self { tx }
    }
}

impl Handle {
    pub fn send(&self, cmd: Cmd) {
        let _ = self.tx.send(Msg::Cmd(cmd));
    }
}

pub fn spawn(
    limits: Option<Limits>,
    step: i32,
    on_state: impl Fn(&DacState) + Send + 'static,
) -> (Handle, thread::JoinHandle<()>) {
    let (tx, rx) = channel();
    let tx2 = tx.clone();
    let join = thread::Builder::new()
        .name("device".into())
        .spawn(move || {
            let mut d = Dev {
                rx,
                tx: tx2,
                state: DacState {
                    limits,
                    ..DacState::default()
                },
                step,
                on_state: Box::new(on_state),
                pending: VecDeque::new(),
                fresh_at: None,
            };
            d.run();
        })
        .expect("spawn device thread");
    (Handle { tx }, join)
}

struct Dev {
    rx: Receiver<Msg>,
    tx: Sender<Msg>,
    state: DacState,
    step: i32,
    on_state: Box<dyn Fn(&DacState) + Send>,
    pending: VecDeque<Msg>,
    /// When `state.settings` was last set from a read or a confirmed write.
    /// A queued snapshot from before then is older than what is shown (it
    /// is the read taken just before a volume write, say), so applying it
    /// would make the volume jump back a step and then forward again.
    fresh_at: Option<Instant>,
}

/// When the device last sent anything.
struct Liveness {
    epoch: Instant,
    last_ms: Arc<AtomicU64>,
}

impl Liveness {
    fn quiet(&self) -> Duration {
        let now = self.epoch.elapsed().as_millis() as u64;
        Duration::from_millis(now.saturating_sub(self.last_ms.load(Ordering::Relaxed)))
    }
}

enum Exit {
    Quit,
    Sleep,
}

impl Dev {
    fn publish(&self) {
        (self.on_state)(&self.state);
    }

    fn next(&mut self, wait: Duration) -> Result<Msg, RecvTimeoutError> {
        match self.pending.pop_front() {
            Some(m) => Ok(m),
            None => self.rx.recv_timeout(wait),
        }
    }

    fn run(&mut self) {
        loop {
            let mut asleep = false;
            {
                match self.connect() {
                    Ok((session, live)) => {
                        self.state.link = Link::Connected;
                        self.state.set_note("", false);
                        self.publish();
                        let exit = self.serve(&session, &live);
                        drop(session);
                        self.state.settings = None;
                        match exit {
                            Ok(Exit::Quit) => return,
                            Ok(Exit::Sleep) => {
                                info!("system going to sleep: session closed");
                                asleep = true;
                                self.state.link = Link::Suspended;
                            }
                            Err(e) => {
                                warn!("session ended: {e:#}");
                                self.state.link = Link::Lost(format!("{e:#}"));
                            }
                        }
                    }
                    Err(e) => {
                        debug!("connect: {e:#}");
                        self.state.link = Link::Lost(format!("{e:#}"));
                    }
                }
                self.publish();
            }
            // Wait before the next attempt, handling what can be handled
            // without a session.
            // While asleep, wait for logind's resume signal (with a fallback
            // in case it never comes).
            let mut deadline = Instant::now()
                + if asleep {
                    Duration::from_secs(30)
                } else {
                    RETRY
                };
            loop {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                match self.next(left) {
                    Ok(Msg::Cmd(Cmd::Quit)) | Err(RecvTimeoutError::Disconnected) => return,
                    Ok(Msg::Cmd(Cmd::Wake)) => {
                        info!("system woke: reconnecting");
                        // Give USB a moment to come back.
                        thread::sleep(Duration::from_millis(1500));
                        break;
                    }
                    Ok(Msg::Cmd(Cmd::Sleep)) => {
                        deadline = Instant::now() + Duration::from_secs(30);
                        self.state.link = Link::Suspended;
                        self.publish();
                    }
                    Ok(Msg::Cmd(Cmd::LowerBy(_, reply))) => {
                        let _ = reply.send(Err(anyhow!("DAC not connected")));
                    }
                    Ok(Msg::Cmd(Cmd::Limits(c))) => {
                        self.change_limits(c);
                        self.publish();
                    }
                    Ok(Msg::Cmd(Cmd::StepSize(n))) => self.step = n,
                    Ok(Msg::Cmd(Cmd::SetVolume(_, seq))) => {
                        self.state.volume_ack = self.state.volume_ack.max(seq);
                        self.publish();
                    }
                    Ok(_) | Err(RecvTimeoutError::Timeout) => {}
                }
            }
        }
    }

    fn connect(&mut self) -> Result<(Session, Liveness)> {
        let devices = topctl_device::discover()?;
        let dev = topctl_device::select(&devices, None)?;
        info!(node = %dev.node, "opening session");
        let (session, events) = topctl_device::open_subscribed(&dev, SessionConfig::default())?;
        let epoch = Instant::now();
        let last_rx = Arc::new(AtomicU64::new(0));
        let seen = last_rx.clone();
        let tx = self.tx.clone();
        thread::Builder::new()
            .name("device-events".into())
            .spawn(move || {
                for inc in events {
                    seen.store(epoch.elapsed().as_millis() as u64, Ordering::Relaxed);
                    let Incoming::Message { event, .. } = inc else {
                        continue;
                    };
                    let msg = match event {
                        Event::Changed { change } => Msg::Change(change, Instant::now()),
                        Event::Settings { settings } => Msg::Snapshot(settings, Instant::now()),
                        _ => continue,
                    };
                    if tx.send(msg).is_err() {
                        return;
                    }
                }
                let _ = tx.send(Msg::Lost("event stream ended".into()));
            })?;
        let settings = session.get_settings(TIMEOUT)?;
        if self.state.limits.is_none() {
            let l = Limits::first_run(settings.volume);
            info!(?l, "first run: ceiling set to the current level");
            self.state.limits = Some(l);
        }
        self.state.mcu_version = Some(settings.versions.mcu_label());
        self.state.settings = Some(settings);
        self.fresh_at = Some(Instant::now());
        Ok((
            session,
            Liveness {
                epoch,
                last_ms: last_rx,
            },
        ))
    }

    fn limits(&self) -> Limits {
        self.state.limits.unwrap_or_default()
    }

    fn change_limits(&mut self, c: LimitsChange) {
        match changed_limits(self.state.limits, c) {
            Some(l) => {
                info!(?l, "volume limits changed");
                self.state.limits = Some(l);
            }
            None => warn!(?c, "jump limit change before the first connection; ignored"),
        }
    }

    fn serve(&mut self, s: &Session, live: &Liveness) -> Result<Exit> {
        let mut dirty = false;
        loop {
            let msg = match self.next(Duration::from_secs(1)) {
                Ok(m) => m,
                Err(RecvTimeoutError::Timeout) => {
                    s.health()?;
                    let quiet = live.quiet();
                    if quiet > SILENCE || dirty {
                        if quiet > SILENCE {
                            info!(?quiet, "device quiet; checking with a snapshot");
                        }
                        self.refresh(s)?;
                        dirty = false;
                        self.publish();
                    }
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return Ok(Exit::Quit),
            };
            let before = self.state.clone();
            match msg {
                Msg::Change(c, at) => {
                    if !self.on_change(&c, at) {
                        dirty = true;
                    }
                }
                Msg::Snapshot(st, at) => self.on_snapshot(*st, at),
                Msg::Lost(why) => return Err(anyhow!(why)),
                Msg::Cmd(cmd) => {
                    match cmd {
                        Cmd::Quit => return Ok(Exit::Quit),
                        Cmd::Sleep => return Ok(Exit::Sleep),
                        // A session from before the sleep is stale: start over.
                        Cmd::Wake => return Err(anyhow!("system resumed; reconnecting")),
                        Cmd::Limits(c) => self.change_limits(c),
                        Cmd::StepSize(n) => self.step = n,
                        // Volume writes confirm the level and update the
                        // cache themselves: skip the extra snapshot so a
                        // drag or a run of key presses keeps up.
                        Cmd::Step(n) => {
                            self.volume(s, Intent::Steps(n * self.step))?;
                            self.publish();
                            continue;
                        }
                        Cmd::SetVolume(db, seq) => {
                            self.state.volume_ack = self.state.volume_ack.max(seq);
                            self.volume(s, Intent::Absolute(db))?;
                            self.publish();
                            continue;
                        }
                        Cmd::ToggleMute => {
                            let r = toggle(s, Setting::Mute, |c| i32::from(!c.muted));
                            self.note_result("mute", r)?;
                        }
                        Cmd::TogglePower => {
                            let r = toggle(s, Setting::Power, |c| i32::from(!c.powered));
                            self.note_result("standby", r)?;
                        }
                        Cmd::Set(setting, value) => {
                            let cur = s.get_settings(TIMEOUT)?;
                            if dsd_locked(setting, &cur) {
                                self.state.set_note(DSD_LOCKED, true);
                            } else if let Some(why) = mute_first(setting, value, &cur) {
                                self.set_loud(s, &cur, setting, value, why)?;
                            } else {
                                let max_raise = self.limits().max_raise();
                                let r = write(s, &cur, setting, value, max_raise, TIMEOUT);
                                self.note_result(&format!("{setting:?}"), r.map(|_| ()))?;
                            }
                        }
                        Cmd::ApplyScene(scene) => self.apply_scene(s, &scene)?,
                        Cmd::LowerBy(db, reply) => {
                            // The hold shows its own status and warning.
                            let _ = reply.send(lower_by(s, db, self.limits().floor_db));
                        }
                    }
                    self.refresh(s)?;
                    dirty = false;
                    // Always publish after a command, so widgets that the
                    // user moved snap back if the write was refused.
                    self.publish();
                    continue;
                }
            }
            if self.state != before {
                self.publish();
            }
        }
    }

    /// Mute, then make a louder setting change (DAC mode, high output
    /// level) that the guard only allows while muted, and say so.
    fn set_loud(
        &mut self,
        s: &Session,
        cur: &Settings,
        setting: Setting,
        value: i32,
        why: &str,
    ) -> Result<()> {
        if let Err(e) = write(s, cur, Setting::Mute, 1, None, TIMEOUT) {
            return self.note_result("mute", Err(e));
        }
        let cur = s.get_settings(TIMEOUT)?;
        let max_raise = self.limits().max_raise();
        let r = write(s, &cur, setting, value, max_raise, TIMEOUT);
        let ok = r.is_ok();
        self.note_result(&format!("{setting:?}"), r.map(|_| ()))?;
        if ok {
            self.state.set_note(
                format!("Muted first: {why}. Unmute when you're ready."),
                false,
            );
        }
        Ok(())
    }

    /// A change the DAC pushed. A volume that arrived before the thread's
    /// last confirmed write is the DAC's report of an earlier write: showing
    /// it would make the volume step back, then forward again. Returns false
    /// if the cache doesn't track the change, so the caller re-reads.
    fn on_change(&mut self, c: &Change, at: Instant) -> bool {
        if let Change::Volume(v) = c
            && self.fresh_at.is_some_and(|f| at <= f)
        {
            debug!(
                volume = v.db(),
                "ignoring a volume report older than the shown state"
            );
            return true;
        }
        match self.state.settings.as_mut() {
            Some(st) => apply_change(st, c),
            None => true,
        }
    }

    /// A snapshot from the event stream: shown only if it is newer than
    /// what the thread last read or confirmed itself.
    fn on_snapshot(&mut self, st: Settings, at: Instant) {
        if self.fresh_at.is_none_or(|f| at > f) {
            self.state.settings = Some(st);
        } else {
            debug!(
                volume = st.volume.db(),
                "ignoring a snapshot older than the shown state"
            );
        }
    }

    fn refresh(&mut self, s: &Session) -> Result<()> {
        self.state.settings = Some(s.get_settings(TIMEOUT)?);
        self.fresh_at = Some(Instant::now());
        Ok(())
    }

    /// Record the outcome of a write as the status note. Session failures
    /// that mean the link is gone end the session.
    fn note_result(&mut self, what: &str, r: Result<(), GuardedError>) -> Result<()> {
        match r {
            Ok(()) => self.state.set_note("", false),
            Err(GuardedError::Refused(why)) => {
                self.state.set_note(format!("Not changed: {why}"), true)
            }
            Err(GuardedError::Session(e @ topctl_device::SessionError::Disconnected(_))) => {
                return Err(e.into());
            }
            Err(GuardedError::Session(e)) => {
                self.state.set_note(format!("{what}: {e}"), true);
            }
        }
        Ok(())
    }

    fn volume(&mut self, s: &Session, first: Intent) -> Result<()> {
        // Merge queued volume requests; anything else keeps its order.
        let mut intent = first;
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Cmd(Cmd::Step(n)) => intent = intent.add_steps(n * self.step),
                Msg::Cmd(Cmd::SetVolume(db, seq)) => {
                    self.state.volume_ack = self.state.volume_ack.max(seq);
                    intent = Intent::Absolute(db);
                }
                other => self.pending.push_back(other),
            }
        }
        let cur = s.get_settings(TIMEOUT)?;
        if cur.decode_mode == DecodeMode::Dac {
            // The DAC would refuse the write: say so quietly instead, with
            // the fixed-volume hint. The note stays as it is: it may be the
            // "Muted first" notice from switching to DAC mode, or an error
            // the user hasn't read yet.
            self.state.fixed_hint = self.state.fixed_hint.wrapping_add(1);
            self.state.settings = Some(cur);
            self.fresh_at = Some(Instant::now());
            return Ok(());
        }
        let lim = self.limits();
        let plan = match intent {
            Intent::Steps(n) => volume::step(cur.volume, n, lim),
            Intent::Absolute(db) => volume::absolute(cur.volume, db, lim),
        };
        let (raw, limited) = match plan {
            Plan::Write { raw, limited } => (Some(raw), limited),
            Plan::Stay(limited) => (None, limited),
        };
        if let Some(raw) = raw {
            // Show where the volume is going while the write runs.
            self.state.volume_target = Volume::from_raw(i64::from(raw)).ok().map(|v| v.db());
            self.publish();
            let r = write(
                s,
                &cur,
                Setting::Volume,
                i32::from(raw),
                lim.max_raise(),
                TIMEOUT,
            );
            self.state.volume_target = None;
            let confirmed = r
                .as_ref()
                .ok()
                .and_then(|out| Volume::from_raw(i64::from(out.after)).ok());
            self.note_result("volume", r.map(|_| ()))?;
            match confirmed {
                Some(v) => {
                    let mut st = cur.clone();
                    st.volume = v;
                    self.state.settings = Some(st);
                    self.fresh_at = Some(Instant::now());
                }
                // Not confirmed: read what the DAC is at now.
                None => self.refresh(s)?,
            }
            if !self.state.note.is_empty() {
                return Ok(());
            }
        }
        let note = match limited {
            Some(Limit::Ceiling) => format!("At your ceiling ({:.1} dB).", lim.ceiling_db),
            Some(Limit::Floor) => format!(
                "At your floor ({:.1} dB). Use mute for silence.",
                lim.floor_db
            ),
            Some(Limit::Jump) => format!(
                "Raised by at most {} dB per step; drag again to go further.",
                lim.max_jump_db
            ),
            None => String::new(),
        };
        self.state.set_note(note, false);
        Ok(())
    }

    fn apply_scene(&mut self, s: &Session, scene: &Scene) -> Result<()> {
        let cur = s.get_settings(TIMEOUT)?;
        let lim = self.limits();
        let mut problems = Vec::new();
        for e in scene.plan(&cur) {
            let cur = s.get_settings(TIMEOUT)?;
            if dsd_locked(e.field.setting(), &cur) {
                problems
                    .push("DSD filter left as it is (fixed to F-1 at high output level)".into());
                continue;
            }
            let value = if e.field == Field::Volume {
                let Ok(target) = Volume::from_raw(i64::from(e.value)) else {
                    problems.push("volume: bad value".to_owned());
                    continue;
                };
                match volume::absolute(cur.volume, target.db(), lim) {
                    Plan::Write { raw, limited } => {
                        if limited.is_some() || i32::from(raw) != e.value {
                            problems.push(format!(
                                "volume limited to {:.1} dB by your limits",
                                Volume::from_raw(i64::from(raw))
                                    .map(|v| v.db())
                                    .unwrap_or(f64::NAN)
                            ));
                        }
                        i32::from(raw)
                    }
                    Plan::Stay(_) => {
                        problems.push("volume left as it is (outside your limits)".into());
                        continue;
                    }
                }
            } else {
                e.value
            };
            match write(s, &cur, e.field.setting(), value, lim.max_raise(), TIMEOUT) {
                Ok(_) => {}
                Err(GuardedError::Session(topctl_device::SessionError::Disconnected(m))) => {
                    return Err(anyhow!(m));
                }
                Err(err) => problems.push(format!("{:?}: {err}", e.field)),
            }
        }
        if problems.is_empty() {
            self.state
                .set_note(format!("Scene \"{}\" applied.", scene.name), false);
        } else {
            self.state.set_note(
                format!("Scene \"{}\": {}", scene.name, problems.join("; ")),
                true,
            );
        }
        Ok(())
    }
}

const DSD_LOCKED: &str = "High output level is fixed to DSD F-1; switch to Low to choose a filter.";

/// TOPPING Home doesn't send DSD filter changes at high output level (the
/// DAC fixes it to F-1 there); neither does the app.
fn dsd_locked(setting: Setting, cur: &Settings) -> bool {
    setting == Setting::DsdFilter && cur.output_level == OutputLevel::High
}

/// The guard allows DAC mode and the high output level only while muted.
/// The app mutes first instead of refusing; returns why, for the banner.
fn mute_first(setting: Setting, value: i32, cur: &Settings) -> Option<&'static str> {
    match guard::check(setting, value, cur, None) {
        Err(guard::Refusal::DacModeUnmuted) => Some("DAC mode is a fixed, full-level output"),
        Err(guard::Refusal::HighLevelUnmuted) => Some("the high output level is louder"),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy)]
enum Intent {
    Steps(i32),
    Absolute(f64),
}

impl Intent {
    fn add_steps(self, n: i32) -> Self {
        match self {
            Intent::Steps(m) => Intent::Steps(m + n),
            // A key press after a slider drag in the same batch is rare;
            // the slider position wins.
            a @ Intent::Absolute(_) => a,
        }
    }
}

/// The limits after a change from the UI, normalized, or `None` if the
/// change can't apply yet. Markers set before the first connection become
/// the limits (no first-run ceiling then, as the user chose one). A jump
/// change needs limits to exist: the UI disables the jump controls until
/// then, so the first-run ceiling still comes from the DAC.
fn changed_limits(current: Option<Limits>, c: LimitsChange) -> Option<Limits> {
    let base = match (current, c) {
        (Some(l), _) => l,
        (None, LimitsChange::Markers { .. }) => Limits::default(),
        (None, _) => return None,
    };
    let l = match c {
        LimitsChange::Markers {
            floor_db,
            ceiling_db,
        } => Limits {
            floor_db,
            ceiling_db,
            ..base
        },
        LimitsChange::JumpOn(db) => Limits {
            jump_limit: true,
            max_jump_db: db,
            ..base
        },
        LimitsChange::JumpOff => Limits {
            jump_limit: false,
            ..base
        },
    };
    Some(l.normalized())
}

/// Flip a setting from a fresh snapshot. If the write finds the target
/// already set (the snapshot the toggle was computed from was stale, seen
/// once on the device), read again and flip from the new value, once.
fn toggle(
    s: &Session,
    setting: Setting,
    flip: impl Fn(&Settings) -> i32,
) -> Result<(), GuardedError> {
    for attempt in 0..2 {
        let cur = s.get_settings(TIMEOUT)?;
        // Mute and standby only: the jump limit doesn't apply.
        let out = write(s, &cur, setting, flip(&cur), None, TIMEOUT)?;
        if out.sent {
            return Ok(());
        }
        debug!(
            ?setting,
            attempt, "toggle found the value already set; re-reading"
        );
    }
    Ok(())
}

/// Lower the DAC by at least `db`, keeping mute as it was (a volume write
/// unmutes the DAC, so re-mute straight after if it was muted). Then
/// confirm the result with a fresh snapshot.
/// In DAC mode the volume is fixed: `lower_by` can't lower it, only say
/// whether the DAC is muted. `None` in preamp mode.
fn fixed_level(cur: &Settings) -> Option<Lowered> {
    match (cur.decode_mode, cur.muted) {
        (DecodeMode::Dac, true) => Some(Lowered::Muted),
        (DecodeMode::Dac, false) => Some(Lowered::Fixed),
        _ => None,
    }
}

fn lower_by(s: &Session, db: f64, floor_db: f64) -> Result<Lowered> {
    let cur = s.get_settings(TIMEOUT)?;
    if let Some(answer) = fixed_level(&cur) {
        info!(
            ?answer,
            "DAC mode: not lowering the DAC for the OS-volume hold"
        );
        return Ok(answer);
    }
    // The floor stops this as it stops keys, scroll and the slider.
    let want = db.min(cur.volume.db() - floor_db);
    if want <= 1e-9 {
        info!(
            at = cur.volume.db(),
            floor_db, "at the floor: not lowering the DAC for the OS-volume hold"
        );
        return Ok(Lowered::By(0.0));
    }
    let target = volume::lowered_by(cur.volume, want)
        .ok_or_else(|| anyhow!("the DAC can't go {want:.1} dB below {}", cur.volume))?;
    info!(
        from = cur.volume.db(),
        to = target.db(),
        asked = db,
        "lowering DAC before raising OS volume"
    );
    // Quieter only, so the default jump limit never cuts it.
    let max_raise = Some(guard::MAX_JUMP_DB);
    write(
        s,
        &cur,
        Setting::Volume,
        i32::from(target.raw()),
        max_raise,
        TIMEOUT,
    )?;
    if cur.muted {
        let now = s.get_settings(TIMEOUT)?;
        write(s, &now, Setting::Mute, 1, max_raise, TIMEOUT)?;
    }
    let fresh = s.get_settings(TIMEOUT)?;
    if fresh.volume.db() > cur.volume.db() - want + 1e-9 {
        return Err(anyhow!(
            "DAC reads {} after lowering, expected {} or lower",
            fresh.volume,
            target
        ));
    }
    if cur.muted && !fresh.muted {
        return Err(anyhow!("DAC was muted but isn't after lowering"));
    }
    // What the DAC really came down by; the OS volume may rise this much.
    Ok(Lowered::By(cur.volume.db() - fresh.volume.db()))
}

/// Apply a pushed change to the cached snapshot. Returns false for changes
/// the cache doesn't track, so the caller re-reads the snapshot.
fn apply_change(s: &mut Settings, c: &Change) -> bool {
    match *c {
        Change::Power(p) => s.powered = p,
        Change::Volume(v) => s.volume = v,
        Change::Mute(m) => s.muted = m,
        Change::Input(i) => s.input = i,
        Change::Output(o) => s.output = o,
        Change::ScreenBrightness(b) => s.screen_brightness = b,
        Change::PcmFilter(f) => s.pcm_filter = f,
        Change::DsdFilter(f) => s.dsd_filter = f,
        Change::DecodeMode(m) => s.decode_mode = m,
        Change::OutputLevel(l) => s.output_level = l,
        Change::Balance(b) => s.balance = b,
        Change::Polarity(p) => s.polarity = p,
        Change::DimScreenTimeout(t) => s.dim_screen_timeout = t,
        Change::AutoPowerTimeout(t) => s.auto_power_timeout = t,
        Change::SampleRate(r) => s.sample_rate = r,
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use topctl_device::transport::Mock;
    use topctl_proto::command::{HANDSHAKE_READ, id};
    use topctl_proto::frame::FrameKind;
    use topctl_proto::settings::SETTINGS_FRAMES;
    use topctl_proto::synthetic;

    type Words = [u32; SETTINGS_FRAMES];

    /// Snapshot word for each command the fake DAC applies writes to.
    fn word_index(cmd: u16) -> Option<usize> {
        Some(match cmd {
            id::VOLUME => 9,
            id::MUTE => 10,
            id::LINE_MODE => 25,
            id::DAC_VOLTAGE => 29,
            _ => return None,
        })
    }

    fn raw_db(db: f64) -> u32 {
        u32::from(Volume::from_db(db).unwrap().raw())
    }

    /// A session on an in-memory E50 II (V1.69 behavior): answers the
    /// handshake and 0x710C, applies and echoes writes, and unmutes on any
    /// volume write as the real DAC does. `edit` sets up the snapshot.
    fn fake_dac(edit: impl FnOnce(&mut Words)) -> (Mock, Session) {
        let mut words = synthetic::settings_words();
        words[9] = raw_db(-30.0);
        words[10] = 0;
        edit(&mut words);
        let words = Mutex::new(words);
        let mock = Mock::new();
        mock.set_responder(Box::new(move |f| {
            let mut out = vec![[0u8; 16]; 2];
            match (f.kind, f.cmd) {
                (FrameKind::ReadNack, HANDSHAKE_READ) => {
                    out.push(synthetic::message(FrameKind::ReadNack, HANDSHAKE_READ, &[0xc0])[0]);
                }
                (FrameKind::ReadNack, id::GET_SETTINGS) => {
                    out.extend(synthetic::settings_frames(&words.lock().unwrap()));
                }
                (FrameKind::WriteNack, cmd) => {
                    let mut w = words.lock().unwrap();
                    if let Some(i) = word_index(cmd) {
                        w[i] = f.data;
                    }
                    if cmd == id::VOLUME {
                        w[10] = 0;
                    }
                    out.push(synthetic::push(cmd, f.data));
                }
                _ => {}
            }
            out
        }));
        let (r, w) = mock.split();
        let config = SessionConfig {
            heartbeat_interval: Duration::from_millis(50),
            handshake_gap: Duration::from_millis(1),
            settle: Duration::from_millis(1),
            handshake_timeout: Duration::from_millis(500),
            ..SessionConfig::default()
        };
        let session = Session::open(Box::new(r), Box::new(w), config).unwrap();
        (mock, session)
    }

    /// Setting writes the fake DAC received, in order, as (command, value).
    fn setting_writes(mock: &Mock) -> Vec<(u16, u32)> {
        mock.written()
            .iter()
            .filter(|f| f.kind == FrameKind::WriteNack && word_index(f.cmd).is_some())
            .map(|f| (f.cmd, f.data))
            .collect()
    }

    /// A device thread state without a thread, for calling its methods.
    fn dev() -> Dev {
        let (tx, rx) = channel();
        Dev {
            rx,
            tx,
            state: DacState {
                link: Link::Connected,
                limits: Some(saved()),
                ..DacState::default()
            },
            step: 1,
            on_state: Box::new(|_| {}),
            pending: VecDeque::new(),
            fresh_at: None,
        }
    }

    #[test]
    fn a_snapshot_older_than_the_confirmed_volume_is_ignored() {
        // The read taken just before a volume write reaches the event
        // stream too, and is handled after the write is confirmed: applying
        // it would make the volume jump back a step, then forward again.
        let mut d = dev();
        let mut old = Settings::from_words(&synthetic::settings_words()).unwrap();
        old.volume = Volume::from_db(-50.0).unwrap();
        let read_at = Instant::now();
        let mut confirmed = old.clone();
        confirmed.volume = Volume::from_db(-51.0).unwrap();
        d.state.settings = Some(confirmed);
        d.fresh_at = Some(Instant::now());
        d.on_snapshot(old.clone(), read_at);
        assert_eq!(d.state.settings.as_ref().unwrap().volume.db(), -51.0);
        // One that arrives later is newer, and is shown.
        d.on_snapshot(old, Instant::now());
        assert_eq!(d.state.settings.as_ref().unwrap().volume.db(), -50.0);
    }

    #[test]
    fn a_volume_report_older_than_the_confirmed_write_is_ignored() {
        // Seen on hardware: the DAC's report of write N-1 is handled after
        // write N is confirmed, so the volume stepped back, then forward.
        let mut d = dev();
        let mut st = Settings::from_words(&synthetic::settings_words()).unwrap();
        st.volume = Volume::from_db(-46.0).unwrap();
        let report_at = Instant::now();
        d.state.settings = Some(st);
        d.fresh_at = Some(Instant::now());
        let earlier = Change::Volume(Volume::from_db(-44.0).unwrap());
        assert!(d.on_change(&earlier, report_at));
        assert_eq!(d.state.settings.as_ref().unwrap().volume.db(), -46.0);
        // A later one (the DAC's knob or remote) is shown.
        let knob = Change::Volume(Volume::from_db(-45.0).unwrap());
        assert!(d.on_change(&knob, Instant::now()));
        assert_eq!(d.state.settings.as_ref().unwrap().volume.db(), -45.0);
        // Other settings are applied however late they are.
        assert!(d.on_change(&Change::Mute(true), report_at));
        assert!(d.state.settings.as_ref().unwrap().muted);
    }

    fn dac_word() -> u32 {
        DecodeMode::Dac.raw() as u32
    }

    #[test]
    fn set_loud_mutes_first_then_switches_and_says_so() {
        let high = OutputLevel::High.raw();
        for (setting, value, cmd) in [
            (Setting::DecodeMode, DecodeMode::Dac.raw(), id::LINE_MODE),
            (Setting::OutputLevel, high, id::DAC_VOLTAGE),
        ] {
            let (mock, s) = fake_dac(|_| {});
            let cur = s.get_settings(TIMEOUT).unwrap();
            let why = mute_first(setting, value, &cur).expect("a loud change while unmuted");
            let mut d = dev();
            d.set_loud(&s, &cur, setting, value, why).unwrap();
            // The mute goes first and the switch second: with the mute
            // dropped, or the switch made from the snapshot read before
            // the mute, the guard refuses the switch and it never appears.
            assert_eq!(
                setting_writes(&mock),
                [(id::MUTE, 1), (cmd, value as u32)],
                "{setting:?}"
            );
            let now = s.get_settings(TIMEOUT).unwrap();
            assert!(now.muted, "{setting:?}");
            assert_eq!(setting.current(&now), value, "{setting:?}");
            assert_eq!(
                d.state.note,
                format!("Muted first: {why}. Unmute when you're ready.")
            );
            assert!(!d.state.note_is_error);
        }
    }

    #[test]
    fn volume_in_dac_mode_writes_nothing_and_keeps_the_note() {
        for intent in [Intent::Steps(4), Intent::Absolute(-20.0)] {
            let (mock, s) = fake_dac(|w| {
                w[10] = 1;
                w[25] = dac_word();
            });
            let mut d = dev();
            let banner =
                "Muted first: DAC mode is a fixed, full-level output. Unmute when you're ready.";
            d.state.set_note(banner, false);
            d.volume(&s, intent).unwrap();
            d.volume(&s, intent).unwrap();
            assert_eq!(setting_writes(&mock), [], "{intent:?}");
            assert_eq!(d.state.fixed_hint, 2, "{intent:?}");
            assert_eq!(d.state.note, banner, "{intent:?}");
            assert!(!d.state.note_is_error);
            // An unread error stays up too.
            d.state.set_note("Not changed: something", true);
            d.volume(&s, intent).unwrap();
            assert_eq!(d.state.note, "Not changed: something");
            assert!(d.state.note_is_error);
            assert_eq!(d.state.settings.unwrap().decode_mode, DecodeMode::Dac);
        }
        // The same request in preamp mode does write, so the empty list
        // above means the early return held the write back.
        let (mock, s) = fake_dac(|_| {});
        let mut d = dev();
        d.volume(&s, Intent::Steps(4)).unwrap();
        assert_eq!(setting_writes(&mock).len(), 1);
        assert_eq!(d.state.fixed_hint, 0);
    }

    #[test]
    fn lower_by_stops_at_the_floor_and_says_how_far_it_went() {
        // The fake DAC is at -30 dB. A -33 dB floor allows only 3 of the 6.
        let (mock, s) = fake_dac(|_| {});
        assert_eq!(lower_by(&s, 6.0, -33.0).unwrap(), Lowered::By(3.0));
        assert_eq!(setting_writes(&mock), [(id::VOLUME, raw_db(-33.0))]);
        // At the floor, or below it: nothing is written, and nothing may be
        // raised.
        for floor in [-30.0, -20.0] {
            let (mock, s) = fake_dac(|_| {});
            assert_eq!(lower_by(&s, 6.0, floor).unwrap(), Lowered::By(0.0));
            assert_eq!(setting_writes(&mock), [], "floor {floor}");
        }
    }

    #[test]
    fn lower_by_in_dac_mode_answers_without_writing() {
        for (muted, answer) in [(false, Lowered::Fixed), (true, Lowered::Muted)] {
            let (mock, s) = fake_dac(|w| {
                w[10] = u32::from(muted);
                w[25] = dac_word();
            });
            assert_eq!(lower_by(&s, 6.0, -99.0).unwrap(), answer, "muted {muted}");
            assert_eq!(setting_writes(&mock), [], "muted {muted}");
        }
        // Preamp mode lowers (and keeps mute), so the fake does see writes.
        let (mock, s) = fake_dac(|w| w[10] = 1);
        assert_eq!(lower_by(&s, 6.0, -99.0).unwrap(), Lowered::By(6.0));
        assert_eq!(
            setting_writes(&mock),
            [(id::VOLUME, raw_db(-36.0)), (id::MUTE, 1)]
        );
    }

    #[test]
    fn dac_mode_answers_the_hold_without_lowering() {
        let mut words = [0u32; 49];
        assert_eq!(fixed_level(&Settings::from_words(&words).unwrap()), None);
        let mut s = Settings::from_words(&words).unwrap();
        s.decode_mode = DecodeMode::Dac;
        assert_eq!(fixed_level(&s), Some(Lowered::Fixed));
        words[10] = 1;
        let mut s = Settings::from_words(&words).unwrap();
        s.decode_mode = DecodeMode::Dac;
        assert_eq!(fixed_level(&s), Some(Lowered::Muted));
    }

    #[test]
    fn loud_settings_mute_first_only_when_unmuted() {
        let mut words = [0u32; 49];
        let unmuted = Settings::from_words(&words).unwrap();
        words[10] = 1;
        let muted = Settings::from_words(&words).unwrap();
        let dac = DecodeMode::Dac.raw();
        let high = OutputLevel::High.raw();
        assert!(mute_first(Setting::DecodeMode, dac, &unmuted).is_some());
        assert!(mute_first(Setting::OutputLevel, high, &unmuted).is_some());
        assert_eq!(mute_first(Setting::DecodeMode, dac, &muted), None);
        assert_eq!(mute_first(Setting::OutputLevel, high, &muted), None);
        // Back to preamp or low level is quieter: no mute.
        assert_eq!(
            mute_first(Setting::DecodeMode, DecodeMode::Preamp.raw(), &unmuted),
            None
        );
        assert_eq!(
            mute_first(Setting::OutputLevel, OutputLevel::Low.raw(), &unmuted),
            None
        );
    }

    fn saved() -> Limits {
        Limits {
            floor_db: -60.0,
            ceiling_db: -10.0,
            jump_limit: true,
            max_jump_db: 3.0,
        }
    }

    #[test]
    fn markers_keep_the_jump_limit() {
        let off = Limits {
            jump_limit: false,
            ..saved()
        };
        let l = changed_limits(
            Some(off),
            LimitsChange::Markers {
                floor_db: -70.0,
                ceiling_db: -15.0,
            },
        )
        .unwrap();
        assert_eq!((l.floor_db, l.ceiling_db), (-70.0, -15.0));
        assert_eq!((l.jump_limit, l.max_jump_db), (false, 3.0));
    }

    #[test]
    fn jump_changes_keep_the_markers_and_the_number() {
        let off = changed_limits(Some(saved()), LimitsChange::JumpOff).unwrap();
        assert_eq!(off.max_raise(), None);
        assert_eq!((off.ceiling_db, off.max_jump_db), (-10.0, 3.0));
        let on = changed_limits(Some(off), LimitsChange::JumpOn(off.max_jump_db)).unwrap();
        assert_eq!(on.max_raise(), Some(3.0));
        let snapped = changed_limits(Some(on), LimitsChange::JumpOn(12.3)).unwrap();
        assert_eq!(snapped.max_raise(), Some(12.5));
        let held = changed_limits(Some(on), LimitsChange::JumpOn(90.0)).unwrap();
        assert_eq!(held.max_raise(), Some(30.0));
    }

    #[test]
    fn before_the_first_connection_only_markers_apply() {
        assert_eq!(changed_limits(None, LimitsChange::JumpOff), None);
        assert_eq!(changed_limits(None, LimitsChange::JumpOn(3.0)), None);
        let l = changed_limits(
            None,
            LimitsChange::Markers {
                floor_db: -70.0,
                ceiling_db: -30.0,
            },
        )
        .unwrap();
        assert_eq!(l.max_raise(), Some(guard::MAX_JUMP_DB));
    }
}
