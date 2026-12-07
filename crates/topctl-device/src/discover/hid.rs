//! Find E50 II HID interfaces through hidapi.

use std::io;

use super::{CONTROL_INTERFACE, DeviceInfo, PID, VID};

/// Top-level collection of the control channel: Generic Desktop page with
/// usage 0 (see [`super::CONTROL_DESCRIPTOR`]). Interface 4 is Consumer
/// (page 0x0C, usage 1) and never matches.
pub const CONTROL_USAGE_PAGE: u16 = 0x0001;
pub const CONTROL_USAGE: u16 = 0x0000;

/// Whether an hidapi entry is the control channel. Backends that cannot
/// report usages give page 0; then fall back to the interface number.
pub fn is_control(usage_page: u16, usage: u16, interface: i32) -> bool {
    if usage_page == 0 {
        interface == i32::from(CONTROL_INTERFACE)
    } else {
        usage_page == CONTROL_USAGE_PAGE && usage == CONTROL_USAGE
    }
}

/// All E50 II HID interfaces hidapi can see, control channels first.
pub fn discover() -> io::Result<Vec<DeviceInfo>> {
    crate::transport::hid::with_api(true, list)
}

fn list(api: &hidapi::HidApi) -> Vec<DeviceInfo> {
    let mut out: Vec<DeviceInfo> = Vec::new();
    for d in api
        .device_list()
        .filter(|d| d.vendor_id() == VID && d.product_id() == PID)
    {
        let node = d.path().to_string_lossy().into_owned();
        // macOS lists one entry per usage pair; keep one per path.
        if out.iter().any(|o| o.node == node) {
            continue;
        }
        out.push(DeviceInfo {
            node,
            serial: d
                .serial_number()
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            interface: u8::try_from(d.interface_number()).ok(),
            bcd_device: Some(d.release_number()),
            usage_page: Some(d.usage_page()).filter(|&p| p != 0),
            usage: (d.usage_page() != 0).then_some(d.usage()),
            is_control: is_control(d.usage_page(), d.usage(), d.interface_number()),
        });
    }
    out.sort_by(|a, b| b.is_control.cmp(&a.is_control).then(a.node.cmp(&b.node)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_channel_by_usage() {
        assert!(is_control(0x0001, 0x0000, 3));
        // Consumer control (interface 4) never matches, whatever its number.
        assert!(!is_control(0x000c, 0x0001, 4));
        assert!(!is_control(0x000c, 0x0001, 3));
        // Usage wins over the interface number when it is known.
        assert!(!is_control(0x0001, 0x0006, 3));
    }

    #[test]
    fn falls_back_to_interface_without_usages() {
        assert!(is_control(0, 0, 3));
        assert!(!is_control(0, 0, 4));
        assert!(!is_control(0, 0, -1));
    }
}
