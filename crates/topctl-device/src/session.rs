//! A live connection: handshake, 1 s heartbeat, a reader thread that
//! decodes and reassembles frames, and request helpers.
//!
//! Frames sent: the handshake, the heartbeat, allow-listed reads, and
//! validated [`Setting`] writes, each confirmed by echo and readback.

use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use topctl_proto::command::{HANDSHAKE_READ, RefusedError, SessionWrite, Setting, WriteError, id};
use topctl_proto::frame::{Frame, is_idle, to_hex};
use topctl_proto::{Event, Message, Reassembler, Request, Settings};
use tracing::{debug, trace, warn};

use crate::transport::{FrameReader, FrameWriter, GuardedBytes};

/// How long [`Session::get_settings`] waits for the first settings frame
/// before sending the request again. A full reply normally starts within
/// about 40 ms.
pub const SETTINGS_RETRY: Duration = Duration::from_millis(500);

#[derive(Debug, Clone)]
pub struct SessionConfig {
    pub heartbeat_interval: Duration,
    /// Send a real CRC instead of zero. Off by default, like the web app.
    pub crc: bool,
    /// Gap between handshake frames (the web app uses 100 ms).
    pub handshake_gap: Duration,
    /// Settle time after the handshake (the web app uses 250 ms).
    pub settle: Duration,
    /// How long to wait for the handshake reply.
    pub handshake_timeout: Duration,
    /// Skip the handshake and heartbeat entirely (passive listening).
    pub passive: bool,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            heartbeat_interval: Duration::from_secs(1),
            crc: false,
            handshake_gap: Duration::from_millis(100),
            settle: Duration::from_millis(250),
            handshake_timeout: Duration::from_millis(1500),
            passive: false,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("timed out waiting for {0}")]
    Timeout(&'static str),
    #[error("device connection lost: {0}")]
    Disconnected(String),
    #[error(transparent)]
    Refused(#[from] RefusedError),
    #[error(transparent)]
    Rejected(#[from] WriteError),
    #[error("write not confirmed: {0}")]
    Unverified(String),
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Result of a confirmed write.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct WriteOutcome {
    pub setting: Setting,
    pub before: i32,
    pub after: i32,
    /// False when the value was already set and nothing was sent.
    pub sent: bool,
}

/// What subscribers receive.
#[derive(Debug, Clone)]
pub enum Incoming {
    /// Every decoded (non-idle) frame, before reassembly. `at` is when the
    /// reader thread received it.
    Frame { frame: Frame, at: Instant },
    /// A complete message and its interpretation (`at`: its last frame).
    Message {
        message: Message,
        event: Event,
        at: Instant,
    },
    /// A report that failed to decode.
    BadReport {
        hex: String,
        error: String,
        at: Instant,
    },
}

/// Facts the device pushes on connect, collected as they arrive.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct ConnectInfo {
    pub hardware_version: Option<u32>,
    pub mcu_version: Option<u32>,
    pub device_id: Option<u32>,
    pub serial: Option<String>,
}

struct Shared {
    subscribers: Mutex<Vec<Sender<Incoming>>>,
    info: Mutex<ConnectInfo>,
    dead: Mutex<Option<String>>,
    stop: AtomicBool,
    idle_reports: AtomicU64,
}

pub struct Session {
    writer: Arc<Mutex<Box<dyn FrameWriter>>>,
    shared: Arc<Shared>,
    config: SessionConfig,
    heartbeat_stop: Option<Sender<()>>,
    threads: Vec<JoinHandle<()>>,
}

fn send(
    writer: &Mutex<Box<dyn FrameWriter>>,
    req: &Request,
    crc: bool,
) -> Result<(), SessionError> {
    let bytes = GuardedBytes::new(req, crc)?;
    trace!(tx = %to_hex(bytes.as_bytes()), "TX");
    writer.lock().expect("writer lock").write(&bytes)?;
    Ok(())
}

impl Session {
    /// Start the reader, run the handshake and start the heartbeat.
    pub fn open(
        reader: Box<dyn FrameReader>,
        writer: Box<dyn FrameWriter>,
        config: SessionConfig,
    ) -> Result<Self, SessionError> {
        Self::open_subscribed(reader, writer, config).map(|(s, _)| s)
    }

    /// As [`Session::open`], plus a subscription that also sees everything
    /// the device sends during the handshake.
    pub fn open_subscribed(
        reader: Box<dyn FrameReader>,
        writer: Box<dyn FrameWriter>,
        config: SessionConfig,
    ) -> Result<(Self, Receiver<Incoming>), SessionError> {
        let (tx, rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            subscribers: Mutex::new(vec![tx]),
            info: Mutex::new(ConnectInfo::default()),
            dead: Mutex::new(None),
            stop: AtomicBool::new(false),
            idle_reports: AtomicU64::new(0),
        });
        let mut session = Session {
            writer: Arc::new(Mutex::new(writer)),
            shared: shared.clone(),
            config,
            heartbeat_stop: None,
            threads: Vec::new(),
        };
        session
            .threads
            .push(thread::spawn(move || reader_loop(reader, &shared)));
        if !session.config.passive {
            session.handshake()?;
            session.start_heartbeat();
        }
        Ok((session, rx))
    }

    fn handshake(&mut self) -> Result<(), SessionError> {
        let rx = self.subscribe();
        let gap = self.config.handshake_gap;
        self.send(&Request::session(SessionWrite::ConnectState))?;
        thread::sleep(gap);
        self.send(&Request::session(SessionWrite::AgreementConfig))?;
        thread::sleep(gap);
        self.send(&Request::read(HANDSHAKE_READ)?)?;
        self.wait_for(&rx, self.config.handshake_timeout, "handshake reply", |m| {
            (m.cmd == HANDSHAKE_READ).then_some(())
        })?;
        thread::sleep(self.config.settle);
        debug!("handshake complete");
        Ok(())
    }

    fn start_heartbeat(&mut self) {
        let (tx, rx) = mpsc::channel::<()>();
        let writer = self.writer.clone();
        let shared = self.shared.clone();
        let interval = self.config.heartbeat_interval;
        let crc = self.config.crc;
        self.heartbeat_stop = Some(tx);
        self.threads.push(thread::spawn(move || {
            let req = Request::session(SessionWrite::Heartbeat);
            // Ends when the Session drops its sender (Disconnected).
            while let Err(RecvTimeoutError::Timeout) = rx.recv_timeout(interval) {
                if shared.stop.load(Ordering::Relaxed) {
                    break;
                }
                if let Err(e) = send(&writer, &req, crc) {
                    warn!("heartbeat failed: {e}");
                    *shared.dead.lock().expect("dead lock") = Some(e.to_string());
                    break;
                }
            }
        }));
    }

    /// Receive every frame and message from now on.
    pub fn subscribe(&self) -> Receiver<Incoming> {
        let (tx, rx) = mpsc::channel();
        self.shared
            .subscribers
            .lock()
            .expect("subscribers lock")
            .push(tx);
        rx
    }

    fn send(&self, req: &Request) -> Result<(), SessionError> {
        self.check_alive()?;
        send(&self.writer, req, self.config.crc)
    }

    fn check_alive(&self) -> Result<(), SessionError> {
        match self.shared.dead.lock().expect("dead lock").as_ref() {
            Some(reason) => Err(SessionError::Disconnected(reason.clone())),
            None => Ok(()),
        }
    }

    /// Wait for the first message for which `pick` returns `Some`.
    fn wait_for<T>(
        &self,
        rx: &Receiver<Incoming>,
        timeout: Duration,
        what: &'static str,
        mut pick: impl FnMut(&Message) -> Option<T>,
    ) -> Result<T, SessionError> {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left) {
                Ok(Incoming::Message { message, .. }) => {
                    if let Some(t) = pick(&message) {
                        return Ok(t);
                    }
                }
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => {
                    self.check_alive()?;
                    return Err(SessionError::Timeout(what));
                }
                Err(RecvTimeoutError::Disconnected) => {
                    self.check_alive()?;
                    return Err(SessionError::Disconnected("reader stopped".into()));
                }
            }
        }
    }

    /// Read the full settings snapshot (0x710C).
    ///
    /// The device sometimes ignores a request that arrives while it is
    /// still sending the pushes that follow the previous snapshot (seen on
    /// Linux with two reads about 25 ms apart). If no settings frame at all
    /// has arrived after [`SETTINGS_RETRY`], the request is sent again, until
    /// `timeout` runs out. A reply already under way is never interrupted.
    pub fn get_settings(&self, timeout: Duration) -> Result<Settings, SessionError> {
        let rx = self.subscribe();
        let req = Request::read(id::GET_SETTINGS)?;
        self.send(&req)?;
        let deadline = Instant::now() + timeout;
        let mut resend_at = Instant::now() + SETTINGS_RETRY;
        let mut replying = false;
        loop {
            let now = Instant::now();
            if now >= deadline {
                self.check_alive()?;
                return Err(SessionError::Timeout("settings snapshot"));
            }
            if !replying && now >= resend_at {
                debug!("no settings reply yet; resending 0x710c");
                self.send(&req)?;
                resend_at = now + SETTINGS_RETRY;
            }
            let wake = if replying {
                deadline
            } else {
                deadline.min(resend_at)
            };
            match rx.recv_timeout(wake.saturating_duration_since(now)) {
                Ok(Incoming::Frame { frame, .. }) if frame.cmd == id::GET_SETTINGS => {
                    replying = true;
                }
                Ok(Incoming::Message { message, .. }) if message.cmd == id::GET_SETTINGS => {
                    if let Event::Settings { settings } = Event::from_message(&message) {
                        return Ok(*settings);
                    }
                }
                Ok(_) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    self.check_alive()?;
                    return Err(SessionError::Disconnected("reader stopped".into()));
                }
            }
        }
    }

    /// Validate a write against a fresh snapshot and return the request
    /// that would be sent, without sending it (for `--dry-run`).
    pub fn plan_write(
        &self,
        setting: Setting,
        value: i32,
        timeout: Duration,
    ) -> Result<(Settings, Request), SessionError> {
        let current = self.get_settings(timeout)?;
        setting.validate(value, &current)?;
        Ok((current, Request::write(setting, value)))
    }

    /// Write one setting and confirm it: validate against a fresh
    /// snapshot (ranges, option masks, DAC-mode volume lock), send, wait
    /// for the device's echo of the same command and value, then re-read
    /// the snapshot and check the field. Skips the send if the value is
    /// already set.
    pub fn write(
        &self,
        setting: Setting,
        value: i32,
        timeout: Duration,
    ) -> Result<WriteOutcome, SessionError> {
        let (current, req) = self.plan_write(setting, value, timeout)?;
        let before = setting.current(&current);
        if before == value {
            return Ok(WriteOutcome {
                setting,
                before,
                after: value,
                sent: false,
            });
        }
        let rx = self.subscribe();
        self.send(&req)?;
        let echo_timeout = timeout.min(Duration::from_millis(1500));
        let echoed = self.wait_for(&rx, echo_timeout, "write echo", |m| {
            (m.cmd == setting.cmd() && m.single() == Some(value as u32)).then_some(())
        });
        match echoed {
            Ok(()) => {}
            Err(SessionError::Timeout(_)) => {
                return Err(SessionError::Unverified(format!(
                    "no echo of {setting:?}={value} from the device"
                )));
            }
            Err(e) => return Err(e),
        }
        let after = setting.current(&self.get_settings(timeout)?);
        if after != value {
            return Err(SessionError::Unverified(format!(
                "{setting:?}: wrote {value}, device reports {after}"
            )));
        }
        debug!(?setting, before, after, "write confirmed");
        Ok(WriteOutcome {
            setting,
            before,
            after,
            sent: true,
        })
    }

    /// Ask for a snapshot without waiting; it arrives on subscribers as an
    /// [`Event::Settings`] message.
    pub fn request_settings(&self) -> Result<(), SessionError> {
        self.send(&Request::read(id::GET_SETTINGS)?)
    }

    /// Send one allow-listed read and collect every message for that
    /// command until `listen` elapses.
    pub fn read_raw(&self, cmd: u16, listen: Duration) -> Result<Vec<Message>, SessionError> {
        let req = Request::read(cmd)?;
        let rx = self.subscribe();
        self.send(&req)?;
        let deadline = Instant::now() + listen;
        let mut out = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left) {
                Ok(Incoming::Message { message, .. }) if message.cmd == cmd => out.push(message),
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => {
                    self.check_alive()?;
                    break;
                }
            }
        }
        Ok(out)
    }

    pub fn connect_info(&self) -> ConnectInfo {
        self.shared.info.lock().expect("info lock").clone()
    }

    /// Number of all-zero idle reports filtered so far.
    pub fn idle_reports(&self) -> u64 {
        self.shared.idle_reports.load(Ordering::Relaxed)
    }

    /// Error if the reader or heartbeat has died.
    pub fn health(&self) -> Result<(), SessionError> {
        self.check_alive()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        self.heartbeat_stop.take();
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

fn publish(shared: &Shared, item: Incoming) {
    let mut subs = shared.subscribers.lock().expect("subscribers lock");
    subs.retain(|tx| tx.send(item.clone()).is_ok());
}

fn record_info(shared: &Shared, event: &Event) {
    let mut info = shared.info.lock().expect("info lock");
    match event {
        Event::Version {
            which: "hardware",
            value,
            ..
        } => info.hardware_version = Some(*value),
        Event::Version {
            which: "mcu",
            value,
            ..
        } => info.mcu_version = Some(*value),
        Event::Serial { serial } => info.serial = Some(serial.clone()),
        Event::Other { cmd, words, .. } if *cmd == id::DEVICE_ID && words.len() == 1 => {
            info.device_id = Some(words[0]);
        }
        _ => {}
    }
}

fn reader_loop(mut reader: Box<dyn FrameReader>, shared: &Shared) {
    let mut reassembler = Reassembler::new();
    while !shared.stop.load(Ordering::Relaxed) {
        let report = match reader.read(Duration::from_millis(100)) {
            Ok(Some(r)) => r,
            Ok(None) => continue,
            Err(e) => {
                warn!("read failed: {e}");
                *shared.dead.lock().expect("dead lock") = Some(e.to_string());
                break;
            }
        };
        let at = Instant::now();
        if is_idle(&report) {
            shared.idle_reports.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        let frame = match Frame::decode(&report) {
            Ok(Some(f)) => f,
            Ok(None) => continue,
            Err(e) => {
                debug!(rx = %to_hex(&report), "undecodable report: {e}");
                publish(
                    shared,
                    Incoming::BadReport {
                        hex: to_hex(&report),
                        error: e.to_string(),
                        at,
                    },
                );
                continue;
            }
        };
        trace!(rx = %to_hex(&report), "RX");
        publish(shared, Incoming::Frame { frame, at });
        if let Some(message) = reassembler.push(&frame) {
            let event = Event::from_message(&message);
            record_info(shared, &event);
            publish(shared, Incoming::Message { message, event, at });
        }
    }
    // Wake anyone waiting so they see the dead flag instead of a timeout.
    shared.subscribers.lock().expect("subscribers lock").clear();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::{Mock, Report};
    use topctl_proto::frame::FrameKind;

    use topctl_proto::synthetic;

    /// Synthetic frames for one command, in wire order: the serial or the
    /// settings snapshot (see `topctl_proto::synthetic`).
    fn reports(cmd: u16) -> Vec<Report> {
        synthetic::connect_sequence(&synthetic::settings_words())
            .into_iter()
            .filter(|b| matches!(Frame::decode(b), Ok(Some(f)) if f.cmd == cmd))
            .collect()
    }

    fn reply(cmd: u16, data: u32, kind: FrameKind) -> Report {
        Frame {
            kind,
            total: 1,
            cur: 1,
            cmd,
            data,
        }
        .encode(true)
    }

    fn fast() -> SessionConfig {
        SessionConfig {
            heartbeat_interval: Duration::from_millis(50),
            handshake_gap: Duration::from_millis(1),
            settle: Duration::from_millis(1),
            handshake_timeout: Duration::from_millis(500),
            ..SessionConfig::default()
        }
    }

    /// Word index in the snapshot for each writable setting's command.
    fn word_index(cmd: u16) -> Option<usize> {
        Some(match cmd {
            id::VOLUME => 9,
            id::MUTE => 10,
            id::INPUT_TYPE => 11,
            id::OUTPUT_TYPE => 12,
            id::LINE_MODE => 25,
            id::BALANCE => 33,
            _ => return None,
        })
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Quirk {
        None,
        NoEcho,
        IgnoreWrites,
        /// Ignore the first 0x710C request, as the real device sometimes
        /// does when two arrive close together.
        DropFirstSettings,
    }

    /// A mock that behaves like the V1.69 device: answers the handshake,
    /// echoes writes and applies them, streams idle reports, and answers
    /// 0x710C.
    fn device(settings: Vec<Report>) -> Mock {
        device_with(settings, Quirk::None)
    }

    fn device_with(settings: Vec<Report>, quirk: Quirk) -> Mock {
        let mock = Mock::new();
        let settings = Mutex::new(settings);
        let dropped = AtomicBool::new(false);
        mock.set_responder(Box::new(move |f| {
            let mut out = vec![[0u8; 16]; 3];
            match (f.kind, f.cmd) {
                (FrameKind::WriteNack, cmd) => {
                    if let Some(i) = word_index(cmd)
                        && quirk != Quirk::IgnoreWrites
                    {
                        let mut s = settings.lock().unwrap();
                        let mut fr = Frame::decode(&s[i]).unwrap().unwrap();
                        fr.data = f.data;
                        s[i] = fr.encode(true);
                    }
                    if quirk != Quirk::NoEcho || word_index(cmd).is_none() {
                        out.push(reply(cmd, f.data, FrameKind::WriteNack));
                    }
                }
                (FrameKind::ReadNack, id::MCU_EQ_ENABLE_STATE) => {
                    out.push(reply(id::MCU_EQ_ENABLE_STATE, 0xc0, FrameKind::ReadNack));
                    out.extend(reports(id::USB_SERIAL));
                }
                (FrameKind::ReadNack, id::GET_SETTINGS)
                    if quirk == Quirk::DropFirstSettings
                        && !dropped.swap(true, Ordering::SeqCst) => {}
                (FrameKind::ReadNack, id::GET_SETTINGS) => {
                    // An unrelated push interleaved mid-snapshot.
                    let mut s = settings.lock().unwrap().clone();
                    s.insert(10, reply(id::SYSTEM_STATUS, 0, FrameKind::WriteNack));
                    out.extend(s);
                }
                _ => {}
            }
            out
        }));
        mock
    }

    fn open(mock: &Mock, config: SessionConfig) -> Result<Session, SessionError> {
        let (r, w) = mock.split();
        Session::open(Box::new(r), Box::new(w), config)
    }

    #[test]
    fn handshake_then_settings() {
        let mock = device(reports(id::GET_SETTINGS));
        let s = open(&mock, fast()).unwrap();
        let settings = s.get_settings(Duration::from_secs(1)).unwrap();
        assert_eq!(settings.sample_rate.hz(), Some(48_000));
        assert!(s.idle_reports() > 0);
        assert_eq!(s.connect_info().serial.as_deref(), Some(synthetic::SERIAL));
        let written: Vec<_> = mock.written().iter().map(|f| (f.kind, f.cmd)).collect();
        assert_eq!(
            &written[..4],
            &[
                (FrameKind::WriteNack, id::CONNECT_STATE),
                (FrameKind::WriteNack, id::AGREEMENT_CONFIG),
                (FrameKind::ReadNack, id::MCU_EQ_ENABLE_STATE),
                (FrameKind::ReadNack, id::GET_SETTINGS),
            ]
        );
    }

    #[test]
    fn heartbeat_runs_and_stops() {
        let mock = device(reports(id::GET_SETTINGS));
        let s = open(&mock, fast()).unwrap();
        let beats = |m: &Mock| {
            m.written()
                .iter()
                .filter(|f| f.cmd == id::HEARTBEAT)
                .count()
        };
        // Poll rather than sleep a fixed time: loaded CI runners (macOS
        // especially) fire 50 ms timers late.
        let deadline = Instant::now() + Duration::from_secs(2);
        while beats(&mock) < 3 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        drop(s);
        let n = beats(&mock);
        assert!(n >= 3, "only {n} heartbeats in 2 s");
        thread::sleep(Duration::from_millis(120));
        assert_eq!(beats(&mock), n, "heartbeat kept running after drop");
    }

    #[test]
    fn duplicated_frames_still_complete() {
        let mut frames = reports(id::GET_SETTINGS);
        let dup = frames[5];
        frames.insert(6, dup);
        let mock = device(frames);
        let s = open(&mock, fast()).unwrap();
        assert!(s.get_settings(Duration::from_secs(1)).is_ok());
    }

    #[test]
    fn missing_frame_times_out() {
        let mut frames = reports(id::GET_SETTINGS);
        frames.remove(20);
        let mock = device(frames);
        let s = open(&mock, fast()).unwrap();
        assert!(matches!(
            s.get_settings(Duration::from_millis(200)),
            Err(SessionError::Timeout(_))
        ));
    }

    #[test]
    fn silent_device_fails_handshake() {
        let mock = Mock::new();
        assert!(matches!(
            open(&mock, fast()),
            Err(SessionError::Timeout("handshake reply"))
        ));
    }

    #[test]
    fn unplug_is_reported() {
        let mock = device(reports(id::GET_SETTINGS));
        let s = open(&mock, fast()).unwrap();
        mock.close();
        thread::sleep(Duration::from_millis(50));
        assert!(matches!(
            s.get_settings(Duration::from_millis(200)),
            Err(SessionError::Disconnected(_))
        ));
    }

    #[test]
    fn denied_raw_read_never_sent() {
        let mock = device(reports(id::GET_SETTINGS));
        let s = open(&mock, fast()).unwrap();
        let before = mock.written().len();
        for &cmd in topctl_proto::command::DENY_LIST {
            assert!(matches!(
                s.read_raw(cmd, Duration::from_millis(1)),
                Err(SessionError::Refused(_))
            ));
        }
        let sent: Vec<_> = mock.written()[before..]
            .iter()
            .filter(|f| f.cmd != id::HEARTBEAT)
            .copied()
            .collect();
        assert!(sent.is_empty(), "{sent:?}");
    }

    #[test]
    fn write_confirmed_by_echo_and_readback() {
        let mock = device(reports(id::GET_SETTINGS));
        let s = open(&mock, fast()).unwrap();
        let t = Duration::from_secs(1);
        let out = s.write(Setting::Mute, 1, t).unwrap();
        assert_eq!((out.before, out.after, out.sent), (0, 1, true));
        assert!(s.get_settings(t).unwrap().muted);
        // Already set: nothing sent.
        let n = mock.written().len();
        assert!(!s.write(Setting::Mute, 1, t).unwrap().sent);
        let extra: Vec<_> = mock.written()[n..]
            .iter()
            .filter(|f| f.cmd == id::MUTE)
            .copied()
            .collect();
        assert!(extra.is_empty());
        // Negative values (balance) round-trip.
        assert_eq!(s.write(Setting::Balance, -15, t).unwrap().after, -15);
    }

    #[test]
    fn settings_request_is_resent_when_ignored() {
        let mock = device_with(reports(id::GET_SETTINGS), Quirk::DropFirstSettings);
        let s = open(&mock, fast()).unwrap();
        let settings = s.get_settings(Duration::from_secs(2)).unwrap();
        assert_eq!(settings.sample_rate.hz(), Some(48_000));
        let reads = mock
            .written()
            .iter()
            .filter(|f| f.kind == FrameKind::ReadNack && f.cmd == id::GET_SETTINGS)
            .count();
        assert_eq!(reads, 2, "one ignored request, one resend");
    }

    #[test]
    fn write_without_echo_is_unverified() {
        let mock = device_with(reports(id::GET_SETTINGS), Quirk::NoEcho);
        let s = open(&mock, fast()).unwrap();
        assert!(matches!(
            s.write(Setting::Input, 1, Duration::from_millis(300)),
            Err(SessionError::Unverified(_))
        ));
    }

    #[test]
    fn write_not_applied_is_unverified() {
        let mock = device_with(reports(id::GET_SETTINGS), Quirk::IgnoreWrites);
        let s = open(&mock, fast()).unwrap();
        assert!(matches!(
            s.write(Setting::Output, 0, Duration::from_secs(1)),
            Err(SessionError::Unverified(_))
        ));
    }

    #[test]
    fn invalid_writes_send_nothing() {
        let mock = device(reports(id::GET_SETTINGS));
        let s = open(&mock, fast()).unwrap();
        let t = Duration::from_secs(1);
        for (setting, v) in [
            (Setting::Input, 4),
            (Setting::PcmFilter, 6),
            (Setting::Balance, 3),
            (Setting::AutoPowerTimeout, 2),
            (Setting::Volume, 150),
        ] {
            assert!(
                matches!(s.write(setting, v, t), Err(SessionError::Rejected(_))),
                "{setting:?}={v}"
            );
        }
        // Volume is locked in DAC mode.
        s.write(Setting::DecodeMode, 1, t).unwrap();
        assert!(matches!(
            s.write(Setting::Volume, 10, t),
            Err(SessionError::Rejected(WriteError::FixedVolume))
        ));
        let bad: Vec<_> = mock
            .written()
            .iter()
            .filter(|f| {
                matches!(
                    f.cmd,
                    id::INPUT_TYPE | id::PCM_FILTER | id::BALANCE | id::VOLUME
                )
            })
            .copied()
            .collect();
        assert!(bad.is_empty(), "{bad:?}");
    }

    #[test]
    fn passive_sends_nothing() {
        let mock = Mock::new();
        let s = open(
            &mock,
            SessionConfig {
                passive: true,
                ..fast()
            },
        )
        .unwrap();
        let rx = s.subscribe();
        for r in synthetic::connect_sequence(&synthetic::settings_words()) {
            mock.push(r);
        }
        let mut settings = None;
        while let Ok(item) = rx.recv_timeout(Duration::from_millis(300)) {
            if let Incoming::Message {
                event: Event::Settings { settings: st },
                ..
            } = item
            {
                settings = Some(st);
            }
        }
        assert!(settings.is_some());
        assert!(mock.written().is_empty());
    }
}
