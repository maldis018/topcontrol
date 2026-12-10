//! Host tests of the FFI surface: a fake DAC behind the `ReportSink` (the
//! callback transport, as on Android), driven only through the types Kotlin
//! sees. They cover what this crate adds on top of `topctl-device` (whose
//! own tests cover the guard, the volume rules and the transport): that
//! every refusal comes back as a `DeviceError` with no frame sent, the
//! single-use lifecycle, and the event thread.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

use topctl_android::{
    DecodeMode, Device, DeviceError, DeviceEvent, DeviceListener, Input, OutputLevel, PeqPreset,
    ReportSink, SettingChange, SettingKind, Timings, VolumeLimit, VolumeLimits,
};
use topctl_proto::command::{HANDSHAKE_READ, id};
use topctl_proto::frame::{Frame, FrameKind};
use topctl_proto::settings::SETTINGS_FRAMES;
use topctl_proto::{Volume, synthetic};

/// Snapshot word for each command the fake applies writes to.
fn word_index(cmd: u16) -> Option<usize> {
    Some(match cmd {
        id::POWER_ON => 0,
        id::VOLUME => 9,
        id::MUTE => 10,
        id::INPUT_TYPE => 11,
        id::OUTPUT_TYPE => 12,
        id::SCREEN_BRIGHTNESS => 20,
        id::PCM_FILTER => 23,
        id::DSD_FILTER => 24,
        id::LINE_MODE => 25,
        id::AUTO_POWER_TIMEOUT => 26,
        id::SWITCH_MCU_CONFIG => 28,
        id::DAC_VOLTAGE => 29,
        id::BALANCE => 33,
        id::POLARITY => 34,
        id::DIM_SCREEN_TIMEOUT => 35,
        _ => return None,
    })
}

fn raw(db: f64) -> u32 {
    u32::from(Volume::from_db(db).unwrap().raw())
}

/// A V1.69 E50 II behind the sink: answers the handshake and 0x710C,
/// applies and echoes writes, and records every frame it is sent.
struct FakeDac {
    words: Mutex<[u32; SETTINGS_FRAMES]>,
    sent: Mutex<Vec<Frame>>,
    device: Mutex<Weak<Device>>,
    /// Make every send fail, as a detached device would.
    fail: AtomicBool,
    /// Panic (as a throwing Kotlin sink does) on the next write to this
    /// command.
    panic_on: Mutex<Option<u16>>,
    /// Record frames but never answer.
    silent: AtomicBool,
    /// Answer everything but 0x710C.
    no_settings: AtomicBool,
}

impl FakeDac {
    fn new(volume_db: f64, muted: bool) -> Arc<Self> {
        let mut words = synthetic::settings_words();
        words[9] = raw(volume_db);
        words[10] = u32::from(muted);
        Arc::new(Self {
            words: Mutex::new(words),
            sent: Mutex::new(Vec::new()),
            device: Mutex::new(Weak::new()),
            fail: AtomicBool::new(false),
            panic_on: Mutex::new(None),
            silent: AtomicBool::new(false),
            no_settings: AtomicBool::new(false),
        })
    }

    fn set_word(&self, i: usize, v: u32) {
        self.words.lock().unwrap()[i] = v;
    }

    fn push(&self, reports: &[[u8; 16]]) {
        if let Some(d) = self.device.lock().unwrap().upgrade() {
            for r in reports {
                d.push_report(r.to_vec());
            }
        }
    }

    fn sent(&self) -> Vec<Frame> {
        self.sent.lock().unwrap().clone()
    }

    /// Frames other than the heartbeat sent since `from`.
    fn sent_since(&self, from: usize) -> Vec<Frame> {
        self.sent()[from..]
            .iter()
            .filter(|f| f.cmd != id::HEARTBEAT)
            .copied()
            .collect()
    }

    fn writes_to(&self, cmd: u16) -> Vec<i32> {
        self.sent()
            .iter()
            .filter(|f| f.kind == FrameKind::WriteNack && f.cmd == cmd)
            .map(|f| f.data as i32)
            .collect()
    }

