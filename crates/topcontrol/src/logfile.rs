//! Windows: a log file next to stderr. The release build is a GUI-subsystem
//! program (`windows_subsystem` in main.rs), so it has no console and its
//! stderr goes nowhere; the log is in `%LOCALAPPDATA%\topcontrol\topcontrol.log`
//! instead, with the run before in `topcontrol.old.log`.
//!
//! Lines are kept in memory until main decides which copy this is. The copy
//! that runs calls [`start`] once it holds the single-instance lock, which
//! rotates the last log and writes the kept lines first. A copy that hands
//! over to the running one calls [`append`] instead, which adds its lines to
//! the running copy's log without rotating it. A run that calls neither
//! (the updater's `--version` check of a new binary) writes nothing.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

static FILE: OnceLock<Option<Mutex<File>>> = OnceLock::new();
/// Lines logged before the file is open (capped, so it can't grow unbounded).
static PENDING: Mutex<Vec<u8>> = Mutex::new(Vec::new());
const PENDING_MAX: usize = 64 * 1024;

/// Rotate the last log and open a new one; lines from now on go to it.
pub fn start() {
    open_with(true);
}

/// Open the existing log without rotating it (a copy that is about to exit
/// because another one runs), so its lines still get recorded.
pub fn append() {
    open_with(false);
}

fn open_with(rotate: bool) {
    let file = FILE.get_or_init(|| open(rotate));
    let pending = std::mem::take(&mut *PENDING.lock().unwrap_or_else(|e| e.into_inner()));
    if let Some(f) = file {
        let _ = f
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .write_all(&pending);
    }
}

/// Where the log goes.
pub fn path() -> Option<PathBuf> {
    dirs::data_local_dir().map(|d| d.join("topcontrol").join("topcontrol.log"))
}

fn open(rotate: bool) -> Option<Mutex<File>> {
    let path = path()?;
    fs::create_dir_all(path.parent()?).ok()?;
    if rotate {
        let _ = fs::rename(&path, path.with_extension("old.log"));
        File::create(&path).ok().map(Mutex::new)
    } else {
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .ok()
            .map(Mutex::new)
    }
}

/// A `tracing_subscriber` writer for the log file. Before [`start`] or
/// [`append`], lines are kept in memory; if the file couldn't be opened,
/// they are dropped (stderr still gets them).
pub struct LogFile;

impl Write for LogFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match FILE.get() {
            Some(Some(f)) => f.lock().unwrap_or_else(|e| e.into_inner()).write(buf),
            Some(None) => Ok(buf.len()),
            None => {
                let mut p = PENDING.lock().unwrap_or_else(|e| e.into_inner());
                if p.len() + buf.len() <= PENDING_MAX {
                    p.extend_from_slice(buf);
                }
                Ok(buf.len())
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match FILE.get() {
            Some(Some(f)) => f.lock().unwrap_or_else(|e| e.into_inner()).flush(),
            _ => Ok(()),
        }
    }
}
