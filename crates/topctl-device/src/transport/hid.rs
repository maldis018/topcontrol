//! hidapi transport, used on every platform except Android (which has the
//! callback transport instead). On Linux it is hidapi's pure-Rust backend
//! (`linux-native-basic-udev`) over `/dev/hidraw`.
//!
//! Report-ID handling, checked against the hidapi 0.15 C sources vendored in
//! hidapi-rs 2.6.7, for a device without report IDs (like the E50 II
//! control channel, 16-byte input and output reports):
//!
//! - Writes: every backend takes the report ID as the first byte, so we pass
//!   the same 17 bytes as on hidraw (`00` then the frame). Windows
//!   (`hid_write`) needs at least `OutputReportByteLength` bytes, which is
//!   17 here, and pads shorter buffers. macOS (`set_report`) drops a leading
//!   0 and sends the remaining 16 bytes with `IOHIDDeviceSetReport`. Linux
//!   passes the 17 bytes to the hidraw node as they are.
//!   All return 17 on success.
//! - Reads: Windows `ReadFile` returns `InputReportByteLength` (17) bytes
//!   with a leading 0, and `hid_read_timeout` strips that byte, so 16 bytes
//!   arrive. macOS and Linux deliver the 16-byte report as is. We still
//!   strip a leading 0 from a 17-byte read, in case a backend ever passes
//!   it through.
//!
//! Only [`HidDevice::write`] and [`HidDevice::read_timeout`] talk to the
//! device. No feature reports, no `send_output_report` (a control-pipe
//! SET_REPORT on Windows), no other requests. Opening also calls
//! [`HidDevice::get_report_descriptor`], which asks the OS, not the device
//! (see [`check_descriptor`]).

use std::ffi::CString;
use std::io;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use hidapi::{HidApi, HidDevice, HidError, MAX_REPORT_DESCRIPTOR_SIZE};
use topctl_proto::command::check_outgoing;
use topctl_proto::frame::{FRAME_LEN, WRITE_LEN};

use super::{FrameReader, FrameWriter, GuardedBytes, Report};
use crate::discover::{CONTROL_DESCRIPTOR, CONTROL_DESCRIPTOR_WINDOWS_REBUILD};

/// Keep the OS error when hidapi has one. hidapi's Linux backend does not:
/// a failed open comes back as `HidApiError` text (hidapi 2.6.7,
/// `linux_native.rs`, `open_path`), which maps to `ErrorKind::Other`. So
/// [`open_hidapi`] checks access itself first, see [`check_node_access`].
fn to_io(e: HidError) -> io::Error {
    match e {
        HidError::IoError { error } => error,
        other => io::Error::other(other),
    }
}

/// One hidapi context per process. `HidApi::new` enumerates every HID
/// device, which can take a second, so opening reuses the context that
/// discovery created instead of enumerating again.
static API: Mutex<Option<HidApi>> = Mutex::new(None);

/// Run `f` with the shared context, creating it on first use. With
/// `fresh_list`, an existing context re-enumerates first.
pub(crate) fn with_api<T>(fresh_list: bool, f: impl FnOnce(&HidApi) -> T) -> io::Result<T> {
    let mut guard = API.lock().unwrap_or_else(PoisonError::into_inner);
    let api = match guard.take() {
        None => HidApi::new().map_err(to_io)?,
        Some(mut api) => {
            if fresh_list {
                api.refresh_devices().map_err(to_io)?;
            }
            api
        }
    };
    let out = f(&api);
    *guard = Some(api);
    Ok(out)
}

/// Open the hidraw node the way hidapi will (read and write) and close it
/// again, to get the real `io::Error`, and so `PermissionDenied` for a node
/// without a udev rule, which hidapi would turn into text. Opening a hidraw
/// node sends nothing to the device.
#[cfg(target_os = "linux")]
fn check_node_access(path: &str) -> io::Result<()> {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map(drop)
}