    fn beats(&self) -> usize {
        self.sent()
            .iter()
            .filter(|f| f.cmd == id::HEARTBEAT)
            .count()
    }
}

impl ReportSink for FakeDac {
    fn send(&self, frame: Vec<u8>) -> bool {
        assert_eq!(frame.len(), 16, "the sink gets exactly 16 bytes");
        if self.fail.load(Ordering::SeqCst) {
            return false;
        }
        let f = Frame::decode(&frame).unwrap().unwrap();
        if f.kind == FrameKind::WriteNack && *self.panic_on.lock().unwrap() == Some(f.cmd) {
            self.panic_on.lock().unwrap().take();
            panic!("sink threw");
        }
        self.sent.lock().unwrap().push(f);
        if self.silent.load(Ordering::SeqCst) {
            return true;
        }
        let mut out = vec![[0u8; 16]; 2];
        match (f.kind, f.cmd) {
            (FrameKind::ReadNack, HANDSHAKE_READ) => {
                out.push(synthetic::message(FrameKind::ReadNack, HANDSHAKE_READ, &[0xc0])[0]);
            }
            (FrameKind::ReadNack, id::GET_SETTINGS) if self.no_settings.load(Ordering::SeqCst) => {}
            (FrameKind::ReadNack, id::GET_SETTINGS) => {
                out.extend(synthetic::settings_frames(&self.words.lock().unwrap()));
            }
            (FrameKind::WriteNack, cmd) => {
                if let Some(i) = word_index(cmd) {
                    // The snapshot's PEQ word is the preset value + 1.
                    let v = if cmd == id::SWITCH_MCU_CONFIG {
                        f.data.wrapping_add(1)
                    } else {
                        f.data
                    };
                    self.set_word(i, v);
                }
                // As on the DAC, any volume write unmutes it.
                if cmd == id::VOLUME {
                    self.set_word(10, 0);
                }
                out.push(synthetic::push(cmd, f.data));
            }
            _ => {}
        }
        self.push(&out);
        true
    }
}

type OnEvent = Box<dyn Fn(&DeviceEvent) + Send + Sync>;

/// Records events; `hook` runs first for each (to throw or call back).
#[derive(Default)]
struct Events {
    seen: Mutex<Vec<DeviceEvent>>,
    cv: Condvar,
    hook: Mutex<Option<OnEvent>>,
}

impl DeviceListener for Events {
    fn on_event(&self, event: DeviceEvent) {
        self.seen.lock().unwrap().push(event.clone());
        self.cv.notify_all();
        // The hook may panic (a throwing listener); don't let that poison it.
        let hook = self.hook.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(hook) = hook.as_ref() {
            hook(&event);
        }
    }
}

impl Events {
    fn all(&self) -> Vec<DeviceEvent> {
        self.seen.lock().unwrap().clone()
    }

    /// Wait for an event matching `pick`, failing the test after 2 s.
    fn wait_for<T>(&self, mut pick: impl FnMut(&DeviceEvent) -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut seen = self.seen.lock().unwrap();
        loop {
            if let Some(t) = seen.iter().find_map(&mut pick) {
                return t;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "event not seen; got {seen:#?}");
            seen = self.cv.wait_timeout(seen, left).unwrap().0;
        }
    }

    fn disconnects(&self) -> Vec<String> {
        self.all()
            .into_iter()
            .filter_map(|e| match e {
                DeviceEvent::Disconnected { reason } => Some(reason),
                _ => None,
            })
            .collect()
    }
}

fn fast() -> Timings {
    Timings {
        heartbeat_interval: Duration::from_millis(30),
        handshake_gap: Duration::from_millis(1),
        settle: Duration::from_millis(1),
        handshake_timeout: Duration::from_millis(500),
        op_timeout: Duration::from_secs(1),
        health_poll: Duration::from_millis(20),
    }
}

