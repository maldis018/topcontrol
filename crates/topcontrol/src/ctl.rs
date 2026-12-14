//! Audio controller thread (Linux, macOS, Windows): watches the default
//! output and the E50 II's OS-level volume through an [`OsAudio`] backend
//! (PulseAudio, CoreAudio or WASAPI), takes the volume keys over through a
//! [`VolumeKeys`] grabber only while the E50 II is the default output (and
//! the preference is on), and, only if the user turns it on, holds the
//! E50 II's OS volume at 100%.
//!
//! Hearing safety: the OS volume is never raised before the DAC has been
//! lowered by at least the same amount, confirmed by a fresh snapshot
//! (`device::Cmd::LowerBy`). If that fails, the OS volume is left alone and
//! the app warns. In DAC mode the level is fixed and can't be lowered, so
//! the hold waits for preamp mode instead (or, if the user chose it, pauses
//! and leaves the volume keys to the desktop).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::Duration;

use anyhow::{Result, anyhow};
use tracing::{info, warn};

use crate::config::Prefs;
use crate::{AudioState, device};

#[cfg(test)]
mod fake;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Mute,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    Pressed,
    Repeated,
}

/// What a key grabber does with one OS key event (macOS and Windows).
#[cfg_attr(target_os = "linux", allow(dead_code))]
#[derive(Debug, PartialEq, Eq)]
pub enum Decoded {
    /// Not a volume key: pass it on.
    Other,
    /// A volume key going up: swallow it while taken, report nothing.
    Release,
    Press(Key, Press),
}

/// The E50 II's OS-level output volume.
#[derive(Debug, Clone, PartialEq)]
pub struct OsVolume {
    /// Backend handle: a PulseAudio sink index or a CoreAudio device id
    /// (the Windows backend keeps its own and ignores this).
    pub id: u32,
    pub name: String,
    pub percent: f64,
    /// Loudest channel (the master on Windows), in dB below the top of its
    /// range.
    pub max_db: f64,
    pub at_norm: bool,
}

/// One connection to the OS audio system. Changes arrive as `Msg::Os` on
/// the sender given to [`Connect`]; a broken connection, or one that must
/// be rebuilt (devices came or went), sends `Msg::OsLost`.
pub trait OsAudio {
    /// Name of the default output, and whether it is the E50 II.
    fn default_output(&mut self) -> Result<(String, bool)>;
    /// The E50 II's OS volume. `Ok(None)`: not present. An `Err` that is
    /// [`NoVolume`]: present, but the OS has no volume control for it.
    fn e50(&mut self) -> Result<Option<OsVolume>>;
    /// Put it at 100% and read it back.
    fn set_norm(&mut self, v: &OsVolume) -> Result<OsVolume>;
    /// Set it to `max_db` below the top of its range (0 or less) and read
    /// it back. Backends round down where they must round.
    fn set_db(&mut self, v: &OsVolume, max_db: f64) -> Result<OsVolume>;
}

pub trait VolumeKeys: Send {
    fn take_over(&mut self) -> Result<()>;
    fn release(&mut self) -> Result<()>;
    fn is_taken(&self) -> bool;
    /// Start forwarding presses (called once, after the first take_over).
    fn listen(&mut self, tx: Sender<(Key, Press)>) -> Result<()>;
    fn describe(&self) -> String;
    /// Who owns the keys when we don't: "Plasma", "macOS" or "Windows".
    fn desktop(&self) -> &'static str;
}

/// Connects (and reconnects) to the OS audio system.
pub type Connect = Box<dyn FnMut(Sender<Msg>) -> Result<Box<dyn OsAudio>> + Send>;

/// The OS has no volume control for the E50 II.
#[derive(Debug)]
pub struct NoVolume;

impl std::fmt::Display for NoVolume {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the OS has no volume control for the E50 II")
    }
}

impl std::error::Error for NoVolume {}

