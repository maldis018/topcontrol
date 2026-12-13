//! The DFU flow against the simulated DAC.

use std::time::Duration;

use super::*;
use crate::image::tests::synthetic;
use crate::mock::{Logged, MockConfig, MockUsb, Mode};

fn image() -> Image {
    // 0x2f10 bytes: not a multiple of 64, so the last block is padded.
    let mut b = synthetic(0x3000, 0x1200);
    b.truncate(0x3000);
    Image::parse(b).unwrap()
}

fn target() -> Target {
    Target {
        serial: Some("MOCK0001".into()),
        recover: false,
    }
}

fn run(cfg: MockConfig, t: &Target) -> (MockUsb, Result<Outcome, FlashError>, Vec<Progress>) {
    let mut usb = MockUsb::new(cfg);
    let handle = usb.clone();
    let mut events = Vec::new();
    let r = flash(&mut usb, t, &image(), &Timing::default(), &mut |p| {
        events.push(p)
    });
    (handle, r, events)
}

fn log(m: &MockUsb) -> Vec<Logged> {
    m.state.borrow().log.clone()
}

#[test]
fn happy_path() {
    let (m, r, events) = run(
        MockConfig {
            bcd_before: 0x0166,
            bcd_after: 0x0169,
            ..MockConfig::default()
        },
        &target(),
    );
    let out = r.unwrap();
    assert_eq!(out.bcd_device, 0x0169);
    assert!(out.dfu_serial_matched);

    let s = m.state.borrow();
    // The image arrived intact, zero-padded to whole blocks.
    let img = image();
    assert_eq!(&s.received[..img.len()], img.bytes());
    assert_eq!(s.received.len(), block_count(img.len()) * BLOCK);
    assert!(s.received[img.len()..].iter().all(|&b| b == 0));
    assert!(s.manifested);
    assert_eq!(s.mode, Mode::Runtime);
    drop(s);

    let log = log(&m);
    // Normal mode saw exactly one request: 0xF2, on interface 2.
    let runtime: Vec<_> = log.iter().filter(|l| l.mode == Mode::Runtime).collect();
    assert_eq!(runtime.len(), 1);
    assert_eq!(runtime[0].request, request::ENTER_DFU);
    assert_eq!(runtime[0].interface, 2);
    // In DFU mode everything went to interface 0, and only allowed
    // requests were sent. Never UPLOAD (2) or DETACH (0).
    for l in &log {
        assert!(request::ALLOWED.contains(&l.request), "{l:?}");
        if l.mode == Mode::Dfu {
            assert_eq!(l.interface, 0);
        }
    }
    // 0xF4 0 came before the first DNLOAD, and 0xF3 last.
    let pos = |req: u8| log.iter().position(|l| l.request == req).unwrap();
    assert!(pos(request::SELECT_IMAGE) < pos(request::DNLOAD));
    assert_eq!(
        log.iter()
            .find(|l| l.request == request::SELECT_IMAGE)
            .unwrap()
            .value,
        0
    );
    assert_eq!(log.last().unwrap().request, request::LEAVE_DFU);
    // Blocks were numbered 0.. in order, then a zero-length one.
    let dn: Vec<_> = log
        .iter()
        .filter(|l| l.request == request::DNLOAD)
        .collect();
    let n = block_count(image().len());
    assert_eq!(dn.len(), n + 1);
    for (i, l) in dn[..n].iter().enumerate() {
        assert_eq!((l.value, l.len), (i as u16, BLOCK));
    }
    assert_eq!((dn[n].value, dn[n].len), (n as u16, 0));

    assert_eq!(events.first(), Some(&Progress::EnteringDfu));
    assert!(events.contains(&Progress::Erasing));
    assert!(events.contains(&Progress::Manifesting));
    assert_eq!(
        events.last(),
        Some(&Progress::Returned { bcd_device: 0x0169 })
    );
}

#[test]
fn mock_wedges_on_a_runtime_status_read() {
    // The rule the flow is built around, checked on the mock itself.
    let mut usb = MockUsb::new(MockConfig::default());
    let dev = usb.scan().unwrap().remove(0);
    let mut link = usb.open(&dev).unwrap();
    assert!(
        link.control_in(request::GETSTATUS, 0, 6, Duration::from_secs(5))
            .is_ok()
    );
    assert_eq!(
        link.control_out(request::ENTER_DFU, 0, &[], Duration::from_secs(5)),
        Err(XferError::Timeout)
    );
    assert_eq!(usb.state.borrow().mode, Mode::Wedged);
}