fn device(dac: &Arc<FakeDac>) -> (Arc<Device>, Arc<Events>) {
    let events = Arc::new(Events::default());
    let d = Device::with_timings(dac.clone(), events.clone(), fast());
    *dac.device.lock().unwrap() = Arc::downgrade(&d);
    (d, events)
}

fn connected(volume_db: f64, muted: bool) -> (Arc<FakeDac>, Arc<Device>, Arc<Events>) {
    let dac = FakeDac::new(volume_db, muted);
    let (d, events) = device(&dac);
    d.connect().unwrap();
    (dac, d, events)
}

fn lim(floor_db: f64, ceiling_db: f64) -> VolumeLimits {
    VolumeLimits {
        floor_db,
        ceiling_db,
        jump_limit: true,
        max_jump_db: 6.0,
    }
}

fn is_refused<T: std::fmt::Debug>(r: Result<T, DeviceError>) -> bool {
    matches!(r, Err(DeviceError::Refused { .. }))
}

#[test]
fn nothing_is_sent_before_connect_and_operations_need_it() {
    let dac = FakeDac::new(-30.0, false);
    let (d, _events) = device(&dac);
    thread::sleep(Duration::from_millis(50));
    assert!(dac.sent().is_empty(), "sent before connect");
    let l = lim(-60.0, -20.0);
    assert_eq!(d.refresh().unwrap_err(), DeviceError::NotConnected);
    assert_eq!(d.volume_step(1, l).unwrap_err(), DeviceError::NotConnected);
    assert_eq!(
        d.set_volume_db(-25.0, l).unwrap_err(),
        DeviceError::NotConnected
    );
    assert_eq!(
        d.lower_volume_by(3.0).unwrap_err(),
        DeviceError::NotConnected
    );
    assert_eq!(d.set_muted(true).unwrap_err(), DeviceError::NotConnected);
    assert_eq!(
        d.set_setting(SettingKind::PcmFilter, 1).unwrap_err(),
        DeviceError::NotConnected
    );
    assert!(dac.sent().is_empty(), "{:?}", dac.sent());
}

#[test]
fn connect_reads_the_state_and_a_second_connect_is_refused() {
    let (dac, d, _events) = connected(-30.0, true);
    let s = d.refresh().unwrap();
    assert_eq!((s.volume_db, s.muted, s.powered), (-30.0, true, true));
    assert_eq!(s.firmware, "1.69");
    let n = dac.sent().len();
    assert_eq!(d.connect().unwrap_err(), DeviceError::AlreadyConnected);
    assert!(dac.sent_since(n).is_empty(), "{:?}", dac.sent_since(n));
}

#[test]
fn a_raise_past_the_jump_limit_is_cut_to_6_db() {
    let (dac, d, _events) = connected(-40.0, false);
    let out = d.set_volume_db(-10.0, lim(-99.0, 0.0)).unwrap();
    assert_eq!(out.limited, Some(VolumeLimit::Jump));
    assert_eq!(out.volume_db, -34.0);
    let out = d.volume_step(40, lim(-99.0, 0.0)).unwrap();
    assert_eq!(out.limited, Some(VolumeLimit::Jump));
    assert_eq!(out.volume_db, -28.0);
    // Above the ceiling and more than 6 dB up: the jump cut is reported,
    // since that is what held this write.
    let out = d.set_volume_db(-5.0, lim(-99.0, -10.0)).unwrap();
    assert_eq!(out.limited, Some(VolumeLimit::Jump));
    assert_eq!(out.volume_db, -22.0);
    assert_eq!(
        dac.writes_to(id::VOLUME),
        [raw(-34.0) as i32, raw(-28.0) as i32, raw(-22.0) as i32]
    );
}

