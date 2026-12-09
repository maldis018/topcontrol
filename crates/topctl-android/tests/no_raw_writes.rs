//! Every write this crate makes must go through `topctl_device::guard::write`
//! (jump guard and mute-first rules, then `Session::write`'s validation and
//! confirmation). This scans the crate's source (outside comments) for
//! anything that would get bytes to the device another way:
//!
//! - any `write(` call that isn't `guard::write(`: `Session::write`, or a
//!   `FrameWriter` / `CallbackWriter` write;
//! - `plan_write` and `read_raw` (a validated request without the guard, and
//!   a raw read Kotlin must not be able to pick);
//! - building frames or guarded bytes: `GuardedBytes`, `Request::`,
//!   `to_hidraw`, `.encode(`, and naming the writer types at all;
//! - calling the Kotlin sink anywhere but the one closure the callback
//!   transport's writer calls after `check_outgoing`.

use std::fs;
use std::path::{Path, PathBuf};

const FORBIDDEN: &[&str] = &[
    "plan_write",
    "read_raw",
    "GuardedBytes",
    "FrameWriter",
    "CallbackWriter",
    "Request::",
    "to_hidraw",
    ".encode(",
];

/// The only allowed form of a `write(` call.
const GUARDED_WRITE: &str = "guard::write(";

/// The call to the Kotlin sink; allowed exactly once (in the closure
/// `Device::with_timings` passes to `callback_transport`).
const SINK_CALL: &str = "sink.send(";

/// Each `.rs` file under `dir`, with its lines.
fn sources(dir: &Path, out: &mut Vec<(PathBuf, Vec<String>)>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let lines = fs::read_to_string(&path)
                .unwrap()
                .lines()
                .map(str::to_owned)
                .collect();
            out.push((path, lines));
        }
    }
}

/// Every place in `files` that breaks the rules above.
fn violations(files: &[(PathBuf, Vec<String>)]) -> Vec<String> {
    let mut hits = Vec::new();
    let mut sink_calls = Vec::new();
    for (path, lines) in files {
        for (n, line) in lines.iter().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            let at = || format!("{}:{}", path.display(), n + 1);
            for f in FORBIDDEN {
                if code.contains(f) {
                    hits.push(format!("{}: {f}", at()));
                }
            }
            for (i, _) in code.match_indices("write(") {
                let start = i.saturating_sub(GUARDED_WRITE.len() - "write(".len());
                if !code[start..].starts_with(GUARDED_WRITE) {
                    hits.push(format!("{}: write( outside guard::write", at()));
                }
            }
            for _ in code.matches(SINK_CALL) {
                sink_calls.push(at());
            }
        }
    }
    if sink_calls.len() != 1 {
        hits.push(format!(
            "the Kotlin sink is called {} times, expected once: {sink_calls:?}",
            sink_calls.len()
        ));
    }
    hits
}

#[test]
fn every_write_goes_through_the_guard() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&src, &mut files);
    // A scan that found nothing to read would pass vacuously.
    for want in ["lib.rs", "device.rs", "types.rs", "error.rs"] {
        assert!(
            files.iter().any(|(p, _)| *p == src.join(want)),
            "{want} was not scanned"
        );
    }
    let guarded = files
        .iter()
        .flat_map(|(_, l)| l)
        .filter(|l| l.contains(GUARDED_WRITE))
        .count();
    assert!(
        guarded > 0,
        "no guard::write call found; is the scan reading the source?"
    );
    let hits = violations(&files);
    assert!(hits.is_empty(), "{hits:#?}");
}

/// The rules catch each kind of bypass (so the test above can fail).
#[test]
fn the_scan_catches_bypasses() {
    let file = |lines: &[&str]| {
        vec![(
            PathBuf::from("x.rs"),
            lines.iter().map(|l| (*l).to_owned()).collect(),
        )]
    };
    let ok = [
        "sink.send(frame.to_vec())",
        "guard::write(s, &cur, v, 1, t)?;",
    ];
    assert!(violations(&file(&ok)).is_empty());
    for bad in [
        "session.write(Setting::Volume, 0, t)?;",
        "Session::write(&s, Setting::Volume, 0, t)",
        "writer.write(&bytes)?;",
        "s.plan_write(Setting::Volume, 0, t)",
        "s.read_raw(0x7102, t)",
        "let g = GuardedBytes::new(&req, false);",
        "let r = Request::read(cmd);",
        "frame.encode(true)",
        "sink.send(vec![0; 16])",
    ] {
        let mut lines = ok.to_vec();
        lines.push(bad);
        assert!(!violations(&file(&lines)).is_empty(), "missed: {bad}");
    }
    // A bypass in a comment is not code.
    let mut lines = ok.to_vec();
    lines.push("let x = 1; // session.write(...)");
    assert!(violations(&file(&lines)).is_empty());
}
