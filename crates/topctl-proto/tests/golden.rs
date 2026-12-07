//! Decoder tests against synthetic frames (`topctl_proto::synthetic`): the
//! connect-time traffic of an E50 II on firmware V1.69, built in code with a
//! made-up serial. No captured device data is kept in the repo.
//!
//! Snapshot B is snapshot A after a front-panel change of volume (raw 0 to
//! 3) and auto power-off (1 to 5 minutes).

use topctl_proto::command::Setting;
use topctl_proto::event::Event;
use topctl_proto::frame::Frame;
use topctl_proto::synthetic::{self, word};
use topctl_proto::types::{DecodeMode, Input, Output, ScreenState, SystemStatus};
use topctl_proto::{Reassembler, Settings};

fn events(reports: &[[u8; 16]]) -> Vec<Event> {
    let mut r = Reassembler::new();
    let mut out = Vec::new();
    for bytes in reports {
        if let Some(f) = Frame::decode(bytes).expect("every frame decodes")
            && let Some(m) = r.push(&f)
        {
            out.push(Event::from_message(&m));
        }
    }
    out
}

fn settings(events: &[Event]) -> &Settings {
    let all: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::Settings { settings } => Some(settings.as_ref()),
            _ => None,
        })
        .collect();
    assert_eq!(all.len(), 1, "exactly one settings snapshot");
    all[0]
}

fn capture_a() -> Vec<[u8; 16]> {
    synthetic::connect_sequence(&synthetic::settings_words())
}

fn capture_b() -> Vec<[u8; 16]> {
    let mut w = synthetic::settings_words();
    w[word::VOLUME] = 3;
    w[word::AUTO_POWER_TIMEOUT] = 5;
    synthetic::connect_sequence(&w)
}

#[test]
fn snapshot_a_settings() {
    let ev = events(&capture_a());
    let s = settings(&ev);
    assert!(s.anomalies.is_empty(), "{:?}", s.anomalies);
    assert_eq!(s.device_name, "E50 II");
    assert!(s.powered);
    assert_eq!(s.volume.raw(), 0);
    assert!(!s.muted);
    assert_eq!(s.input, Input::Usb);
    assert_eq!(s.output, Output::Both);
    assert_eq!(s.decode_mode, DecodeMode::Preamp);
    assert_eq!(s.auto_power_timeout, 1);
    assert_eq!(s.sample_rate.hz(), Some(48_000));
    assert_eq!(s.pcm_filter, 2);
    assert_eq!(s.screen_brightness, 1);
    assert_eq!(s.balance.0, 0);
    assert_eq!(
        (s.key_double_action, s.remote_c1_action, s.remote_c2_action),
        (16, 5, 6)
    );
    let m = &s.masks;
    assert_eq!(
        [
            m.input.0,
            m.brightness.0,
            m.pcm_filter.0,
            m.dsd_filter.0,
            m.peq.0,
            m.output.0
        ],
        [15, 7, 63, 3, 15, 7]
    );
    assert_eq!(s.versions.xmos, 0x0169_0169);
    assert_eq!(s.versions.mcu, 0x169);
    assert_eq!(s.versions.bluetooth, 0x102);
    assert_eq!(s.versions.mcu_label(), "1.69");
    assert_eq!(s.versions.xmos_label(), "1.69/1.69");
    assert_eq!(Setting::Power.current(s), 1);
    assert_eq!(Setting::PeqPreset.current(s), -1, "snapshot peq 0 is off");
}

#[test]
fn snapshot_b_reflects_panel_changes() {
    let ev = events(&capture_b());
    let s = settings(&ev);
    assert!(s.anomalies.is_empty(), "{:?}", s.anomalies);
    assert_eq!(s.volume.raw(), 3);
    assert_eq!(s.auto_power_timeout, 5);
    // Everything else as in capture A.
    let mut a = settings(&events(&capture_a())).clone();
    a.volume = s.volume;
    a.auto_power_timeout = 5;
    assert_eq!(&a, s);
}