#[test]
fn the_jump_limit_follows_the_users_setting() {
    let (dac, d, _events) = connected(-40.0, false);
    let three = VolumeLimits {
        max_jump_db: 3.0,
        ..lim(-99.0, 0.0)
    };
    let out = d.set_volume_db(-10.0, three).unwrap();
    assert_eq!(
        (out.limited, out.volume_db),
        (Some(VolumeLimit::Jump), -37.0)
    );
    // Off: straight to the target, and the ceiling still holds.
    let off = VolumeLimits {
        jump_limit: false,
        ..lim(-99.0, -15.0)
    };
    let out = d.set_volume_db(-15.0, off).unwrap();
    assert_eq!((out.limited, out.volume_db), (None, -15.0));
    let out = d.volume_step(40, off).unwrap();
    assert_eq!(
        (out.sent, out.limited, out.volume_db),
        (false, Some(VolumeLimit::Ceiling), -15.0)
    );
    assert_eq!(
        dac.writes_to(id::VOLUME),
        [raw(-37.0) as i32, raw(-15.0) as i32]
    );
}

#[test]
fn normalized_limits_keep_the_jump_setting() {
    let n = topctl_android::normalized_limits(VolumeLimits {
        jump_limit: false,
        max_jump_db: 4.3,
        ..lim(-60.0, -20.0)
    });
    assert_eq!((n.jump_limit, n.max_jump_db), (false, 4.5));
    let d = topctl_android::default_limits();
    assert_eq!((d.jump_limit, d.max_jump_db), (true, 6.0));
    assert_eq!(topctl_android::jump_limit_range_db(), [1.0, 30.0]);
}

#[test]
fn nothing_goes_above_the_ceiling() {
    let (dac, d, _events) = connected(-20.0, false);
    let l = lim(-60.0, -20.0);
    let out = d.volume_step(1, l).unwrap();
    assert_eq!(
        (out.sent, out.limited, out.volume_db),
        (false, Some(VolumeLimit::Ceiling), -20.0)
    );
    // At the ceiling, an absolute target above it stays and says why.
    let out = d.set_volume_db(-5.0, l).unwrap();
    assert_eq!(
        (out.sent, out.limited, out.volume_db),
        (false, Some(VolumeLimit::Ceiling), -20.0)
    );
    assert!(dac.writes_to(id::VOLUME).is_empty());
    let out = d.set_volume_db(-24.0, l).unwrap();
    assert_eq!((out.sent, out.limited), (true, None));
    // From below, it stops at the ceiling and says so.
    let out = d.set_volume_db(-5.0, l).unwrap();
    assert_eq!(
        (out.sent, out.limited, out.volume_db),
        (true, Some(VolumeLimit::Ceiling), -20.0)
    );
    // Not a request: nothing planned, no limit to report.
    let out = d.set_volume_db(f64::INFINITY, l).unwrap();
    assert_eq!((out.sent, out.limited), (false, None));
    assert_eq!(
        dac.writes_to(id::VOLUME),
        [raw(-24.0) as i32, raw(-20.0) as i32]
    );
}

#[test]
fn an_absolute_target_below_the_floor_stops_at_it() {
    let (dac, d, _events) = connected(-50.0, false);
    let l = lim(-60.0, -20.0);
    let out = d.set_volume_db(-80.0, l).unwrap();
    assert_eq!(
        (out.sent, out.limited, out.volume_db),
        (true, Some(VolumeLimit::Floor), -60.0)
    );
    let out = d.set_volume_db(-80.0, l).unwrap();
    assert_eq!(
        (out.sent, out.limited, out.volume_db),
        (false, Some(VolumeLimit::Floor), -60.0)
    );
    assert_eq!(dac.writes_to(id::VOLUME), [raw(-60.0) as i32]);
}

/// The cut is judged on the limits the planner acts on: a NaN ceiling is
/// the default -20 dB, and one above 0 dB is held to 0 dB.
#[test]
fn a_cut_is_judged_on_the_limits_the_planner_uses() {
    let (_dac, d, _events) = connected(-24.0, false);
    let out = d.set_volume_db(-10.0, lim(-60.0, f64::NAN)).unwrap();
    assert_eq!(
        (out.sent, out.limited, out.volume_db),
        (true, Some(VolumeLimit::Ceiling), -20.0)
    );
    let (_dac, d, _events) = connected(-2.0, false);
    let out = d.set_volume_db(5.0, lim(-60.0, 10.0)).unwrap();
    assert_eq!(
        (out.sent, out.limited, out.volume_db),
        (true, Some(VolumeLimit::Ceiling), 0.0)
    );
}

