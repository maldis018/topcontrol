//! Tests against a real E50 II. Ignored by default.
//!
//! Read-only:  TOPCTL_HW=1 cargo test -p topctl-device --test hardware -- --ignored
//! With writes (mute and input only, each restored afterwards):
//!             TOPCTL_HW=1 TOPCTL_HW_WRITE=1 cargo test -p topctl-device --test hardware -- --ignored

// These go through hidapi, which is not built on Android.
#![cfg(not(target_os = "android"))]

use std::time::Duration;

use topctl_device::{Session, SessionConfig, discover, select};
use topctl_proto::Setting;

const T: Duration = Duration::from_secs(3);

fn enabled(var: &str) -> bool {
    std::env::var(var).is_ok_and(|v| v == "1")
}

fn session() -> Option<Session> {
    if !enabled("TOPCTL_HW") {
        eprintln!("skipped: set TOPCTL_HW=1 to run against a real device");
        return None;
    }
    let found = discover().expect("device scan");
    let dev = select(&found, None).expect("one E50 II control interface");
    eprintln!("using {}", dev.node);
    Some(topctl_device::open(&dev, SessionConfig::default()).expect("handshake"))
}

#[test]
#[ignore = "needs a real E50 II (TOPCTL_HW=1)"]
fn reads_a_sane_snapshot() {
    let Some(s) = session() else { return };
    let st = s.get_settings(T).expect("settings");
    assert!(st.anomalies.is_empty(), "{:?}", st.anomalies);
    assert!(
        st.versions.mcu >= 0x152,
        "0x71xx protocol needs MCU firmware >= 1.52"
    );
    let again = s.get_settings(T).expect("second read");
    assert_eq!(st.versions, again.versions);
    assert!(s.connect_info().serial.is_some());
}

/// Opening checks the report descriptor: the consumer-control interface
/// (interface 4) must be refused on every platform. Only opens and reads the descriptor; nothing is sent.
#[test]
#[ignore = "needs a real E50 II (TOPCTL_HW=1)"]
fn refuses_a_non_control_interface() {
    if !enabled("TOPCTL_HW") {
        eprintln!("skipped: set TOPCTL_HW=1 to run against a real device");
        return;
    }
    let found = discover().expect("device scan");
    let Some(other) = found.iter().find(|d| !d.is_control) else {
        eprintln!("skipped: no non-control interface listed");
        return;
    };
    let err = topctl_device::transport::open_hidapi(&other.node)
        .err()
        .expect("the consumer-control interface must not open");
    eprintln!("{}: {err}", other.node);
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
}

/// The device streams about 1750 idle reports a second. hidapi on macOS
/// keeps only 30 queued reports and drops the oldest, so a reader that
/// falls behind loses frames; repeated 49-frame settings reads catch that.
#[test]
#[ignore = "needs a real E50 II (TOPCTL_HW=1)"]
fn keeps_up_with_idle_stream() {
    let Some(s) = session() else { return };
    let before = s.idle_reports();
    let start = std::time::Instant::now();
    for i in 0..5 {
        s.get_settings(T)
            .unwrap_or_else(|e| panic!("settings read {i}: {e}"));
    }
    std::thread::sleep(Duration::from_secs(1));
    let rate = (s.idle_reports() - before) as f64 / start.elapsed().as_secs_f64();
    eprintln!("idle reports: {rate:.0}/s");
}

#[test]
#[ignore = "writes to a real E50 II (TOPCTL_HW=1 TOPCTL_HW_WRITE=1)"]
fn mute_and_input_round_trip() {
    if !enabled("TOPCTL_HW_WRITE") {
        eprintln!("skipped: set TOPCTL_HW_WRITE=1 to allow mute and input writes");
        return;
    }
    let Some(s) = session() else { return };
    let orig = s.get_settings(T).expect("settings");
    let muted = i32::from(orig.muted);
    let input = orig.input.raw();
    let other_input = (0..4)
        .find(|&i| i != input && orig.masks.input.allows(i))
        .expect("a second input");

    let r = s.write(Setting::Mute, 1 - muted, T);
    let r2 = s.write(Setting::Input, other_input, T);
    // Restore before asserting so a failure never leaves the DAC changed.
    let back_input = s.write(Setting::Input, input, T);
    let back_mute = s.write(Setting::Mute, muted, T);
    assert_eq!(r.expect("mute write").after, 1 - muted);
    assert_eq!(r2.expect("input write").after, other_input);
    back_input.expect("input restored");
    back_mute.expect("mute restored");
}