/// Taking the keys needs a permission the user grants in the OS's settings
/// (macOS: Accessibility). The controller then retries by itself every
/// [`KEYS_RETRY`], so the keys work as soon as it is granted.
#[derive(Debug)]
pub struct NeedsPermission(pub String);

impl std::fmt::Display for NeedsPermission {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NeedsPermission {}

/// How often to retry taking the keys while a permission is missing.
const KEYS_RETRY: Duration = Duration::from_secs(3);

/// Keys that can't be taken (Linux without kglobalaccel); `why` is shown.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub struct NoKeys {
    pub desktop: &'static str,
    pub why: String,
}

impl VolumeKeys for NoKeys {
    fn take_over(&mut self) -> Result<()> {
        Err(anyhow!("{}", self.why))
    }
    fn release(&mut self) -> Result<()> {
        Ok(())
    }
    fn is_taken(&self) -> bool {
        false
    }
    fn listen(&mut self, _: Sender<(Key, Press)>) -> Result<()> {
        Ok(())
    }
    fn describe(&self) -> String {
        self.why.clone()
    }
    fn desktop(&self) -> &'static str {
        self.desktop
    }
}

/// Set when the app is quitting: never take the keys after this.
pub static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);

pub enum Msg {
    /// An OS audio event: re-evaluate.
    Os,
    /// The OS audio connection broke or must be rebuilt: reconnect.
    OsLost(String),
    Prefs(Prefs),
    /// The DAC's link, mode or mute changed: whether it is in DAC mode
    /// (level fixed), re-checked at once.
    DacFixed(bool),
    /// Release the keys and stop; reply when done.
    Shutdown(Sender<()>),
}

#[derive(Clone)]
pub struct Handle {
    tx: Sender<Msg>,
}

impl Handle {
    pub fn prefs(&self, p: Prefs) {
        let _ = self.tx.send(Msg::Prefs(p));
    }

    pub fn dac_fixed(&self, fixed: bool) {
        let _ = self.tx.send(Msg::DacFixed(fixed));
    }

    /// Release the keys; waits up to `timeout`.
    pub fn shutdown(&self, timeout: Duration) {
        let (tx, rx) = channel();
        if self.tx.send(Msg::Shutdown(tx)).is_ok() {
            let _ = rx.recv_timeout(timeout);
        }
    }
}

pub fn spawn(
    prefs: Prefs,
    dev: device::Handle,
    keys: Box<dyn VolumeKeys>,
    connect: Connect,
    on_state: impl Fn(&AudioState) + Send + 'static,
) -> Result<Handle> {
    let (tx, rx) = channel();
    let (key_tx, key_rx) = channel();
    let dev_keys = dev.clone();
    thread::Builder::new()
        .name("key-presses".into())
        .spawn(move || {
            for (k, press) in key_rx {
                info!(?k, ?press, "volume key");
                match (k, press) {
                    (Key::Up, _) => dev_keys.send(device::Cmd::Step(1)),
                    (Key::Down, _) => dev_keys.send(device::Cmd::Step(-1)),
                    (Key::Mute, Press::Pressed) => dev_keys.send(device::Cmd::ToggleMute),
                    (Key::Mute, Press::Repeated) => {}
                }
            }
        })?;
    let tx2 = tx.clone();
    thread::Builder::new()
        .name("audio-ctl".into())
        .spawn(move || {
            let mut c = Ctl {
                rx,
                tx: tx2,
                prefs,
                dev,
                keys,
                connect,
                key_tx,
                listening: false,
                dac_fixed: false,
                lower_timeout: Duration::from_secs(15),
                state: AudioState::default(),
                on_state: Box::new(on_state),
            };
            c.run();
        })?;
    Ok(Handle { tx })
}

struct Ctl {
    rx: Receiver<Msg>,
    tx: Sender<Msg>,
    prefs: Prefs,
    dev: device::Handle,
    keys: Box<dyn VolumeKeys>,
    connect: Connect,
    key_tx: Sender<(Key, Press)>,
    listening: bool,
    /// The DAC is in DAC mode: its level is fixed and can't be lowered.
    dac_fixed: bool,
    /// How long to wait for the DAC to confirm it was lowered.
    lower_timeout: Duration,
    state: AudioState,
    on_state: Box<dyn Fn(&AudioState) + Send>,
}