/// Open the control channel by hidapi path (as listed by discovery).
///
/// Opens two handles: one only reads, one only writes. `HidDevice` is
/// `Send` but not `Sync`, and the device streams about 1750 idle reports a
/// second, so a reader sharing one handle behind a lock could keep a writer
/// waiting. Linux hidraw, Windows (`FILE_SHARE_READ | FILE_SHARE_WRITE`)
/// and macOS (non-exclusive open, see `macos-shared-device`) all allow it.
pub fn open_hidapi(path: &str) -> io::Result<(HidapiReader, HidapiWriter)> {
    let cpath = CString::new(path)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "device path contains NUL"))?;
    // hidapi reports a failed open only as text, so check the path against
    // the device list first to give callers a real NotFound (exit code 2).
    // The cached list is tried first; re-enumerating takes about a second.
    let listed = |api: &HidApi| api.device_list().any(|d| d.path() == cpath.as_c_str());
    if !with_api(false, listed)? && !with_api(true, listed)? {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("no HID device at {path}"),
        ));
    }
    #[cfg(target_os = "linux")]
    check_node_access(path)?;
    let reader = with_api(false, |api| api.open_path(&cpath))?.map_err(to_io)?;
    let mut buf = [0u8; MAX_REPORT_DESCRIPTOR_SIZE];
    let descriptor = reader
        .get_report_descriptor(&mut buf)
        .map(|n| &buf[..n])
        .map_err(to_io);
    check_descriptor(path, descriptor)?;
    let writer = with_api(false, |api| api.open_path(&cpath))?.map_err(to_io)?;
    Ok((HidapiReader { dev: reader }, HidapiWriter { dev: writer }))
}

/// Refuse an interface whose report descriptor isn't the control
/// channel's. This is on top of discovery's VID, PID and usage matching, so
/// a firmware change to the control channel's layout, or a hand-given
/// `--device` that is some other interface, is refused rather than talked
/// to.
///
/// Linux reads the kernel's cached copy (sysfs `report_descriptor`) and
/// macOS an IOKit property, both byte for byte what the device sent:
/// [`CONTROL_DESCRIPTOR`]. Windows has no raw descriptor; hidapi rebuilds
/// one from the HID parser's preparsed data, which for this interface is
/// [`CONTROL_DESCRIPTOR_WINDOWS_REBUILD`] (checked on real hardware). Each
/// platform accepts only its own form. If a hidapi upgrade changes how
/// Windows rebuilds it, opens there are refused with both descriptors in
/// the error, and the constant needs updating.
fn expected_descriptor() -> &'static [u8] {
    if cfg!(windows) {
        CONTROL_DESCRIPTOR_WINDOWS_REBUILD
    } else {
        CONTROL_DESCRIPTOR
    }
}

/// Check a descriptor read at open time (see [`expected_descriptor`]).
fn check_descriptor(path: &str, descriptor: io::Result<&[u8]>) -> io::Result<()> {
    let expected = expected_descriptor();
    let problem = match descriptor {
        Ok(d) if d == expected => return Ok(()),
        Ok(d) => format!(
            "its HID report descriptor is not the E50 II control channel's \
             (got {} bytes: {}; expected {} bytes: {}). A firmware update may \
             have changed the control interface, or this is another interface",
            d.len(),
            topctl_proto::frame::to_hex(d),
            expected.len(),
            topctl_proto::frame::to_hex(expected),
        ),
        Err(e) => format!("its HID report descriptor could not be read: {e}"),
    };
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        format!("refusing to open {path}: {problem}"),
    ))
}

pub struct HidapiReader {
    dev: HidDevice,
}

/// Turn one hidapi read into a frame-sized report. `None` if empty.
pub(crate) fn normalize(buf: &[u8]) -> Option<Report> {
    let data = match buf {
        [] => return None,
        // A report-ID byte some backend left in place (see module docs).
        [0, rest @ ..] if buf.len() == FRAME_LEN + 1 => rest,
        _ => buf,
    };
    let mut report = [0u8; FRAME_LEN];
    let k = data.len().min(FRAME_LEN);
    report[..k].copy_from_slice(&data[..k]);
    Some(report)
}

impl FrameReader for HidapiReader {
    fn read(&mut self, timeout: Duration) -> io::Result<Option<Report>> {
        let ms = i32::try_from(timeout.as_millis()).unwrap_or(i32::MAX);
        let mut buf = [0u8; 64];
        let n = self.dev.read_timeout(&mut buf, ms).map_err(|e| {
            io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!("hid read failed (device unplugged?): {e}"),
            )
        })?;
        // 0 bytes is a timeout.
        Ok(normalize(&buf[..n]))
    }
}

pub struct HidapiWriter {
    dev: HidDevice,
}

