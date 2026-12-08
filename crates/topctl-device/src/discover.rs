//! Find E50 II control interfaces through hidapi, on every platform except
//! Android (where the front end supplies the USB I/O through
//! [`crate::transport::callback`]). On Linux that is hidapi's pure-Rust
//! backend, which reads `/dev/hidraw` and sysfs (no C, no libudev, no
//! libusb).

#[cfg(not(target_os = "android"))]
pub mod hid;

use std::io;

use serde::Serialize;

/// USB vendor and product ID of the E50 II.
pub const VID: u16 = 0x152a;
pub const PID: u16 = 0x8750;

/// Report descriptor of the control channel: Generic Desktop page, usage 0
/// (undefined), 16-byte input and output reports of vendor data, no report
/// IDs. Interface 4 (consumer control, new in V1.69) has a different
/// descriptor and is never used. Opening the control channel checks the
/// interface's descriptor against this (see `transport::hid`).
pub const CONTROL_DESCRIPTOR: &[u8] = &[
    0x05, 0x01, 0x09, 0x00, 0xa1, 0x01, 0x15, 0x00, 0x25, 0xff, 0x19, 0x01, 0x29, 0x08, 0x95, 0x10,
    0x75, 0x08, 0x81, 0x02, 0x19, 0x01, 0x29, 0x08, 0x91, 0x02, 0xc0,
];

/// What hidapi returns for [`CONTROL_DESCRIPTOR`] on Windows. Windows keeps
/// no raw descriptor, so hidapi rebuilds one from the HID parser's
/// preparsed data: the same items (usage page 1, usage 0, application
/// collection, usages 1 to 8, logical 0 to 255, 16 8-bit input and output
/// fields) in a different order, with the globals repeated per report.
/// Read from a real E50 II (firmware 1.69) on Windows 10.0.26300 through
/// hidapi 2.6.7, 2026-12-07.
pub const CONTROL_DESCRIPTOR_WINDOWS_REBUILD: &[u8] = &[
    0x05, 0x01, 0x09, 0x00, 0xa1, 0x01, 0x19, 0x01, 0x29, 0x08, 0x15, 0x00, 0x25, 0xff, 0x75, 0x08,
    0x95, 0x10, 0x81, 0x02, 0x19, 0x01, 0x29, 0x08, 0x15, 0x00, 0x25, 0xff, 0x75, 0x08, 0x95, 0x10,
    0x91, 0x02, 0xc0,
];

/// USB interface number of the control channel, used only when hidapi
/// reports no usages.
pub const CONTROL_INTERFACE: u8 = 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DeviceInfo {
    /// Where to open it: the hidapi path (`/dev/hidrawN` on Linux,
    /// `\\?\HID#VID_152A&PID_8750&MI_03#...` on Windows, `DevSrvsID:...` on
    /// macOS). This is what `--device` takes.
    pub node: String,
    /// USB serial, if reported.
    pub serial: Option<String>,
    pub interface: Option<u8>,
    /// USB `bcdDevice`, e.g. 0x0169 on firmware V1.69.
    pub bcd_device: Option<u16>,
    /// HID usage page and usage of the top-level collection, if reported.
    pub usage_page: Option<u16>,
    pub usage: Option<u16>,
    /// True for the control channel (the interface this tool talks to).
    pub is_control: bool,
}

impl DeviceInfo {
    /// A node given by hand that discovery did not list. Assumed to be the
    /// control channel; the handshake fails if it is not.
    pub fn manual(node: String) -> Self {
        Self {
            node,
            serial: None,
            interface: None,
            bcd_device: None,
            usage_page: None,
            usage: None,
            is_control: true,
        }
    }

    pub fn firmware_label(&self) -> Option<String> {
        self.bcd_device
            .map(|b| topctl_proto::types::version_label(u32::from(b)))
    }
}

/// All E50 II interfaces on this machine, control channels first.
#[cfg(not(target_os = "android"))]
pub fn discover() -> io::Result<Vec<DeviceInfo>> {
    hid::discover()
}

#[derive(Debug, thiserror::Error)]
pub enum SelectError {
    #[error("no TOPPING E50 II control interface found (USB {VID:04x}:{PID:04x})")]
    NotFound,
    #[error("no E50 II with serial {0:?}")]
    NoSuchSerial(String),
    #[error("several E50 II units found ({0}); pick one with --serial or --device")]
    Ambiguous(String),
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Pick the one control interface to use, optionally filtered by serial.
pub fn select(devices: &[DeviceInfo], serial: Option<&str>) -> Result<DeviceInfo, SelectError> {
    let control: Vec<_> = devices.iter().filter(|d| d.is_control).collect();
    let matching: Vec<_> = match serial {
        Some(s) => control
            .into_iter()
            .filter(|d| d.serial.as_deref() == Some(s))
            .collect(),
        None => control,
    };
    match (matching.as_slice(), serial) {
        ([one], _) => Ok((*one).clone()),
        ([], Some(s)) => Err(SelectError::NoSuchSerial(s.to_owned())),
        ([], None) => Err(SelectError::NotFound),
        (many, _) => Err(SelectError::Ambiguous(
            many.iter()
                .map(|d| d.node.as_str())
                .collect::<Vec<_>>()
                .join(", "),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_on_hidapi_style_paths() {
        let mut ctl = DeviceInfo::manual(r"\\?\HID#VID_152A&PID_8750&MI_03#7&1".into());
        ctl.serial = Some("SER-1".into());
        ctl.interface = Some(3);
        let mut consumer = DeviceInfo::manual(r"\\?\HID#VID_152A&PID_8750&MI_04#7&2".into());
        consumer.is_control = false;
        let found = [ctl.clone(), consumer];
        assert_eq!(select(&found, None).unwrap(), ctl);
        assert_eq!(select(&found, Some("SER-1")).unwrap(), ctl);
        assert!(matches!(
            select(&found[1..], None),
            Err(SelectError::NotFound)
        ));
    }

    #[test]
    fn select_errors_and_firmware_label() {
        let mut ctl = DeviceInfo::manual("/dev/hidraw8".into());
        ctl.serial = Some("SER-1".into());
        ctl.bcd_device = Some(0x169);
        assert_eq!(ctl.firmware_label().as_deref(), Some("1.69"));
        let found = [ctl.clone()];
        assert_eq!(select(&found, None).unwrap().node, "/dev/hidraw8");
        assert!(matches!(
            select(&found, Some("nope")),
            Err(SelectError::NoSuchSerial(_))
        ));
        assert!(matches!(select(&[], None), Err(SelectError::NotFound)));
        let two = [ctl.clone(), ctl];
        assert!(matches!(select(&two, None), Err(SelectError::Ambiguous(_))));
    }
}