#[test]
fn connect_time_pushes() {
    let ev = events(&capture_a());
    let serials: Vec<_> = ev
        .iter()
        .filter_map(|e| match e {
            Event::Serial { serial } => Some(serial.as_str()),
            _ => None,
        })
        .collect();
    assert!(serials.len() >= 2);
    assert!(serials.iter().all(|s| *s == synthetic::SERIAL));

    assert!(ev.iter().any(|e| matches!(
        e,
        Event::Version {
            which: "hardware",
            value: 0x130,
            ..
        }
    )));
    assert!(ev.iter().any(|e| matches!(
        e,
        Event::Version {
            which: "mcu",
            value: 0x169,
            ..
        }
    )));
    assert!(ev.contains(&Event::SystemStatus {
        status: SystemStatus::Normal
    }));
    assert!(ev.contains(&Event::ScreenState {
        state: ScreenState::On
    }));
    assert!(ev.contains(&Event::Heartbeat));
    // Three 78-word PEQ presets.
    let presets = ev
        .iter()
        .filter(|e| matches!(e, Event::Other { cmd: 0x1106, words, .. } if words.len() == 78))
        .count();
    assert_eq!(presets, 3);
}

#[test]
fn json_is_stable() {
    let ev = events(&capture_a());
    let v = serde_json::to_value(settings(&ev)).unwrap();
    assert_eq!(v["input"], "usb");
    assert_eq!(v["output"], "both");
    assert_eq!(v["decode_mode"], "preamp");
    assert_eq!(v["volume"]["raw"], 0);
    assert_eq!(v["sample_rate"]["hz"], 48_000);
    assert_eq!(v["sample_rate"]["label"], "48 kHz");
    assert_eq!(v["masks"]["pcm_filter"], 63);
    assert!(v.get("anomalies").is_none());
}

/// The JSON field names are a stable interface for scripts and the planned
/// daemon. If this test fails, the change is breaking: update the README
/// and bump the major version rather than editing the expected lists.
#[test]
fn json_field_names_are_stable() {
    use std::collections::BTreeSet;
    let ev = events(&capture_a());
    let v = serde_json::to_value(settings(&ev)).unwrap();
    let keys = |v: &serde_json::Value| -> BTreeSet<String> {
        v.as_object().unwrap().keys().cloned().collect()
    };
    let set =
        |names: &[&str]| -> BTreeSet<String> { names.iter().map(|s| s.to_string()).collect() };
    assert_eq!(
        keys(&v),
        set(&[
            "adat_channel",
            "adat_rate",
            "aptx_adaptive",
            "auto_power_timeout",
            "balance",
            "bluetooth_connected",
            "bluetooth_mode",
            "decode_mode",
            "device_name",
            "dim_screen_timeout",
            "dsd_filter",
            "eq_config_index",
            "eq_enabled",
            "input",
            "key_action",
            "key_double_action",
            "masks",
            "muted",
            "output",
            "output_level",
            "pcm_filter",
            "peq",
            "polarity",
            "powered",
            "remote_c1_action",
            "remote_c2_action",
            "remote_enabled",
            "remote_lr",
            "remote_mute",
            "resident_display",
            "sample_rate",
            "screen_brightness",
            "uac_mode",
            "versions",
            "volume",
        ])
    );
    assert_eq!(keys(&v["volume"]), set(&["raw", "db"]));
    assert_eq!(keys(&v["balance"]), set(&["raw", "db"]));
    assert_eq!(
        keys(&v["sample_rate"]),
        set(&["code", "hz", "format", "label"])
    );
    assert_eq!(keys(&v["versions"]), set(&["xmos", "mcu", "bluetooth"]));
    assert_eq!(
        keys(&v["masks"]),
        set(&[
            "input",
            "brightness",
            "pcm_filter",
            "dsd_filter",
            "peq",
            "output"
        ])
    );
    // Event envelope: {"event": ..., plus variant fields}.
    let e = ev
        .iter()
        .find(|e| matches!(e, Event::Serial { .. }))
        .unwrap();
    assert_eq!(
        keys(&serde_json::to_value(e).unwrap()),
        set(&["event", "serial"])
    );
}