#[test]
fn lowering_by_a_non_positive_amount_is_refused() {
    let (dac, d, _events) = connected(-20.0, false);
    // -3 would be a raise past the ceiling that the jump guard allows.
    for db in [-3.0, -20.0, 0.0, f64::NAN, f64::INFINITY] {
        assert!(is_refused(d.lower_volume_by(db)), "{db}");
    }
    assert!(dac.writes_to(id::VOLUME).is_empty());
    let out = d.lower_volume_by(3.0).unwrap();
    assert_eq!(out.volume_db, -23.0);
}

#[test]
fn lowering_keeps_mute() {
    let (dac, d, _events) = connected(-20.0, true);
    let before = dac.sent().len();
    let out = d.lower_volume_by(5.0).unwrap();
    assert_eq!(out.volume_db, -25.0);
    let writes: Vec<_> = dac
        .sent_since(before)
        .iter()
        .filter(|f| f.kind == FrameKind::WriteNack)
        .map(|f| (f.cmd, f.data as i32))
        .collect();
    // The volume write unmuted the DAC; mute goes back on straight after.
    assert_eq!(writes, [(id::VOLUME, raw(-25.0) as i32), (id::MUTE, 1)]);
    assert!(d.refresh().unwrap().muted);
}

#[test]
fn loud_modes_are_refused_while_unmuted() {
    let (dac, d, _events) = connected(-30.0, false);
    assert!(is_refused(d.set_decode_mode(DecodeMode::Dac)));
    assert!(is_refused(
        d.set_decode_mode(DecodeMode::Unknown { raw: 1 })
    ));
    assert!(is_refused(d.set_output_level(OutputLevel::High)));
    assert!(dac.writes_to(id::LINE_MODE).is_empty());
    assert!(dac.writes_to(id::DAC_VOLTAGE).is_empty());
    d.set_muted(true).unwrap();
    assert!(d.set_output_level(OutputLevel::High).unwrap().sent);
    assert!(d.set_decode_mode(DecodeMode::Dac).unwrap().sent);
}

#[test]
fn dsd_filter_is_refused_at_the_high_output_level() {
    let dac = FakeDac::new(-30.0, true);
    dac.set_word(29, 1); // high output level
    let (d, _events) = device(&dac);
    d.connect().unwrap();
    assert!(is_refused(d.set_setting(SettingKind::DsdFilter, 1)));
    assert!(dac.writes_to(id::DSD_FILTER).is_empty());
    d.set_output_level(OutputLevel::Low).unwrap();
    assert!(d.set_setting(SettingKind::DsdFilter, 1).unwrap().sent);
}

#[test]
fn values_the_device_would_reject_are_refused() {
    let dac = FakeDac::new(-30.0, true);
    dac.set_word(25, 1); // DAC mode: volume fixed
    let (d, _events) = device(&dac);
    d.connect().unwrap();
    assert!(is_refused(d.set_input(Input::Unknown { raw: 9 })));
    assert!(is_refused(d.set_setting(SettingKind::Balance, 3)));
    assert!(is_refused(d.set_peq_preset(PeqPreset::Unknown { raw: 5 })));
    assert!(is_refused(d.volume_step(-1, lim(-60.0, -20.0))));
    for cmd in [
        id::INPUT_TYPE,
        id::BALANCE,
        id::SWITCH_MCU_CONFIG,
        id::VOLUME,
    ] {
        assert!(dac.writes_to(cmd).is_empty(), "{cmd:#06x}");
    }
}

