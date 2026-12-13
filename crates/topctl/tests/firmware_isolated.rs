//! USB access (the DFU flow) is reachable only from `src/firmware.rs`.
//! Every other command goes through the HID session and its deny list.

use std::fs;
use std::path::Path;

const USB: &[&str] = &[
    "topctl_firmware",
    "nusb",
    "control_out",
    "control_in",
    "ctrlc",
];

#[test]
fn only_the_firmware_module_touches_usb() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut hits = Vec::new();
    for entry in fs::read_dir(&src).unwrap() {
        let path = entry.unwrap().path();
        if path.file_name().is_some_and(|n| n == "firmware.rs") {
            continue;
        }
        if path.extension().is_some_and(|e| e == "rs") {
            for (n, line) in fs::read_to_string(&path).unwrap().lines().enumerate() {
                let code = line.split("//").next().unwrap_or("");
                for w in USB {
                    if code.contains(w) {
                        hits.push(format!("{}:{}: {w}", path.display(), n + 1));
                    }
                }
            }
        }
    }
    assert!(hits.is_empty(), "USB access outside firmware.rs: {hits:#?}");
}