impl FrameWriter for HidapiWriter {
    fn write(&mut self, bytes: &GuardedBytes) -> io::Result<()> {
        // Belt and braces: re-check right before the call.
        check_outgoing(bytes.as_bytes()).map_err(io::Error::other)?;
        let n = self.dev.write(bytes.as_bytes()).map_err(to_io)?;
        if n != WRITE_LEN {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                format!("short hid write: {n} of {WRITE_LEN} bytes"),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The udev hint in topctl needs `PermissionDenied`, which hidapi's own
    /// open would turn into `Other`.
    #[cfg(target_os = "linux")]
    #[test]
    fn node_access_keeps_the_os_error_kind() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("topctl-hid-access-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let missing = dir.join("hidraw-missing");
        let err = check_node_access(missing.to_str().unwrap()).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);

        let node = dir.join("hidraw-locked");
        std::fs::write(&node, b"").unwrap();
        check_node_access(node.to_str().unwrap()).unwrap();
        std::fs::set_permissions(&node, std::fs::Permissions::from_mode(0o000)).unwrap();
        let locked = check_node_access(node.to_str().unwrap());
        let _ = std::fs::remove_dir_all(&dir);
        match locked {
            Err(e) => assert_eq!(e.kind(), io::ErrorKind::PermissionDenied),
            // Root (or CAP_DAC_OVERRIDE) opens it anyway; nothing to check.
            Ok(()) => eprintln!("running with file-permission override; skipped"),
        }
    }

    #[test]
    fn plain_report_passes_through() {
        let mut r = [0u8; FRAME_LEN];
        r[0] = 0x22;
        r[1] = 0x33;
        assert_eq!(normalize(&r), Some(r));
    }

    #[test]
    fn idle_report_stays_idle() {
        assert_eq!(normalize(&[0u8; FRAME_LEN]), Some([0u8; FRAME_LEN]));
        assert_eq!(normalize(&[0u8; FRAME_LEN + 1]), Some([0u8; FRAME_LEN]));
    }

    #[test]
    fn leading_report_id_is_stripped() {
        let mut b = [0u8; FRAME_LEN + 1];
        b[1] = 0x22;
        b[2] = 0x33;
        b[16] = 0x77;
        let r = normalize(&b).unwrap();
        assert_eq!(&r[..2], &[0x22, 0x33]);
        assert_eq!(r[15], 0x77);
    }

    #[test]
    fn this_platforms_control_descriptor_is_accepted() {
        assert!(check_descriptor("dev", Ok(expected_descriptor())).is_ok());
    }

    #[test]
    fn the_other_platforms_form_is_refused() {
        let other = if cfg!(windows) {
            CONTROL_DESCRIPTOR
        } else {
            CONTROL_DESCRIPTOR_WINDOWS_REBUILD
        };
        assert!(check_descriptor("dev", Ok(other)).is_err());
    }

    #[test]
    fn the_windows_rebuild_has_the_same_items_reordered() {
        // Short items as (tag byte, data), sorted: the rebuild repeats the
        // globals for the output report, so compare the sets.
        fn items(d: &[u8]) -> std::collections::BTreeSet<(u8, u8)> {
            d.chunks(2)
                .filter(|c| c.len() == 2)
                .map(|c| (c[0], c[1]))
                .collect()
        }
        assert_eq!(
            items(CONTROL_DESCRIPTOR),
            items(CONTROL_DESCRIPTOR_WINDOWS_REBUILD)
        );
        assert_eq!(CONTROL_DESCRIPTOR.last(), Some(&0xc0));
        assert_eq!(CONTROL_DESCRIPTOR_WINDOWS_REBUILD.last(), Some(&0xc0));
    }

    #[test]
    fn other_descriptors_are_refused() {
        let expected = expected_descriptor();
        let mut changed = expected.to_vec();
        changed[3] = 0x01;
        let cases: [io::Result<&[u8]>; 4] = [
            Ok(&changed),
            Ok(&expected[..expected.len() - 1]),
            Ok(&[]),
            Err(io::Error::other("no descriptor")),
        ];
        for d in cases {
            let e = check_descriptor("dev", d).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::InvalidData);
            assert!(e.to_string().starts_with("refusing to open dev"), "{e}");
        }
    }

    #[test]
    fn empty_read_is_timeout() {
        assert_eq!(normalize(&[]), None);
    }

    #[test]
    fn short_report_is_zero_padded() {
        let r = normalize(&[0x22, 0x33]).unwrap();
        assert_eq!(&r[..3], &[0x22, 0x33, 0]);
    }
}
