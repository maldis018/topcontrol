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
use topctl_proto::types::OutputLevel;
use topctl_proto::{Change, Event, Setting, Settings, Volume};
use tracing::{debug, info, warn};

use crate::scenes::{Field, Scene};
use topctl_device::volume::{self, Limit, Limits, Plan};

const TIMEOUT: Duration = Duration::from_secs(3);

/// Every DAC write the app makes goes through here, so the log at the
/// default level keeps a record of what was written and what came of it.
fn write(
    s: &Session,
    cur: &Settings,
    setting: Setting,
    value: i32,
    timeout: Duration,
) -> Result<topctl_device::WriteOutcome, GuardedError> {
    let r = guard::write(s, cur, setting, value, Some(guard::MAX_JUMP_DB), timeout);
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
    /// Lower the volume by at least this many dB, keeping mute as it was,
    /// and confirm with a fresh snapshot. Used before the OS volume is
    /// raised by the same amount.
    // Sent only by the Linux OS-volume hold (ctl.rs).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    LowerBy(f64, Sender<Result<()>>),
    Limits(Limits),
    StepSize(i32),
    /// logind: the system is about to sleep / has woken.
    // Sent by logind (Linux) and the Unix test socket only.
    #[cfg_attr(not(unix), allow(dead_code))]
    Sleep,
    #[cfg_attr(not(unix), allow(dead_code))]
    Wake,
    Quit,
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
    Change(Change),
    Snapshot(Box<Settings>),
    Lost(String),
}

#[derive(Clone)]
pub struct Handle {
    tx: Sender<Msg>,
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
                    Ok(Msg::Cmd(Cmd::Limits(l))) => {
                        self.state.limits = Some(l.normalized());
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
                        Event::Changed { change } => Msg::Change(change),
                        Event::Settings { settings } => Msg::Snapshot(settings),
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
                Msg::Change(c) => {
                    if let Some(st) = self.state.settings.as_mut()
                        && !apply_change(st, &c)
                    {
                        dirty = true;
                    }
                }
                Msg::Snapshot(st) => self.state.settings = Some(*st),
                Msg::Lost(why) => return Err(anyhow!(why)),
                Msg::Cmd(cmd) => {
                    match cmd {
                        Cmd::Quit => return Ok(Exit::Quit),
                        Cmd::Sleep => return Ok(Exit::Sleep),
                        // A session from before the sleep is stale: start over.
                        Cmd::Wake => return Err(anyhow!("system resumed; reconnecting")),
                        Cmd::Limits(l) => self.state.limits = Some(l.normalized()),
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
                            } else {
                                let r = write(s, &cur, setting, value, TIMEOUT);
                                self.note_result(&format!("{setting:?}"), r.map(|_| ()))?;
                            }
                        }
                        Cmd::ApplyScene(scene) => self.apply_scene(s, &scene)?,
                        Cmd::LowerBy(db, reply) => {
                            let r = lower_by(s, db);
                            if let Err(e) = &r {
                                self.state.set_note(
                                    format!("Couldn't lower the DAC for the OS-volume hold: {e:#}"),
                                    true,
                                );
                            }
                            let _ = reply.send(r);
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

    fn refresh(&mut self, s: &Session) -> Result<()> {
        self.state.settings = Some(s.get_settings(TIMEOUT)?);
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
            let r = write(s, &cur, Setting::Volume, i32::from(raw), TIMEOUT);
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
                guard::MAX_JUMP_DB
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
            match write(s, &cur, e.field.setting(), value, TIMEOUT) {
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
        let out = write(s, &cur, setting, flip(&cur), TIMEOUT)?;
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
fn lower_by(s: &Session, db: f64) -> Result<()> {
    let cur = s.get_settings(TIMEOUT)?;
    let target = volume::lowered_by(cur.volume, db)
        .ok_or_else(|| anyhow!("the DAC can't go {db:.1} dB below {}", cur.volume))?;
    info!(
        from = cur.volume.db(),
        to = target.db(),
        "lowering DAC before raising OS volume"
    );
    write(s, &cur, Setting::Volume, i32::from(target.raw()), TIMEOUT)?;
    if cur.muted {
        let now = s.get_settings(TIMEOUT)?;
        write(s, &now, Setting::Mute, 1, TIMEOUT)?;
    }
    let fresh = s.get_settings(TIMEOUT)?;
    if fresh.volume.db() > cur.volume.db() - db + 1e-9 {
        return Err(anyhow!(
            "DAC reads {} after lowering, expected {} or lower",
            fresh.volume,
            target
        ));
    }
    if cur.muted && !fresh.muted {
        return Err(anyhow!("DAC was muted but isn't after lowering"));
    }
    Ok(())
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