#[test]
fn shutdown_stops_the_session_and_ends_the_device() {
    let (dac, d, events) = connected(-30.0, false);
    let deadline = Instant::now() + Duration::from_secs(2);
    while dac.beats() < 2 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    d.shutdown();
    let beats = dac.beats();
    let sent = dac.sent().len();
    d.shutdown();
    assert_eq!(
        events.wait_for(|e| match e {
            DeviceEvent::Disconnected { reason } => Some(reason.clone()),
            _ => None,
        }),
        "shut down"
    );
    assert!(!d.push_report(vec![0; 16]), "the reader is still there");
    let gone = DeviceError::Disconnected {
        reason: "shut down".into(),
    };
    assert_eq!(d.connect().unwrap_err(), gone);
    assert_eq!(d.refresh().unwrap_err(), gone);
    assert_eq!(d.set_muted(true).unwrap_err(), gone);
    thread::sleep(Duration::from_millis(120));
    assert_eq!(dac.beats(), beats, "heartbeat kept running");
    assert_eq!(dac.sent().len(), sent);
    assert_eq!(events.disconnects().len(), 1);
}

#[test]
fn shutdown_before_connect_ends_the_device() {
    let dac = FakeDac::new(-30.0, false);
    let (d, events) = device(&dac);
    d.shutdown();
    assert!(!d.push_report(vec![0; 16]));
    assert!(matches!(d.connect(), Err(DeviceError::Disconnected { .. })));
    assert!(dac.sent().is_empty());
    assert!(events.all().is_empty());
}

/// A connect that fails (no handshake reply, or no first snapshot) ends
/// the `Device`: it reports why, later calls say it's over, and nothing
/// keeps running.
#[test]
fn a_failed_connect_ends_the_device() {
    for (silent, no_settings, what) in [
        (true, false, "handshake reply"),
        (false, true, "settings snapshot"),
    ] {
        let dac = FakeDac::new(-30.0, false);
        dac.silent.store(silent, Ordering::SeqCst);
        dac.no_settings.store(no_settings, Ordering::SeqCst);
        let events = Arc::new(Events::default());
        let timings = Timings {
            handshake_timeout: Duration::from_millis(100),
            op_timeout: Duration::from_millis(200),
            ..fast()
        };
        let d = Device::with_timings(dac.clone(), events.clone(), timings);
        *dac.device.lock().unwrap() = Arc::downgrade(&d);
        assert_eq!(
            d.connect().unwrap_err(),
            DeviceError::Timeout { what: what.into() }
        );
        let n = dac.sent().len();
        let over = |r: Result<_, DeviceError>| matches!(r, Err(DeviceError::Disconnected { .. }));
        assert!(over(d.connect().map(|_| ())), "{what}: second connect");
        assert!(over(d.refresh().map(|_| ())), "{what}: refresh");
        assert!(over(d.set_muted(true).map(|_| ())), "{what}: set_muted");
        assert!(
            !d.push_report(vec![0; 16]),
            "{what}: the reader is still there"
        );
        thread::sleep(Duration::from_millis(100));
        assert_eq!(dac.sent().len(), n, "{what}: sent after the failure");
        assert!(events.all().is_empty(), "{what}: {:?}", events.all());
    }
}

#[test]
fn malformed_peq_echoes_are_not_reported() {
    let dac = FakeDac::new(-30.0, false);
    dac.set_word(28, 3); // EQ3
    let (d, events) = device(&dac);
    d.connect().unwrap();
    // Out of range, then two words: neither is a preset.
    dac.push(&[synthetic::push(id::SWITCH_MCU_CONFIG, 7)]);
    dac.push(&synthetic::message(
        FrameKind::WriteNack,
        id::SWITCH_MCU_CONFIG,
        &[1, 1],
    ));
    // Then a valid "off", to know the thread got past them.
    dac.push(&[synthetic::push(id::SWITCH_MCU_CONFIG, u32::MAX)]);
    let off = events.wait_for(|e| match e {
        DeviceEvent::Changed {
            state,
            change: Some(SettingChange::PeqPreset { preset }),
        } => Some((state.peq_preset, *preset)),
        _ => None,
    });
    assert_eq!(off, (PeqPreset::Off, PeqPreset::Off));
    assert_eq!(events.all().len(), 1, "{:#?}", events.all());
}