#[test]
fn slow_erase_and_silent_status() {
    let (m, r, _) = run(
        MockConfig {
            // 4000 polls at 200 ms: 800 s, inside the 900 s limit.
            erase_busy_polls: 4000,
            erase_status_errors: 20,
            ..MockConfig::default()
        },
        &target(),
    );
    r.unwrap();
    assert!(m.state.borrow().clock > Duration::from_secs(800));
}

#[test]
fn erase_longer_than_limit_fails_in_download() {
    let (m, r, _) = run(
        MockConfig {
            erase_busy_polls: 5000,
            ..MockConfig::default()
        },
        &target(),
    );
    let e = r.unwrap_err();
    assert_eq!(e.stage, Stage::Download);
    // Left in DFU mode for a retry: no 0xF3.
    assert!(!log(&m).iter().any(|l| l.request == request::LEAVE_DFU));
}

#[test]
fn block0_transfer_error_is_tolerated() {
    let (_, r, _) = run(
        MockConfig {
            block0_transfer_error: true,
            ..MockConfig::default()
        },
        &target(),
    );
    r.unwrap();
}

#[test]
fn write_error_stops_in_dfu_mode_and_recovery_works() {
    let (m, r, _) = run(
        MockConfig {
            fail_block: Some(7),
            ..MockConfig::default()
        },
        &target(),
    );
    let e = r.unwrap_err();
    assert_eq!(e.stage, Stage::Download);
    assert!(matches!(e.kind, FlashErrorKind::Status { status: 3, .. }));
    assert!(!log(&m).iter().any(|l| l.request == request::LEAVE_DFU));
    assert_eq!(m.state.borrow().mode, Mode::Dfu);

    // A plain retry refuses a DFU-mode device...
    let mut usb = m.clone();
    usb.state.borrow_mut().cfg.fail_block = None;
    let err = flash(
        &mut usb,
        &target(),
        &image(),
        &Timing::default(),
        &mut |_| {},
    )
    .unwrap_err();
    assert_eq!(err.stage, Stage::Preflight);
    assert!(matches!(err.kind, FlashErrorKind::AlreadyInDfu));
    // ...and recovery mode finishes the job from dfuERROR.
    let t = Target {
        recover: true,
        ..target()
    };
    let out = flash(&mut usb, &t, &image(), &Timing::default(), &mut |_| {}).unwrap();
    assert_eq!(out.bcd_device, 0x0169);
    assert!(log(&m).iter().any(|l| l.request == request::CLRSTATUS));
}

#[test]
fn never_entering_dfu_reports_enter_stage() {
    let (m, r, _) = run(
        MockConfig {
            ignore_enter: true,
            ..MockConfig::default()
        },
        &target(),
    );
    let e = r.unwrap_err();
    assert_eq!(e.stage, Stage::EnterDfu);
    assert!(matches!(
        e.kind,
        FlashErrorKind::Timeout { mode: "DFU", .. }
    ));
    // Nothing but 0xF2 was ever sent.
    assert!(log(&m).iter().all(|l| l.request == request::ENTER_DFU));
}

#[test]
fn never_returning_reports_return_stage() {
    let (m, r, _) = run(
        MockConfig {
            never_return: true,
            ..MockConfig::default()
        },
        &target(),
    );
    assert_eq!(r.unwrap_err().stage, Stage::Return);
    assert!(m.state.borrow().manifested);
}

#[test]
fn wrong_serial_sends_nothing() {
    let t = Target {
        serial: Some("SOMEONE-ELSE".into()),
        recover: false,
    };
    let (m, r, _) = run(MockConfig::default(), &t);
    let e = r.unwrap_err();
    assert_eq!(e.stage, Stage::Preflight);
    assert!(matches!(e.kind, FlashErrorKind::NoSuchSerial(_)));
    assert!(log(&m).is_empty());
}

