//! The transports may only send plain output reports that went through
//! `GuardedBytes`. This scans the crate's source (outside comments) for
//! hidapi calls that would bypass that: feature reports, control-pipe
//! output reports, raw input-report requests and raw handles.
//!
//! `get_report_descriptor` is the one hidapi read that is allowed: opening
//! the control channel compares the interface's descriptor with
//! `CONTROL_DESCRIPTOR` and refuses a mismatch. It does not reach the
//! device. On Linux hidapi reads the kernel's cached copy from sysfs, on
//! macOS an IOKit property, and on Windows it rebuilds one from the
//! preparsed data the HID driver already holds.
//!
//! USB access (DFU and other control requests) lives only in
//! `topctl-firmware`, so this crate must not mention it either.

use std::fs;
use std::path::{Path, PathBuf};

const FORBIDDEN: &[&str] = &[
    "send_feature_report",
    "get_feature_report",
    "send_output_report",
    "get_input_report",
    "wrap_sys_device",
    "ioctl",
    "control_out",
    "control_in",
    "nusb",
    "rusb",
    "libusb",
    "topctl_firmware",
];

/// Scan every `.rs` file under `dir`, recording hits and each file scanned.
fn scan(dir: &Path, hits: &mut Vec<String>, scanned: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            scan(&path, hits, scanned);
        } else if path.extension().is_some_and(|e| e == "rs") {
            for (n, line) in fs::read_to_string(&path).unwrap().lines().enumerate() {
                let code = line.split("//").next().unwrap_or("");
                for f in FORBIDDEN {
                    if code.contains(f) {
                        hits.push(format!("{}:{}: {f}", path.display(), n + 1));
                    }
                }
            }
            scanned.push(path);
        }
    }
}

#[test]
fn no_usb_dependencies() {
    let raw = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap();
    // Comments may mention them (to say why they are not used).
    let manifest: String = raw
        .lines()
        .map(|l| l.split('#').next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n");
    for dep in ["nusb", "rusb", "libusb", "topctl-firmware"] {
        assert!(
            !manifest.contains(dep),
            "topctl-device must not depend on {dep}"
        );
    }
}

#[test]
fn transports_only_write_output_reports() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut hits = Vec::new();
    let mut scanned = Vec::new();
    scan(&src, &mut hits, &mut scanned);
    // A scan that found nothing to read would pass vacuously.
    assert!(!scanned.is_empty(), "no source files scanned under {src:?}");
    for transport in ["transport.rs", "transport/hid.rs", "transport/callback.rs"] {
        let want = src.join(transport);
        assert!(
            scanned.contains(&want),
            "{transport} was not scanned; scanned: {scanned:#?}"
        );
    }
    assert!(hits.is_empty(), "forbidden calls: {hits:#?}");
}