#[test]
fn shutdown_during_connect_ends_it_without_waiting_out_the_handshake() {
    let dac = FakeDac::new(-30.0, false);
    dac.silent.store(true, Ordering::SeqCst);
    let events = Arc::new(Events::default());
    let timings = Timings {
        handshake_timeout: Duration::from_secs(3),
        ..fast()
    };
    let d = Device::with_timings(dac.clone(), events.clone(), timings);
    let d2 = d.clone();
    let connecting = thread::spawn(move || d2.connect());
    // Wait until the handshake read has gone out.
    let deadline = Instant::now() + Duration::from_secs(2);
    while dac.sent().len() < 3 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(2));
    }
    let t0 = Instant::now();
    d.shutdown();
    assert!(
        t0.elapsed() < Duration::from_secs(1),
        "shutdown waited {:?} for the handshake",
        t0.elapsed()
    );
    assert_eq!(
        connecting.join().unwrap().unwrap_err(),
        DeviceError::Disconnected {
            reason: "shut down".into()
        }
    );
    assert!(dac.writes_to(id::HEARTBEAT).is_empty());
}

#[test]
fn dropping_the_device_stops_the_session() {
    let (dac, d, events) = connected(-30.0, false);
    drop(d);
    events.wait_for(|e| matches!(e, DeviceEvent::Disconnected { .. }).then_some(()));
    let beats = dac.beats();
    thread::sleep(Duration::from_millis(120));
    assert_eq!(dac.beats(), beats, "heartbeat kept running");
}

#[test]
fn a_failing_sink_disconnects_and_stops_the_heartbeat() {
    let (dac, d, events) = connected(-30.0, false);
    dac.fail.store(true, Ordering::SeqCst);
    let reason = events.wait_for(|e| match e {
        DeviceEvent::Disconnected { reason } => Some(reason.clone()),
        _ => None,
    });
    assert!(reason.contains("interrupt OUT transfer failed"), "{reason}");
    assert!(!d.push_report(vec![0; 16]), "the session is still there");
    assert!(matches!(d.refresh(), Err(DeviceError::Disconnected { .. })));
}

#[test]
fn pushes_reach_the_listener_as_typed_changes() {
    let (dac, _d, events) = connected(-30.0, false);
    dac.push(&[synthetic::push(id::VOLUME, raw(-35.0))]);
    let state = events.wait_for(|e| match e {
        DeviceEvent::Changed {
            state,
            change: Some(SettingChange::Volume { db }),
        } if *db == -35.0 => Some(state.clone()),
        _ => None,
    });
    assert_eq!(state.volume_db, -35.0);
    // Standby, as the DAC pushes it: power off, then mute.
    dac.push(&[
        synthetic::push(id::POWER_ON, 0),
        synthetic::push(id::MUTE, 1),
        synthetic::push(id::INPUT_TYPE, 1),
        synthetic::push(id::OUTPUT_TYPE, 1),
        synthetic::push(id::SWITCH_MCU_CONFIG, 1),
    ]);
    events.wait_for(|e| (*e == DeviceEvent::Standby { standby: true }).then_some(()));
    let last = events.wait_for(|e| match e {
        DeviceEvent::Changed {
            state,
            change: Some(SettingChange::PeqPreset { preset }),
        } => Some((state.clone(), *preset)),
        _ => None,
    });
    assert_eq!(last.1, PeqPreset::Eq2);
    let s = last.0;
    assert!(!s.powered && s.muted);
    assert_eq!(s.input, Input::Optical);
    assert_eq!(s.output, topctl_android::Output::Trs);
    assert_eq!(s.peq_preset, PeqPreset::Eq2);
    let changes: Vec<_> = events
        .all()
        .into_iter()
        .filter_map(|e| match e {
            DeviceEvent::Changed { change, .. } => change,
            _ => None,
        })
        .collect();
    assert_eq!(
        changes[1..],
        [
            SettingChange::Power { on: false },
            SettingChange::Mute { muted: true },
            SettingChange::Input {
                input: Input::Optical
            },
            SettingChange::Output {
                output: topctl_android::Output::Trs
            },
            SettingChange::PeqPreset {
                preset: PeqPreset::Eq2
            },
        ]
    );
}