impl Ctl {
    fn run(&mut self) {
        loop {
            let mut os = match (self.connect)(self.tx.clone()) {
                Ok(c) => c,
                Err(e) => {
                    warn!("OS audio: {e:#}");
                    self.state.hold = format!("OS audio not reachable: {e:#}");
                    self.release_keys();
                    (self.on_state)(&self.state);
                    match self.wait(Duration::from_secs(3)) {
                        Some(true) => return,
                        _ => continue,
                    }
                }
            };
            loop {
                let before = self.state.clone();
                if let Err(e) = self.evaluate(os.as_mut()) {
                    warn!("audio: {e:#}");
                    self.state.hold = format!("error: {e:#}");
                }
                if self.state != before {
                    (self.on_state)(&self.state);
                }
                // Wait for the next event, then let a burst settle. While the
                // keys wait for a permission, re-check now and then too.
                let next = if self.state.keys_permission {
                    match self.rx.recv_timeout(KEYS_RETRY) {
                        Err(RecvTimeoutError::Timeout) => Ok(Msg::Os),
                        other => other.map_err(|_| ()),
                    }
                } else {
                    self.rx.recv().map_err(|_| ())
                };
                match next {
                    Ok(first) => {
                        let mut batch = vec![first];
                        while let Ok(m) = self.rx.recv_timeout(Duration::from_millis(30)) {
                            batch.push(m);
                        }
                        let mut lost = false;
                        for m in batch {
                            match m {
                                Msg::Shutdown(reply) => {
                                    self.release_keys();
                                    let _ = reply.send(());
                                    return;
                                }
                                Msg::Prefs(p) => self.prefs = p,
                                Msg::DacFixed(f) => self.dac_fixed = f,
                                Msg::OsLost(why) => {
                                    info!("OS audio: {why}; reconnecting");
                                    lost = true;
                                }
                                Msg::Os => {}
                            }
                        }
                        if lost {
                            break;
                        }
                    }
                    Err(_) => return,
                }
            }
        }
    }

    /// Sleep for `d` while handling messages. `Some(true)` means shut down.
    fn wait(&mut self, d: Duration) -> Option<bool> {
        match self.rx.recv_timeout(d) {
            Ok(Msg::Shutdown(reply)) => {
                self.release_keys();
                let _ = reply.send(());
                Some(true)
            }
            Ok(Msg::Prefs(p)) => {
                self.prefs = p;
                Some(false)
            }
            Ok(Msg::DacFixed(f)) => {
                self.dac_fixed = f;
                Some(false)
            }
            Ok(_) | Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => Some(true),
        }
    }

    fn release_keys(&mut self) {
        if self.keys.is_taken() {
            match self.keys.release() {
                Ok(()) => info!("volume keys given back to {}", self.keys.desktop()),
                Err(e) => warn!("releasing volume keys: {e:#}"),
            }
        }
        self.state.keys_taken = self.keys.is_taken();
    }

