//! Real USB access through nusb (pure Rust; usbfs on Linux, WinUSB on
//! Windows, IOKit on macOS).
//!
//! Listing reads descriptors the OS has cached and sends nothing to the
//! device. Opening claims only the DFU interface. Transfers are class
//! requests to that interface, and only those in [`request::ALLOWED`].

use std::time::{Duration, Instant};

use nusb::MaybeFuture;
use nusb::transfer::{ControlIn, ControlOut, ControlType, Recipient, TransferError};

use crate::dfu::{
    DFU_CLASS, DFU_SUBCLASS, DfuInterface, Link, PID, Usb, UsbDevice, UsbError, VID, XferError,
    request,
};

pub struct NusbBus {
    start: Instant,
    /// Kept so the device stays open as long as its interface.
    infos: Vec<(String, nusb::DeviceInfo)>,
}

impl Default for NusbBus {
    fn default() -> Self {
        Self::new()
    }
}

impl NusbBus {
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
            infos: Vec::new(),
        }
    }
}

fn location(d: &nusb::DeviceInfo) -> String {
    format!("bus {} address {}", d.bus_id(), d.device_address())
}

fn describe(d: &nusb::DeviceInfo) -> UsbDevice {
    let dfu = d
        .interfaces()
        .find(|i| i.class() == DFU_CLASS && i.subclass() == DFU_SUBCLASS)
        .map(|i| DfuInterface {
            number: i.interface_number(),
            protocol: i.protocol(),
        });
    UsbDevice {
        location: location(d),
        serial: d
            .serial_number()
            .map(str::to_owned)
            .filter(|s| !s.is_empty()),
        bcd_device: d.device_version(),
        dfu,
        port: port_name(d),
    }
}

#[cfg(target_os = "linux")]
fn port_name(d: &nusb::DeviceInfo) -> Option<String> {
    d.sysfs_path()
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_owned)
}

#[cfg(not(target_os = "linux"))]
fn port_name(_: &nusb::DeviceInfo) -> Option<String> {
    None
}

/// Processes (other than this one) with `node` open, as "name (pid N)".
/// Only processes this user may inspect are seen, which covers dfu-util,
/// browsers and other flashers run by the same user.
#[cfg(target_os = "linux")]
fn openers(node: &std::path::Path) -> Vec<String> {
    let me = std::process::id().to_string();
    let Ok(procs) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for p in procs.flatten() {
        let pid = p.file_name();
        let Some(pid) = pid.to_str() else { continue };
        if pid == me || !pid.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(fds) = std::fs::read_dir(p.path().join("fd")) else {
            continue;
        };
        if fds
            .flatten()
            .any(|fd| std::fs::read_link(fd.path()).is_ok_and(|t| t == node))
        {
            let comm = std::fs::read_to_string(p.path().join("comm")).unwrap_or_default();
            out.push(format!("{} (pid {pid})", comm.trim()));
        }
    }
    out
}

fn open_error(e: nusb::Error, what: &str) -> UsbError {
    match e.kind() {
        nusb::ErrorKind::PermissionDenied => UsbError::PermissionDenied(what.to_owned()),
        nusb::ErrorKind::Busy => UsbError::Busy(what.to_owned()),
        nusb::ErrorKind::Disconnected | nusb::ErrorKind::NotFound => UsbError::NotFound,
        _ => UsbError::Other(format!("{what}: {e}")),
    }
}

impl Usb for NusbBus {
    type Link = NusbLink;

    fn scan(&mut self) -> Result<Vec<UsbDevice>, UsbError> {
        let list = nusb::list_devices()
            .wait()
            .map_err(|e| UsbError::Other(format!("listing USB devices: {e}")))?;
        self.infos = list
            .filter(|d| d.vendor_id() == VID && d.product_id() == PID)
            .map(|d| (location(&d), d))
            .collect();
        Ok(self.infos.iter().map(|(_, d)| describe(d)).collect())
    }

    fn open(&mut self, dev: &UsbDevice) -> Result<NusbLink, UsbError> {
        let iface = dev.dfu.ok_or(UsbError::NotFound)?;
        let info = self
            .infos
            .iter()
            .find(|(loc, _)| *loc == dev.location)
            .map(|(_, d)| d.clone())
            .ok_or(UsbError::NotFound)?;
        let what = format!("the E50 II at {}", dev.location);
        let device = info.open().wait().map_err(|e| open_error(e, &what))?;
        // After re-enumeration the device can be briefly unconfigured.
        if device.active_configuration().is_err() {
            device
                .set_configuration(1)
                .wait()
                .map_err(|e| open_error(e, &what))?;
        }
        #[cfg(target_os = "linux")]
        let claimed = device.detach_and_claim_interface(iface.number).wait();
        #[cfg(not(target_os = "linux"))]
        let claimed = device.claim_interface(iface.number).wait();
        let interface = claimed
            .map_err(|e| open_error(e, &format!("{what}, DFU interface {}", iface.number)))?;
        Ok(NusbLink {
            interface,
            number: iface.number,
        })
    }

    fn sleep(&mut self, d: Duration) {
        std::thread::sleep(d);
    }

    fn elapsed(&self) -> Duration {
        self.start.elapsed()
    }

    #[cfg(target_os = "linux")]
    fn other_users(&mut self, dev: &UsbDevice) -> Vec<String> {
        let Some((_, info)) = self.infos.iter().find(|(loc, _)| *loc == dev.location) else {
            return Vec::new();
        };
        let node = format!(
            "/dev/bus/usb/{:03}/{:03}",
            info.busnum(),
            info.device_address()
        );
        openers(std::path::Path::new(&node))
    }
}

pub struct NusbLink {
    interface: nusb::Interface,
    number: u8,
}

fn xfer_error(e: TransferError) -> XferError {
    match e {
        TransferError::Cancelled => XferError::Timeout,
        TransferError::Stall => XferError::Stall,
        TransferError::Disconnected => XferError::Disconnected,
        other => XferError::Other(other.to_string()),
    }
}

impl Link for NusbLink {
    fn control_out(
        &mut self,
        req: u8,
        value: u16,
        data: &[u8],
        timeout: Duration,
    ) -> Result<(), XferError> {
        if !request::ALLOWED.contains(&req) {
            return Err(XferError::Refused(req));
        }
        self.interface
            .control_out(
                ControlOut {
                    control_type: ControlType::Class,
                    recipient: Recipient::Interface,
                    request: req,
                    value,
                    index: u16::from(self.number),
                    data,
                },
                timeout,
            )
            .wait()
            .map_err(xfer_error)
    }

    fn control_in(
        &mut self,
        req: u8,
        value: u16,
        length: u16,
        timeout: Duration,
    ) -> Result<Vec<u8>, XferError> {
        if !request::ALLOWED.contains(&req) {
            return Err(XferError::Refused(req));
        }
        self.interface
            .control_in(
                ControlIn {
                    control_type: ControlType::Class,
                    recipient: Recipient::Interface,
                    request: req,
                    value,
                    index: u16::from(self.number),
                    length,
                },
                timeout,
            )
            .wait()
            .map_err(xfer_error)
    }
}
