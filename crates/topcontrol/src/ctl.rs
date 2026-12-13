//! Audio controller thread (Linux): watches the default output and the
//! E50 II sink over PipeWire's PulseAudio server, takes the volume keys
//! over only while the E50 II is the default output (and the preference is
//! on), and, only if the user turns it on, holds the E50 II sink's OS
//! volume at 100%.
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

use anyhow::{Context, Result, anyhow};
use pulseaudio::protocol::Volume as PaVolume;
use tracing::{info, warn};

use crate::audio::{self, Conn};
use crate::config::Prefs;
use crate::keys::{self, KGlobalAccel};
use crate::{AudioState, device};

/// Set when the app is quitting: never take the keys after this.
pub static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);

pub enum Msg {
    /// A sink or server event: re-evaluate.
    Pa,
    PaLost(String),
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
    on_state: impl Fn(&AudioState) + Send + 'static,
) -> Result<Handle> {
    let (tx, rx) = channel();
    let kga = KGlobalAccel::new().context("D-Bus session bus for kglobalaccel")?;
    let (key_tx, key_rx) = channel();
    let dev_keys = dev.clone();
    thread::Builder::new()
        .name("key-presses".into())
        .spawn(move || {
            for (k, press) in key_rx {
                info!(?k, ?press, "volume key");
                match (k, press) {
                    (keys::Key::Up, _) => dev_keys.send(device::Cmd::Step(1)),
                    (keys::Key::Down, _) => dev_keys.send(device::Cmd::Step(-1)),
                    (keys::Key::Mute, keys::Press::Pressed) => {
                        dev_keys.send(device::Cmd::ToggleMute)
                    }
                    (keys::Key::Mute, keys::Press::Repeated) => {}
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
                kga,
                key_tx,
                listening: false,
                dac_fixed: false,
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
    kga: KGlobalAccel,
    key_tx: Sender<(keys::Key, keys::Press)>,
    listening: bool,
    /// The DAC is in DAC mode: its level is fixed and can't be lowered.
    dac_fixed: bool,
    state: AudioState,
    on_state: Box<dyn Fn(&AudioState) + Send>,
}

impl Ctl {
    fn run(&mut self) {
        loop {
            let mut cmd = match self.connect() {
                Ok(c) => c,
                Err(e) => {
                    warn!("PulseAudio: {e:#}");
                    self.state.hold = format!("PulseAudio not reachable: {e:#}");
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
                if let Err(e) = self.evaluate(&mut cmd) {
                    warn!("audio: {e:#}");
                    self.state.hold = format!("error: {e:#}");
                }
                if self.state != before {
                    (self.on_state)(&self.state);
                }
                // Wait for the next event, then let a burst settle.
                match self.rx.recv() {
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
                                Msg::PaLost(why) => {
                                    warn!("PulseAudio event stream: {why}");
                                    lost = true;
                                }
                                Msg::Pa => {}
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

    fn connect(&mut self) -> Result<Conn> {
        let cmd = Conn::connect("topcontrol").context("command connection")?;
        let mut events = Conn::connect("topcontrol events")
            .context("event connection")?
            .subscribe()?;
        let tx = self.tx.clone();
        thread::Builder::new()
            .name("pa-events".into())
            .spawn(move || {
                loop {
                    match events.next() {
                        Ok(_) => {
                            if tx.send(Msg::Pa).is_err() {
                                return;
                            }
                        }
                        Err(e) => {
                            let _ = tx.send(Msg::PaLost(format!("{e:#}")));
                            return;
                        }
                    }
                }
            })?;
        Ok(cmd)
    }

    fn release_keys(&mut self) {
        if self.kga.is_taken() {
            match self.kga.release() {
                Ok(()) => info!("volume keys given back to Plasma"),
                Err(e) => warn!("releasing volume keys: {e:#}"),
            }
        }
        self.state.keys_taken = self.kga.is_taken();
    }

    fn evaluate(&mut self, cmd: &mut Conn) -> Result<()> {
        let default = cmd.default_sink_name()?.unwrap_or_default();
        let def_sink = if default.is_empty() {
            None
        } else {
            cmd.sink(&default).ok()
        };
        let is_e50 = def_sink.as_ref().is_some_and(|s| s.is_e50);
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
        if want && !self.kga.is_taken() {
            match self.kga.take_over() {
                Ok(()) => info!("volume keys taken over: {}", self.kga.describe()),
                Err(e) => warn!("taking volume keys: {e:#}"),
            }
            if self.kga.is_taken() && !self.listening {
                match self.kga.listen(self.key_tx.clone()) {
                    Ok(()) => self.listening = true,
                    Err(e) => warn!("listening for volume keys: {e:#}"),
                }
            }
        } else if !want && self.kga.is_taken() {
            self.release_keys();
        }
        self.state.keys_taken = self.kga.is_taken();
        self.state.keys = if self.kga.is_taken() {
            "Volume keys: controlling the DAC.".into()
        } else if !self.prefs.volume_keys {
            "Volume keys: off (Plasma controls the OS volume).".into()
        } else if !is_e50 {
            "Volume keys: Plasma (the E50 II is not the default output).".into()
        } else if os_in_dac {
            "Volume keys: Plasma, for the OS volume (the DAC is in DAC mode).".into()
        } else {
            "Volume keys: Plasma (taking them over failed; see the log).".into()
        };

        let Some(e50) = find_e50(cmd)? else {
            self.state.e50_os = None;
            self.state.hold = "E50 II sink not found.".into();
            self.state.warning.clear();
            return Ok(());
        };
        self.state.e50_os = Some((e50.percent(), e50.max_db()));
        self.state.notice.clear();
        let deficit = -e50.max_db();
        let plan = hold_plan(self.prefs.hold_os_volume, os_in_dac, e50.at_norm(), deficit);
        let lower_dac_by = match plan {
            Hold::Off => {
                self.state.hold = format!(
                    "E50 II OS volume {:.0}% ({:.1} dB). Hold off.",
                    e50.percent(),
                    e50.max_db()
                );
                self.state.warning.clear();
                return Ok(());
            }
            Hold::Paused => {
                self.state.hold = format!(
                    "DAC mode: hold paused, the volume keys set the OS volume ({:.0}%). Back in preamp mode, the DAC is lowered first, then the OS volume goes back to 100%.",
                    e50.percent()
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
            pct = e50.percent(),
            db = e50.max_db(),
            "E50 II OS volume is off 100%"
        );
        let mut lowered = None;
        if let Some(db) = lower_dac_by {
            // Raising the OS volume: lower the DAC by at least as much first.
            let (rtx, rrx) = channel();
            self.dev.send(device::Cmd::LowerBy(db, rtx));
            let failed = match rrx.recv_timeout(Duration::from_secs(15)) {
                Ok(Ok(device::Lowered::Fixed)) => {
                    // Expected in DAC mode, so a notice, not a warning.
                    self.state.hold = format!(
                        "DAC mode: OS volume left at {:.0}%. The DAC's level is fixed, so it can't be lowered first; mute the DAC, or switch to preamp mode, and the hold puts it back to 100%.",
                        e50.percent()
                    );
                    self.state.notice = format!(
                        "The OS volume is at {:.0}%, not 100%. In DAC mode the hold can only raise it while the DAC is muted: mute, then unmute.",
                        e50.percent()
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
                    e50.percent()
                );
                return Ok(());
            }
        }
        cmd.set_sink_volume(e50.index, e50.channels, PaVolume::NORM)?;
        let after = cmd.sink(&e50.name)?;
        info!(pct = after.percent(), "E50 II OS volume put back to 100%");
        self.state.e50_os = Some((after.percent(), after.max_db()));
        if after.at_norm() {
            self.state.hold = match lowered {
                Some(device::Lowered::Muted) => format!(
                    "Holding at 100% (put back from {:.0}% while the DAC was muted in DAC mode).",
                    e50.percent()
                ),
                Some(_) => format!(
                    "Holding at 100% (put back from {:.0}%; the DAC was lowered by {deficit:.1} dB first).",
                    e50.percent()
                ),
                None => format!("Holding at 100% (lowered from {:.0}%).", e50.percent()),
            };
            self.state.warning.clear();
        } else {
            self.state.hold = format!("Hold failed: still {:.0}%.", after.percent());
            self.state.warning = self.state.hold.clone();
        }
        Ok(())
    }
}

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

fn find_e50(cmd: &mut Conn) -> Result<Option<audio::Sink>> {
    let sinks = cmd.sinks().map_err(|e| anyhow!("list sinks: {e:#}"))?;
    Ok(sinks.into_iter().find(|s| s.is_e50))
}

#[cfg(test)]
mod tests {
    use super::*;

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