    fn evaluate(&mut self, os: &mut dyn OsAudio) -> Result<()> {
        let (default, is_e50) = os.default_output()?;
        if is_e50 != self.state.default_is_e50 {
            info!(%default, is_e50, "default output");
        }
        self.state.default_is_e50 = is_e50;

        // In DAC mode, if the user chose it, the keys go back to the desktop
        // for the OS volume and the hold pauses.
        let os_in_dac =
            self.dac_fixed && self.prefs.hold_os_volume && self.prefs.dac_mode_os_volume;
        // Keys follow the default output.
        let want =
            is_e50 && self.prefs.volume_keys && !os_in_dac && !SHUTTING_DOWN.load(Ordering::SeqCst);
        let mut failed = None;
        let mut permission = false;
        if want && !self.keys.is_taken() {
            match self.keys.take_over() {
                Ok(()) => info!("volume keys taken over: {}", self.keys.describe()),
                Err(e) => {
                    permission = e.is::<NeedsPermission>();
                    // Retried every few seconds: log it once.
                    if !(permission && self.state.keys_permission) {
                        warn!("taking volume keys: {e:#}");
                    }
                    failed = Some(format!("{e:#}"));
                }
            }
        }
        self.state.keys_permission = permission;
        if self.keys.is_taken() && !self.listening {
            match self.keys.listen(self.key_tx.clone()) {
                Ok(()) => self.listening = true,
                Err(e) => warn!("listening for volume keys: {e:#}"),
            }
        }
        if !want && self.keys.is_taken() {
            self.release_keys();
        }
        self.state.keys_taken = self.keys.is_taken();
        let desktop = self.keys.desktop();
        self.state.keys = if self.keys.is_taken() {
            "Volume keys: controlling the DAC.".into()
        } else if !self.prefs.volume_keys {
            format!("Volume keys: off ({desktop} controls the OS volume).")
        } else if !is_e50 {
            format!("Volume keys: {desktop} (the E50 II is not the default output).")
        } else if os_in_dac {
            format!("Volume keys: {desktop}, for the OS volume (the DAC is in DAC mode).")
        } else if let Some(why) = failed {
            format!("Volume keys: {desktop} (taking them over failed: {why}).")
        } else {
            format!("Volume keys: {desktop} (taking them over failed; see the log).")
        };

        let e50 = match os.e50() {
            Ok(Some(v)) => v,
            Ok(None) => {
                self.state.e50_os = None;
                self.state.hold = "E50 II output not found.".into();
                self.state.warning.clear();
                return Ok(());
            }
            Err(e) if e.is::<NoVolume>() => {
                self.state.e50_os = None;
                self.state.hold = "The OS has no volume control for the E50 II, so there is nothing to hold: the DAC sets the level.".into();
                self.state.warning.clear();
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        self.state.e50_os = Some((e50.percent, e50.max_db));
        self.state.notice.clear();
        let deficit = -e50.max_db;
        let plan = hold_plan(self.prefs.hold_os_volume, os_in_dac, e50.at_norm, deficit);
        let lower_dac_by = match plan {
            Hold::Off => {
                self.state.hold = format!(
                    "E50 II OS volume {:.0}% ({:.1} dB). Hold off.",
                    e50.percent, e50.max_db
                );
                self.state.warning.clear();
                return Ok(());
            }
            Hold::Paused => {
                self.state.hold = format!(
                    "DAC mode: hold paused, the volume keys set the OS volume ({:.0}%). Back in preamp mode, the DAC is lowered first, then the OS volume goes back to 100%.",
                    e50.percent
                );
                self.state.warning.clear();
                return Ok(());
            }
            Hold::AtNorm => {
                self.state.hold = "Holding the E50 II's OS volume at 100%.".into();
                self.state.warning.clear();
                return Ok(());
            }
            Hold::Restore { lower_dac_by } => lower_dac_by,
        };
        info!(
            pct = e50.percent,
            db = e50.max_db,
            "E50 II OS volume is off 100%"
        );
        let mut lowered = None;
        if let Some(db) = lower_dac_by {
            // Raising the OS volume: lower the DAC by at least as much first.
            let (rtx, rrx) = channel();
            self.dev.send(device::Cmd::LowerBy(db, rtx));
            let failed = match rrx.recv_timeout(self.lower_timeout) {
                Ok(Ok(device::Lowered::Fixed)) => {
                    // Expected in DAC mode, so a notice, not a warning.
                    self.state.hold = format!(
                        "DAC mode: OS volume left at {:.0}%. The DAC's level is fixed, so it can't be lowered first; mute the DAC, or switch to preamp mode, and the hold puts it back to 100%.",
                        e50.percent
                    );
                    self.state.notice = format!(
                        "The OS volume is at {:.0}%, not 100%. In DAC mode the hold can only raise it while the DAC is muted: mute, then unmute.",
                        e50.percent
                    );
                    self.state.warning.clear();
                    return Ok(());
                }
                Ok(Ok(l)) => {
                    lowered = Some(l);
                    None
                }
                Ok(Err(e)) => Some(format!("{e:#}")),
                Err(_) => Some("timed out".into()),
            };
            if let Some(why) = failed {
                self.state.hold = format!("Not holding: couldn't lower the DAC first ({why}).");
                self.state.warning = format!(
                    "OS-volume hold is on but the OS volume was left at {:.0}%: {why}",
                    e50.percent
                );
                return Ok(());
            }
            // The user's floor stopped the DAC short: raise the OS volume
            // only by what the DAC really came down.
            if let Some(device::Lowered::By(got)) = lowered
                && got + 0.01 < db
            {
                return self.raise_by(os, &e50, got);
            }
        }
        let after = os.set_norm(&e50)?;
        info!(pct = after.percent, "E50 II OS volume put back to 100%");
        self.state.e50_os = Some((after.percent, after.max_db));
        if after.at_norm {
            self.state.hold = match lowered {
                Some(device::Lowered::Muted) => format!(
                    "Holding at 100% (put back from {:.0}% while the DAC was muted in DAC mode).",
                    e50.percent
                ),
                Some(_) => format!(
                    "Holding at 100% (put back from {:.0}%; the DAC was lowered by {deficit:.1} dB first).",
                    e50.percent
                ),
                None => format!("Holding at 100% (lowered from {:.0}%).", e50.percent),
            };
            self.state.warning.clear();
        } else {
            self.state.hold = format!("Hold failed: still {:.0}%.", after.percent);
            self.state.warning = self.state.hold.clone();
        }
        Ok(())
    }
}

impl Ctl {
    /// The floor stopped the DAC after `got` dB: raise the OS volume by no
    /// more than that, so the level never goes up.
    fn raise_by(&mut self, os: &mut dyn OsAudio, e50: &OsVolume, got: f64) -> Result<()> {
        self.state.warning.clear();
        if got < 0.01 {
            self.state.hold = format!(
                "At your floor: the DAC can't go lower, so the OS volume stays at {:.0}%.",
                e50.percent
            );
            return Ok(());
        }
        let target = (e50.max_db + got).min(0.0);
        let after = os.set_db(e50, target)?;
        info!(
            from = e50.max_db,
            to = after.max_db,
            "E50 II OS volume raised only as far as the DAC came down"
        );
        self.state.e50_os = Some((after.percent, after.max_db));
        if after.max_db > target + RAISE_SLACK_DB {
            // The OS rounded up: put it back rather than end up louder.
            let back = os.set_db(e50, e50.max_db)?;
            self.state.e50_os = Some((back.percent, back.max_db));
            self.state.hold = format!(
                "At your floor: the OS volume couldn't be set to match the DAC, so it was left at {:.0}%.",
                back.percent
            );
        } else {
            self.state.hold = format!(
                "At your floor: the DAC came down {got:.1} dB, so the OS volume went up only that much, to {:.0}%.",
                after.percent
            );
        }
        Ok(())
    }
}

/// How far above the asked level an OS may round the volume when the hold
/// raises it only partly (dB).
const RAISE_SLACK_DB: f64 = 0.25;

/// What the hold does with the E50 II's OS volume.
#[derive(Debug, PartialEq)]
enum Hold {
    Off,
    /// DAC mode, and the user gave the OS volume to the volume keys.
    Paused,
    AtNorm,
    /// Put the OS volume back to 100%, first lowering the DAC by this many
    /// dB if that raises it. In DAC mode the device thread answers instead
    /// (`device::Lowered`): raise only while muted.
    Restore {
        lower_dac_by: Option<f64>,
    },
}

/// `deficit` is how far the OS volume is below 100%, in dB (negative when
/// above). Hearing safety: never plan a raise without lowering the DAC.
fn hold_plan(hold: bool, os_in_dac: bool, at_norm: bool, deficit: f64) -> Hold {
    if !hold {
        Hold::Off
    } else if os_in_dac {
        Hold::Paused
    } else if at_norm {
        Hold::AtNorm
    } else if deficit <= 0.0 {
        Hold::Restore { lower_dac_by: None }
    } else {
        Hold::Restore {
            lower_dac_by: Some(deficit),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::fake::{FakeAudio, FakeKeys, World};
    use super::*;

    fn ctl(prefs: Prefs) -> Ctl {
        let (tx, rx) = channel();
        let (key_tx, _key_rx) = channel();
        let (dev, _dev_rx) = device::Handle::for_test();
        Ctl {
            rx,
            tx,
            prefs,
            dev,
            keys: Box::new(FakeKeys::default()),
            connect: Box::new(|_| unreachable!("tests call evaluate directly")),
            key_tx,
            listening: false,
            dac_fixed: false,
            lower_timeout: Duration::from_secs(15),
            state: AudioState::default(),
            on_state: Box::new(|_| {}),
        }
    }

    fn world(default_is_e50: bool, e50: Option<OsVolume>, no_volume: bool) -> Arc<Mutex<World>> {
        Arc::new(Mutex::new(World {
            default_is_e50,
            e50,
            no_volume,
            set_norm_calls: 0,
            set_db_calls: vec![],
        }))
    }

    fn vol(pct: f64, db: f64) -> OsVolume {
        OsVolume {
            id: 1,
            name: "e50".into(),
            percent: pct,
            max_db: db,
            at_norm: pct == 100.0,
        }
    }

    fn hold() -> Prefs {
        Prefs {
            hold_os_volume: true,
            ..Prefs::default()
        }
    }

    #[test]
    fn keys_follow_the_default_output() {
        let w = world(true, Some(vol(100.0, 0.0)), false);
        let mut a = FakeAudio(w.clone());
        let mut c = ctl(Prefs::default());
        c.evaluate(&mut a).unwrap();
        assert!(c.state.keys_taken);
        w.lock().unwrap().default_is_e50 = false;
        c.evaluate(&mut a).unwrap();
        assert!(!c.state.keys_taken);
        assert!(c.state.keys.contains("Desktop"), "{}", c.state.keys);
    }

    #[test]
    fn a_missing_permission_is_retried_until_granted() {
        let w = world(true, Some(vol(100.0, 0.0)), false);
        let mut a = FakeAudio(w);
        let missing = Arc::new(Mutex::new(true));
        let mut c = ctl(Prefs::default());
        c.keys = Box::new(FakeKeys {
            taken: false,
            permission_missing: missing.clone(),
        });
        c.evaluate(&mut a).unwrap();
        assert!(!c.state.keys_taken);
        assert!(
            c.state.keys_permission,
            "the retry and the button need this"
        );
        assert!(c.state.keys.contains("grant it"), "{}", c.state.keys);
        *missing.lock().unwrap() = false;
        c.evaluate(&mut a).unwrap();
        assert!(c.state.keys_taken);
        assert!(!c.state.keys_permission);
    }

    #[test]
    fn hold_off_never_touches_the_os_volume() {
        let w = world(true, Some(vol(40.0, -24.0)), false);
        let mut c = ctl(Prefs {
            hold_os_volume: false,
            ..Prefs::default()
        });
        c.evaluate(&mut FakeAudio(w.clone())).unwrap();
        assert_eq!(w.lock().unwrap().set_norm_calls, 0);
    }

    #[test]
    fn no_os_volume_is_reported_not_an_error() {
        let w = world(true, Some(vol(100.0, 0.0)), true);
        let mut c = ctl(hold());
        c.evaluate(&mut FakeAudio(w.clone())).unwrap();
        assert!(c.state.warning.is_empty());
        assert!(
            c.state.hold.contains("no volume control"),
            "{}",
            c.state.hold
        );
        assert_eq!(w.lock().unwrap().set_norm_calls, 0);
    }

    #[test]
    fn lowering_the_os_volume_needs_no_dac_step() {
        // Above 100% (positive dB): straight to set_norm, no LowerBy.
        let w = world(true, Some(vol(120.0, 4.0)), false);
        let mut c = ctl(hold());
        c.evaluate(&mut FakeAudio(w.clone())).unwrap();
        assert_eq!(w.lock().unwrap().set_norm_calls, 1);
        assert!(
            c.state.hold.starts_with("Holding at 100%"),
            "{}",
            c.state.hold
        );
    }

    #[test]
    fn at_the_floor_the_os_volume_rises_only_as_far_as_the_dac_fell() {
        // The OS volume is 6 dB down; the floor let the DAC come down 2.
        let w = world(true, Some(vol(50.0, -6.0)), false);
        let mut c = ctl(hold());
        c.dev = device::Handle::answering_lower_by(device::Lowered::By(2.0));
        c.evaluate(&mut FakeAudio(w.clone())).unwrap();
        let w = w.lock().unwrap();
        assert_eq!(w.set_norm_calls, 0, "never back to 100%");
        assert_eq!(w.set_db_calls, [-4.0]);
        assert!(
            c.state.hold.starts_with("At your floor"),
            "{}",
            c.state.hold
        );
        assert!(c.state.warning.is_empty());
    }

    #[test]
    fn at_the_floor_with_no_room_the_os_volume_stays() {
        let w = world(true, Some(vol(50.0, -6.0)), false);
        let mut c = ctl(hold());
        c.dev = device::Handle::answering_lower_by(device::Lowered::By(0.0));
        c.evaluate(&mut FakeAudio(w.clone())).unwrap();
        let w = w.lock().unwrap();
        assert_eq!((w.set_norm_calls, w.set_db_calls.len()), (0, 0));
        assert!(c.state.hold.contains("stays at 50%"), "{}", c.state.hold);
    }

    #[test]
    fn the_full_amount_still_goes_back_to_100() {
        let w = world(true, Some(vol(50.0, -6.0)), false);
        let mut c = ctl(hold());
        c.dev = device::Handle::answering_lower_by(device::Lowered::By(6.0));
        c.evaluate(&mut FakeAudio(w.clone())).unwrap();
        assert_eq!(w.lock().unwrap().set_norm_calls, 1);
    }

    #[test]
    fn a_raise_waits_for_the_dac_and_gives_up_without_it() {
        // Below 100%: the DAC must be lowered first. Nothing answers the
        // fake device's LowerBy, so the OS volume must stay where it is.
        let w = world(true, Some(vol(50.0, -6.0)), false);
        let mut c = ctl(hold());
        c.lower_timeout = Duration::from_millis(50);
        c.evaluate(&mut FakeAudio(w.clone())).unwrap();
        assert_eq!(w.lock().unwrap().set_norm_calls, 0);
        assert!(
            c.state.warning.contains("left at 50%"),
            "{}",
            c.state.warning
        );
    }

    #[test]
    fn a_raise_always_asks_the_dac_first() {
        // Also in DAC mode: the device thread answers Fixed or Muted.
        assert_eq!(
            hold_plan(true, false, false, 2.7),
            Hold::Restore {
                lower_dac_by: Some(2.7)
            }
        );
        // Above 100%, lowering the OS volume is always safe.
        assert_eq!(
            hold_plan(true, false, false, -1.0),
            Hold::Restore { lower_dac_by: None }
        );
        assert_eq!(hold_plan(true, false, true, 0.0), Hold::AtNorm);
    }

    #[test]
    fn the_sub_option_pauses_the_hold_and_off_wins() {
        assert_eq!(hold_plan(true, true, false, 2.7), Hold::Paused);
        assert_eq!(hold_plan(true, true, false, -1.0), Hold::Paused);
        assert_eq!(hold_plan(false, true, false, 2.7), Hold::Off);
    }
}