#[test]
fn two_dacs_without_a_serial_is_refused() {
    let other = UsbDevice {
        location: "mock:2".into(),
        serial: Some("OTHER".into()),
        bcd_device: 0x0169,
        dfu: Some(DfuInterface {
            number: 2,
            protocol: PROTOCOL_RUNTIME,
        }),
        port: Some("mock-2".into()),
    };
    let t = Target {
        serial: None,
        recover: false,
    };
    let (m, r, _) = run(
        MockConfig {
            serial: None,
            others: vec![other],
            ..MockConfig::default()
        },
        &t,
    );
    assert!(matches!(r.unwrap_err().kind, FlashErrorKind::Ambiguous(2)));
    assert!(log(&m).is_empty());
}

#[test]
fn dfu_device_with_another_serial_is_not_flashed() {
    let (m, r, _) = run(
        MockConfig {
            serial_in_dfu: Some("CHANGED".into()),
            ..MockConfig::default()
        },
        &target(),
    );
    let e = r.unwrap_err();
    assert_eq!(e.stage, Stage::EnterDfu);
    assert!(matches!(e.kind, FlashErrorKind::SerialMismatch { .. }));
    assert!(!log(&m).iter().any(|l| l.request == request::DNLOAD));
}

#[test]
fn dfu_device_without_serial_is_accepted_when_alone() {
    let (_, r, events) = run(
        MockConfig {
            serial_in_dfu: None,
            ..MockConfig::default()
        },
        &target(),
    );
    assert!(!r.unwrap().dfu_serial_matched);
    assert!(events.contains(&Progress::InDfuMode {
        serial_matched: false
    }));
}

#[test]
fn dfu_device_without_serial_is_refused_next_to_another_dac() {
    let other = UsbDevice {
        location: "mock:2".into(),
        serial: Some("OTHER".into()),
        bcd_device: 0x0169,
        dfu: Some(DfuInterface {
            number: 2,
            protocol: PROTOCOL_RUNTIME,
        }),
        port: Some("mock-2".into()),
    };
    let (m, r, _) = run(
        MockConfig {
            serial_in_dfu: None,
            others: vec![other],
            ..MockConfig::default()
        },
        &target(),
    );
    // Times out waiting for a device it can identify; writes nothing.
    assert_eq!(r.unwrap_err().stage, Stage::EnterDfu);
    assert!(!log(&m).iter().any(|l| l.request == request::DNLOAD));
}

#[test]
fn uac1_build_without_dfu_interface_is_refused() {
    let mut usb = MockUsb::new(MockConfig::default());
    let mut devs = usb.scan().unwrap();
    devs[0].dfu = None;
    assert!(matches!(
        select_target(&devs, &target()),
        Err(FlashErrorKind::NoDfuInterface)
    ));
}

#[test]
fn plan_counts_blocks() {
    let p = plan(&image(), false);
    assert!(p[0].contains("0xF2"));
    assert!(
        p.iter()
            .any(|s| s.contains(&format!("DNLOAD {} blocks", block_count(image().len()))))
    );
    assert!(!plan(&image(), true)[0].contains("0xF2"));
}

#[test]
fn already_wedged_dac_is_diagnosed_and_left_alone() {
    let (m, r, _) = run(
        MockConfig {
            start_wedged: true,
            ..MockConfig::default()
        },
        &target(),
    );
    let e = r.unwrap_err();
    assert_eq!(e.stage, Stage::EnterDfu);
    assert!(matches!(e.kind, FlashErrorKind::StuckBeforeEnter), "{e}");
    // 0xF2 once, nothing after it.
    let log = log(&m);
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].request, request::ENTER_DFU);
}

#[test]
fn another_program_holding_the_dac_stops_the_flash() {
    let (m, r, _) = run(
        MockConfig {
            other_users: vec!["dfu-util (pid 42)".into()],
            ..MockConfig::default()
        },
        &target(),
    );
    let e = r.unwrap_err();
    assert_eq!(e.stage, Stage::Preflight);
    assert!(e.to_string().contains("dfu-util (pid 42)"));
    assert!(log(&m).is_empty());
}

#[test]
fn settles_before_entering_dfu() {
    let (m, r, _) = run(MockConfig::default(), &target());
    r.unwrap();
    let first = m.state.borrow().log.first().cloned().unwrap();
    assert_eq!(first.request, request::ENTER_DFU);
    assert!(
        first.at >= Timing::default().settle,
        "0xF2 at {:?}",
        first.at
    );
}