#[test]
fn a_snapshot_that_changed_the_state_is_reported() {
    let (dac, d, events) = connected(-30.0, false);
    dac.set_word(23, 4); // PCM filter changed behind our back
    let s = d.refresh().unwrap();
    assert_eq!(s.pcm_filter, 4);
    let state = events.wait_for(|e| match e {
        DeviceEvent::Changed {
            state,
            change: None,
        } => Some(state.clone()),
        _ => None,
    });
    assert_eq!(state.pcm_filter, 4);
}

#[test]
fn pushes_from_before_the_first_snapshot_are_not_reported() {
    let dac = FakeDac::new(-30.0, false);
    let (d, events) = device(&dac);
    // Queued before connect, so the session reads it before its snapshot.
    assert!(d.push_report(synthetic::push(id::VOLUME, raw(-50.0)).to_vec()));
    d.connect().unwrap();
    // Something after the snapshot, to know the thread got that far.
    dac.push(&[synthetic::push(id::MUTE, 1)]);
    events.wait_for(|e| {
        matches!(
            e,
            DeviceEvent::Changed {
                change: Some(SettingChange::Mute { muted: true }),
                ..
            }
        )
        .then_some(())
    });
    let volumes: Vec<_> = events
        .all()
        .into_iter()
        .filter_map(|e| match e {
            DeviceEvent::Changed { state, .. } => Some(state.volume_db),
            _ => None,
        })
        .collect();
    assert_eq!(volumes, [-30.0], "{:#?}", events.all());
}

#[test]
fn a_throwing_listener_does_not_stop_the_events() {
    let (dac, d, events) = connected(-30.0, false);
    // Every call throws, after the event is recorded.
    *events.hook.lock().unwrap() = Some(Box::new(|_| panic!("listener threw")));
    dac.push(&[synthetic::push(id::MUTE, 1)]);
    dac.push(&[synthetic::push(id::MUTE, 0)]);
    events.wait_for(|e| {
        matches!(
            e,
            DeviceEvent::Changed {
                change: Some(SettingChange::Mute { muted: false }),
                ..
            }
        )
        .then_some(())
    });
    assert!(d.refresh().is_ok());
}

#[test]
fn a_throwing_sink_fails_the_write_not_the_session() {
    let (dac, d, _events) = connected(-30.0, false);
    *dac.panic_on.lock().unwrap() = Some(id::VOLUME);
    assert!(matches!(
        d.volume_step(-1, lim(-60.0, -20.0)),
        Err(DeviceError::Failed { .. })
    ));
    // The writer lock isn't poisoned and the heartbeat still runs.
    let beats = dac.beats();
    assert!(d.volume_step(-1, lim(-60.0, -20.0)).unwrap().sent);
    let deadline = Instant::now() + Duration::from_secs(2);
    while dac.beats() == beats && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    assert!(dac.beats() > beats, "heartbeat stopped");
}

#[test]
fn the_listener_can_shut_the_device_down() {
    let dac = FakeDac::new(-30.0, false);
    let (d, events) = device(&dac);
    let weak = Arc::downgrade(&d);
    *events.hook.lock().unwrap() = Some(Box::new(move |e| {
        if matches!(e, DeviceEvent::Changed { .. })
            && let Some(d) = weak.upgrade()
        {
            d.shutdown();
        }
    }));
    d.connect().unwrap();
    dac.push(&[synthetic::push(id::MUTE, 1)]);
    let reason = events.wait_for(|e| match e {
        DeviceEvent::Disconnected { reason } => Some(reason.clone()),
        _ => None,
    });
    assert_eq!(reason, "shut down");
}
