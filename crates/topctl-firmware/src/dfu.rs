//! The E50 II's USB DFU update flow, as TOPPING Home's WebUSB client runs
//! it (and as `tools/e50dfu/e50dfu.py` in the reverse-engineering repo ran
//! it on 2026-12-05, flashing V1.46 to V1.69):
//!
//! 1. **Enter DFU:** class request `0xF2` to the DFU interface. It must be
//!    the first DFU request since enumeration: a `GETSTATUS` in runtime
//!    mode wedges the DAC until it is power-cycled. The DAC re-enumerates
//!    (same VID/PID) with DFU protocol 2, and the DFU interface becomes
//!    interface 0.
//! 2. **Prepare:** bring the state machine to `dfuIDLE`, then select image
//!    0 with `0xF4`.
//! 3. **Download:** `DNLOAD` 64-byte blocks (the last one zero-padded),
//!    polling `GETSTATUS` after each. Block 0 can take up to 900 s while
//!    the flash erases. A zero-length `DNLOAD` finishes.
//! 4. **Leave:** `0xF3`. The DAC comes back in about 30 s with the new
//!    `bcdDevice`.
//!
//! There is no backup: `UPLOAD` returns nothing, so a bad flash cannot be
//! rolled back. Recovery is DFU mode and a retry. This module never sends
//! `UPLOAD`, `DETACH` or any request outside the list above.
//!
//! The flow is written against two small traits, [`Usb`] and [`Link`], so
//! the same code drives the real device (`usb` feature) and the simulated
//! one in [`crate::mock`].

use std::fmt;
use std::time::Duration;

use serde::Serialize;
use thiserror::Error;

use crate::image::Image;

/// USB IDs of the E50 II, the same in runtime and DFU mode.
pub const VID: u16 = 0x152a;
pub const PID: u16 = 0x8750;

/// DFU interface class and subclass.
pub const DFU_CLASS: u8 = 0xFE;
pub const DFU_SUBCLASS: u8 = 0x01;
/// `bInterfaceProtocol` in runtime and in DFU mode.
pub const PROTOCOL_RUNTIME: u8 = 1;
pub const PROTOCOL_DFU: u8 = 2;

/// Block size, from the DFU functional descriptor's `wTransferSize`.
pub const BLOCK: usize = 64;

/// Every request this module can send. All are class requests to the DFU
/// interface.
pub mod request {
    pub const DNLOAD: u8 = 0x01;
    pub const GETSTATUS: u8 = 0x03;
    pub const CLRSTATUS: u8 = 0x04;
    pub const GETSTATE: u8 = 0x05;
    pub const ABORT: u8 = 0x06;
    /// Topping: switch to DFU mode (instead of DETACH plus bus reset).
    pub const ENTER_DFU: u8 = 0xF2;
    /// Topping: leave DFU mode and boot the firmware.
    pub const LEAVE_DFU: u8 = 0xF3;
    /// Topping: select the image to write (`wValue` 0).
    pub const SELECT_IMAGE: u8 = 0xF4;

    /// The complete list; [`super::Link`] implementations refuse others.
    pub const ALLOWED: &[u8] = &[
        DNLOAD,
        GETSTATUS,
        CLRSTATUS,
        GETSTATE,
        ABORT,
        ENTER_DFU,
        LEAVE_DFU,
        SELECT_IMAGE,
    ];
}

/// DFU 1.1 states.
pub mod state {
    pub const DFU_IDLE: u8 = 2;
    pub const DNLOAD_SYNC: u8 = 3;
    pub const DNBUSY: u8 = 4;
    pub const DNLOAD_IDLE: u8 = 5;
    pub const MANIFEST_SYNC: u8 = 6;
    pub const MANIFEST: u8 = 7;
    pub const MANIFEST_WAIT_RESET: u8 = 8;
    pub const UPLOAD_IDLE: u8 = 9;
    pub const ERROR: u8 = 10;

    pub fn name(s: u8) -> &'static str {
        match s {
            0 => "appIDLE",
            1 => "appDETACH",
            DFU_IDLE => "dfuIDLE",
            DNLOAD_SYNC => "dfuDNLOAD-SYNC",
            DNBUSY => "dfuDNBUSY",
            DNLOAD_IDLE => "dfuDNLOAD-IDLE",
            MANIFEST_SYNC => "dfuMANIFEST-SYNC",
            MANIFEST => "dfuMANIFEST",
            MANIFEST_WAIT_RESET => "dfuMANIFEST-WAIT-RESET",
            UPLOAD_IDLE => "dfuUPLOAD-IDLE",
            ERROR => "dfuERROR",
            _ => "unknown",
        }
    }
}

/// Where the DFU interface is on a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct DfuInterface {
    pub number: u8,
    /// [`PROTOCOL_RUNTIME`] or [`PROTOCOL_DFU`].
    pub protocol: u8,
}

/// An E50 II on the bus (VID/PID already matched), from descriptors the OS
/// has cached. Listing devices sends nothing to them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UsbDevice {
    /// Human-readable bus position, for messages only.
    pub location: String,
    pub serial: Option<String>,
    pub bcd_device: u16,
    pub dfu: Option<DfuInterface>,
    /// The kernel's name for the port (`2-12` on Linux), to match kernel
    /// log lines. `None` elsewhere.
    pub port: Option<String>,
}

impl UsbDevice {
    pub fn in_dfu_mode(&self) -> bool {
        self.dfu.is_some_and(|d| d.protocol == PROTOCOL_DFU)
    }
    pub fn in_runtime_mode(&self) -> bool {
        self.dfu.is_some_and(|d| d.protocol == PROTOCOL_RUNTIME)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum XferError {
    #[error("timed out")]
    Timeout,
    #[error("stalled")]
    Stall,
    #[error("device disconnected")]
    Disconnected,
    #[error("request {0:#04x} is not one this tool sends")]
    Refused(u8),
    #[error("{0}")]
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum UsbError {
    #[error("permission denied opening {0}")]
    PermissionDenied(String),
    #[error("{0} is in use by another driver or program")]
    Busy(String),
    #[error("device not found")]
    NotFound,
    #[error("{0}")]
    Other(String),
}

/// A claimed DFU interface. Requests are class requests addressed to it.
pub trait Link {
    fn control_out(
        &mut self,
        request: u8,
        value: u16,
        data: &[u8],
        timeout: Duration,
    ) -> Result<(), XferError>;
    fn control_in(
        &mut self,
        request: u8,
        value: u16,
        length: u16,
        timeout: Duration,
    ) -> Result<Vec<u8>, XferError>;
}

/// The bus, plus a clock so tests can run in virtual time.
pub trait Usb {
    type Link: Link;
    /// All 152a:8750 devices, from cached descriptors (no device I/O).
    fn scan(&mut self) -> Result<Vec<UsbDevice>, UsbError>;
    /// Open the device and claim its DFU interface. Sends no request.
    fn open(&mut self, dev: &UsbDevice) -> Result<Self::Link, UsbError>;
    fn sleep(&mut self, d: Duration);
    /// Monotonic time since some fixed start.
    fn elapsed(&self) -> Duration;
    /// Other programs that have the device open at the USB level (dfu-util,
    /// a WebUSB page, another flasher). Any of them may probe the DFU
    /// interface and wedge the DAC, so the flash refuses while one is.
    /// Best effort: empty where the OS does not say.
    fn other_users(&mut self, _dev: &UsbDevice) -> Vec<String> {
        Vec::new()
    }
}

/// Timeouts, matching the web app where it has a value.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// From 0xF2 to the DFU-mode device appearing.
    pub reenumerate: Duration,
    /// From 0xF3 to the runtime device appearing (V1.46 to V1.69: 30.3 s).
    pub runtime_return: Duration,
    pub poll: Duration,
    pub poll_min: Duration,
    /// Block 0 waits for the erase.
    pub first_block: Duration,
    pub block: Duration,
    pub manifest: Duration,
    pub control: Duration,
    /// Pause between the last HID access and 0xF2. The proven flash sent
    /// 0xF2 with nothing else talking to the DAC.
    pub settle: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            reenumerate: Duration::from_secs(8),
            runtime_return: Duration::from_secs(120),
            poll: Duration::from_millis(100),
            poll_min: Duration::from_millis(10),
            first_block: Duration::from_secs(900),
            block: Duration::from_secs(30),
            manifest: Duration::from_secs(120),
            control: Duration::from_secs(5),
            settle: Duration::from_secs(2),
        }
    }
}

/// How far the flash got when it failed. Decides the recovery advice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// Nothing was sent to the device.
    Preflight,
    /// 0xF2 was sent; the device did not show up in DFU mode.
    EnterDfu,
    /// In DFU mode; the image may be partly written.
    Download,
    /// The image was written; the device did not come back in runtime mode.
    Return,
}

impl fmt::Display for Stage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Stage::Preflight => "preflight",
            Stage::EnterDfu => "entering DFU mode",
            Stage::Download => "download",
            Stage::Return => "return to normal mode",
        })
    }
}

#[derive(Debug, Error)]
#[error("{stage}: {kind}")]
pub struct FlashError {
    pub stage: Stage,
    #[source]
    pub kind: FlashErrorKind,
}

#[derive(Debug, Error)]
pub enum FlashErrorKind {
    #[error(transparent)]
    Usb(#[from] UsbError),
    #[error("{request}: {source}")]
    Transfer {
        request: &'static str,
        #[source]
        source: XferError,
    },
    #[error("no E50 II on the USB bus")]
    NoDevice,
    #[error("no E50 II with serial {0:?} on the USB bus")]
    NoSuchSerial(String),
    #[error("{0} E50 II units are connected; pick one by serial")]
    Ambiguous(usize),
    #[error("the E50 II has no DFU interface (is it in UAC1 mode?)")]
    NoDfuInterface,
    #[error("the E50 II is already in DFU mode; retry in recovery mode")]
    AlreadyInDfu,
    #[error("the E50 II is in normal mode, not DFU mode")]
    NotInDfu,
    #[error("a device in DFU mode has serial {found:?}, not {expected:?}; refusing to flash it")]
    SerialMismatch { expected: String, found: String },
    #[error("{0} devices appeared in DFU mode without a serial; cannot tell which is ours")]
    UnidentifiedDfu(usize),
    #[error("no E50 II appeared in {mode} mode within {secs} s")]
    Timeout { mode: &'static str, secs: u64 },
    #[error(
        "the DAC did not answer the enter-DFU request (0xF2) and stayed in normal mode: it was \
         probably already stuck, because something sent it a DFU request since it last started"
    )]
    StuckBeforeEnter,
    #[error("other programs have the DAC open over USB ({}); close them first", .0.join(", "))]
    InUse(Vec<String>),
    #[error("bad GETSTATUS reply ({0} bytes)")]
    ShortStatus(usize),
    #[error("DFU status {status}, state {state} ({name}) during {during}", name = state::name(*state))]
    Status {
        status: u8,
        state: u8,
        during: &'static str,
    },
    #[error("cannot bring the DFU state machine from {state} ({name}) to dfuIDLE", name = state::name(*state))]
    Unrecoverable { state: u8 },
    #[error("block {0} was not accepted after a retry")]
    BlockRejected(u16),
    #[error("image has {0} blocks; DFU block numbers only go to 65535")]
    TooManyBlocks(usize),
    #[error("timed out waiting for {0}")]
    Wait(&'static str),
}

fn fail(stage: Stage, kind: impl Into<FlashErrorKind>) -> FlashError {
    FlashError {
        stage,
        kind: kind.into(),
    }
}

/// Which device to flash.
#[derive(Debug, Clone, Default)]
pub struct Target {
    /// The USB serial of the DAC that was checked over HID. Required
    /// whenever the device reports one.
    pub serial: Option<String>,
    /// Allow starting with the device already in DFU mode (recovery after
    /// a failed flash). Otherwise a DFU-mode device is refused.
    pub recover: bool,
}

/// Progress reports, in order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Progress {
    /// Sending 0xF2.
    EnteringDfu,
    /// The device is in DFU mode. `serial_matched` is false when it shows
    /// no serial in DFU mode and was accepted as the only E50 II present.
    InDfuMode {
        serial_matched: bool,
    },
    /// Block 0 sent; the DAC is erasing (can take minutes).
    Erasing,
    Writing {
        sent: usize,
        total: usize,
    },
    Manifesting,
    /// Sending 0xF3; waiting for the DAC to boot the new firmware.
    Leaving,
    Returned {
        bcd_device: u16,
    },
}

/// The device after a successful flash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Outcome {
    pub bcd_device: u16,
    pub serial: Option<String>,
    /// Whether the DFU-mode device showed the same serial (false: it had
    /// none and was the only E50 II present).
    pub dfu_serial_matched: bool,
}

/// Pick the device to flash from a scan. Sends nothing.
pub fn select_target<'a>(
    devices: &'a [UsbDevice],
    target: &Target,
) -> Result<&'a UsbDevice, FlashErrorKind> {
    if devices.is_empty() {
        return Err(FlashErrorKind::NoDevice);
    }
    let matching: Vec<&UsbDevice> = match &target.serial {
        Some(s) => devices
            .iter()
            .filter(|d| d.serial.as_deref() == Some(s.as_str()))
            .collect(),
        None => devices.iter().collect(),
    };
    let dev = match matching.as_slice() {
        [d] => *d,
        [] => {
            // In recovery, a DFU-mode device may not report the serial.
            let unnamed: Vec<&UsbDevice> = devices
                .iter()
                .filter(|d| d.serial.is_none() && d.in_dfu_mode())
                .collect();
            match (target.recover, unnamed.as_slice(), devices.len()) {
                (true, [d], 1) => *d,
                _ => {
                    return Err(FlashErrorKind::NoSuchSerial(
                        target.serial.clone().unwrap_or_default(),
                    ));
                }
            }
        }
        many => return Err(FlashErrorKind::Ambiguous(many.len())),
    };
    match dev.dfu {
        None => Err(FlashErrorKind::NoDfuInterface),
        Some(d) if d.protocol == PROTOCOL_DFU && !target.recover => {
            Err(FlashErrorKind::AlreadyInDfu)
        }
        Some(d) if d.protocol != PROTOCOL_DFU && target.recover => Err(FlashErrorKind::NotInDfu),
        Some(d) if d.protocol != PROTOCOL_DFU && d.protocol != PROTOCOL_RUNTIME => {
            Err(FlashErrorKind::NoDfuInterface)
        }
        Some(_) => Ok(dev),
    }
}

/// Which re-enumerated device is ours. A device showing a different serial
/// is never taken; one showing none is taken only if it is the only E50 II
/// on the bus.
fn find_reenumerated<'a>(
    devices: &'a [UsbDevice],
    serial: Option<&str>,
    want_protocol: u8,
) -> Result<Option<(&'a UsbDevice, bool)>, FlashErrorKind> {
    let ready: Vec<&UsbDevice> = devices
        .iter()
        .filter(|d| d.dfu.is_some_and(|i| i.protocol == want_protocol))
        .collect();
    let Some(expected) = serial else {
        return match ready.as_slice() {
            [] => Ok(None),
            [d] if devices.len() == 1 => Ok(Some((*d, false))),
            _ => Err(FlashErrorKind::UnidentifiedDfu(ready.len())),
        };
    };
    if let Some(d) = ready.iter().find(|d| d.serial.as_deref() == Some(expected)) {
        return Ok(Some((*d, true)));
    }
    let unnamed: Vec<&&UsbDevice> = ready.iter().filter(|d| d.serial.is_none()).collect();
    match (unnamed.as_slice(), devices.len()) {
        ([d], 1) => Ok(Some((**d, false))),
        ([], _) => {
            if let Some(other) = ready.iter().find_map(|d| d.serial.clone()) {
                // Only fatal once our device is gone from the bus: the
                // other unit may simply be a second DAC.
                if !devices
                    .iter()
                    .any(|d| d.serial.as_deref() == Some(expected))
                {
                    return Err(FlashErrorKind::SerialMismatch {
                        expected: expected.to_owned(),
                        found: other,
                    });
                }
            }
            Ok(None)
        }
        (many, _) => Err(FlashErrorKind::UnidentifiedDfu(many.len())),
    }
}

/// Poll the bus until our device shows `want_protocol`.
fn wait_for<U: Usb>(
    usb: &mut U,
    serial: Option<&str>,
    want_protocol: u8,
    limit: Duration,
    poll: Duration,
) -> Result<(UsbDevice, bool), FlashErrorKind> {
    let start = usb.elapsed();
    loop {
        match usb.scan() {
            Ok(devices) => {
                if let Some((d, matched)) = find_reenumerated(&devices, serial, want_protocol)? {
                    return Ok((d.clone(), matched));
                }
            }
            // The bus can be briefly unreadable while the device drops off.
            Err(e) => tracing::debug!("scan while waiting: {e}"),
        }
        if usb.elapsed() - start >= limit {
            return Err(FlashErrorKind::Timeout {
                mode: if want_protocol == PROTOCOL_DFU {
                    "DFU"
                } else {
                    "normal"
                },
                secs: limit.as_secs(),
            });
        }
        usb.sleep(poll);
    }
}

/// A runtime-mode DFU interface. The only thing it can do is send 0xF2,
/// once: that is the device's rule, and the type enforces it.
struct RuntimeHandle<L: Link> {
    link: L,
}

impl<L: Link> RuntimeHandle<L> {
    /// Send 0xF2. Returns true if it timed out: a DAC that is already
    /// wedged does that (2026-12-05), while a healthy one answers or drops
    /// off the bus.
    fn enter_dfu(mut self, timing: &Timing) -> bool {
        // The device may drop off the bus while answering; that is expected
        // and the re-enumeration wait decides what happened.
        match self
            .link
            .control_out(request::ENTER_DFU, 0, &[], timing.control)
        {
            Ok(()) => false,
            Err(e) => {
                tracing::debug!("0xF2 ended with {e} (device detaching?)");
                e == XferError::Timeout
            }
        }
    }
}

/// A DFU-mode interface.
struct DfuSession<'t, L: Link> {
    link: L,
    timing: &'t Timing,
}

struct Status {
    status: u8,
    poll: Duration,
    state: u8,
}

impl<L: Link> DfuSession<'_, L> {
    fn out(
        &mut self,
        req: u8,
        value: u16,
        data: &[u8],
        name: &'static str,
    ) -> Result<(), FlashErrorKind> {
        self.link
            .control_out(req, value, data, self.timing.control)
            .map_err(|source| FlashErrorKind::Transfer {
                request: name,
                source,
            })
    }

    fn get_status(&mut self) -> Result<Status, XferError> {
        let raw = self
            .link
            .control_in(request::GETSTATUS, 0, 6, self.timing.control)?;
        if raw.len() < 6 {
            return Err(XferError::Other(format!(
                "GETSTATUS returned {} bytes",
                raw.len()
            )));
        }
        let poll_ms = u32::from(raw[1]) | u32::from(raw[2]) << 8 | u32::from(raw[3]) << 16;
        Ok(Status {
            status: raw[0],
            poll: Duration::from_millis(u64::from(poll_ms)),
            state: raw[4],
        })
    }

    fn get_state(&mut self) -> Result<u8, FlashErrorKind> {
        let raw = self
            .link
            .control_in(request::GETSTATE, 0, 1, self.timing.control)
            .map_err(|source| FlashErrorKind::Transfer {
                request: "GETSTATE",
                source,
            })?;
        raw.first().copied().ok_or(FlashErrorKind::ShortStatus(0))
    }

    /// Bring the state machine to dfuIDLE, as the web app does.
    fn prepare_idle(&mut self) -> Result<(), FlashErrorKind> {
        let s = self.get_state()?;
        if s == state::DFU_IDLE {
            return Ok(());
        }
        match s {
            state::ERROR => self.out(request::CLRSTATUS, 0, &[], "CLRSTATUS")?,
            state::DNLOAD_IDLE | state::UPLOAD_IDLE => self.out(request::ABORT, 0, &[], "ABORT")?,
            _ => return Err(FlashErrorKind::Unrecoverable { state: s }),
        }
        let s = self.get_state()?;
        if s != state::DFU_IDLE {
            return Err(FlashErrorKind::Unrecoverable { state: s });
        }
        Ok(())
    }

    /// Poll after a DNLOAD block. `Ok(true)` once the block is accepted;
    /// `Ok(false)` if the device is back in dfuIDLE after a failed transfer
    /// (the caller resends).
    fn wait_block<U: Usb>(
        &mut self,
        usb: &mut U,
        long: bool,
        transfer_failed: bool,
    ) -> Result<bool, FlashErrorKind> {
        let limit = if long {
            self.timing.first_block
        } else {
            self.timing.block
        };
        let start = usb.elapsed();
        while usb.elapsed() - start <= limit {
            let st = match self.get_status() {
                Ok(s) => s,
                Err(e) if long => {
                    // Busy erasing and not answering; keep polling.
                    tracing::debug!("GETSTATUS during erase: {e}");
                    usb.sleep(self.timing.poll);
                    continue;
                }
                Err(source) => {
                    return Err(FlashErrorKind::Transfer {
                        request: "GETSTATUS",
                        source,
                    });
                }
            };
            if st.status != 0 || st.state == state::ERROR {
                return Err(FlashErrorKind::Status {
                    status: st.status,
                    state: st.state,
                    during: "download",
                });
            }
            match st.state {
                state::DNLOAD_IDLE => return Ok(true),
                state::DFU_IDLE if transfer_failed => return Ok(false),
                state::DNLOAD_SYNC | state::DNBUSY => usb.sleep(st.poll.max(self.timing.poll_min)),
                s => {
                    return Err(FlashErrorKind::Status {
                        status: 0,
                        state: s,
                        during: "download",
                    });
                }
            }
        }
        Err(FlashErrorKind::Wait("the DAC to accept a block"))
    }

    fn send_block<U: Usb>(
        &mut self,
        usb: &mut U,
        n: u16,
        block: &[u8],
    ) -> Result<(), FlashErrorKind> {
        for attempt in 0..2 {
            let mut failed = false;
            if let Err(source) =
                self.link
                    .control_out(request::DNLOAD, n, block, self.timing.control)
            {
                // Block 0 may time out while the chip erases.
                if n != 0 {
                    return Err(FlashErrorKind::Transfer {
                        request: "DNLOAD",
                        source,
                    });
                }
                tracing::warn!("block 0 transfer error (erasing?): {source}");
                failed = true;
            }
            if self.wait_block(usb, n == 0 || attempt > 0, failed)? {
                return Ok(());
            }
            tracing::warn!("block {n} not accepted; resending");
        }
        Err(FlashErrorKind::BlockRejected(n))
    }

    fn finish<U: Usb>(&mut self, usb: &mut U, blocks: u16) -> Result<(), FlashErrorKind> {
        self.out(request::DNLOAD, blocks, &[], "final DNLOAD")?;
        let start = usb.elapsed();
        while usb.elapsed() - start <= self.timing.manifest {
            let st = self
                .get_status()
                .map_err(|source| FlashErrorKind::Transfer {
                    request: "GETSTATUS",
                    source,
                })?;
            if st.status != 0 || st.state == state::ERROR {
                return Err(FlashErrorKind::Status {
                    status: st.status,
                    state: st.state,
                    during: "manifestation",
                });
            }
            match st.state {
                state::DFU_IDLE | state::MANIFEST_WAIT_RESET => return Ok(()),
                state::MANIFEST_SYNC | state::MANIFEST => {
                    usb.sleep(st.poll.max(self.timing.poll_min))
                }
                s => {
                    return Err(FlashErrorKind::Status {
                        status: 0,
                        state: s,
                        during: "manifestation",
                    });
                }
            }
        }
        Err(FlashErrorKind::Wait("manifestation"))
    }
}

/// Number of DNLOAD blocks for an image.
pub fn block_count(len: usize) -> usize {
    len.div_ceil(BLOCK)
}

/// Human-readable plan, for `--dry-run`. Sends nothing.
pub fn plan(image: &Image, recover: bool) -> Vec<String> {
    let mut steps = Vec::new();
    if !recover {
        steps
            .push("send 0xF2 (enter DFU mode) as the first and only request in normal mode".into());
        steps.push("wait up to 8 s for the DAC to re-enumerate in DFU mode (protocol 2)".into());
    }
    steps.extend([
        "check the DFU-mode device is the same DAC (serial)".into(),
        "GETSTATE; CLRSTATUS or ABORT if needed to reach dfuIDLE".into(),
        "send 0xF4 with wValue 0 (select image 0)".into(),
        format!(
            "DNLOAD {} blocks of 64 bytes ({} bytes, last block zero-padded), GETSTATUS after each; block 0 may take up to 15 min while the flash erases",
            block_count(image.len()),
            image.len()
        ),
        "zero-length DNLOAD; wait for manifestation".into(),
        "send 0xF3 (leave DFU mode); wait up to 120 s for the DAC to come back".into(),
        "read the new version from the USB descriptor".into(),
    ]);
    steps
}

/// Flash `image` to the E50 II picked by `target`.
///
/// On a failure in [`Stage::Download`], 0xF3 is not sent, like the web app:
/// the DAC stays in DFU mode so the flash can be retried with
/// `target.recover`.
pub fn flash<U: Usb>(
    usb: &mut U,
    target: &Target,
    image: &Image,
    timing: &Timing,
    progress: &mut dyn FnMut(Progress),
) -> Result<Outcome, FlashError> {
    let blocks = block_count(image.len());
    if blocks > usize::from(u16::MAX) {
        return Err(fail(
            Stage::Preflight,
            FlashErrorKind::TooManyBlocks(blocks),
        ));
    }
    let devices = usb.scan().map_err(|e| fail(Stage::Preflight, e))?;
    let dev = select_target(&devices, target)
        .map_err(|k| fail(Stage::Preflight, k))?
        .clone();
    // The serial to follow across re-enumeration.
    let serial = dev.serial.clone().or_else(|| target.serial.clone());

    let users = usb.other_users(&dev);
    if !users.is_empty() {
        return Err(fail(Stage::Preflight, FlashErrorKind::InUse(users)));
    }

    let (dfu_dev, matched) = if dev.in_runtime_mode() {
        usb.sleep(timing.settle);
        let link = usb.open(&dev).map_err(|e| fail(Stage::Preflight, e))?;
        progress(Progress::EnteringDfu);
        let timed_out = RuntimeHandle { link }.enter_dfu(timing);
        wait_for(
            usb,
            serial.as_deref(),
            PROTOCOL_DFU,
            timing.reenumerate,
            timing.poll,
        )
        .map_err(|k| match k {
            // No reply and no DFU mode: it was wedged before we started.
            FlashErrorKind::Timeout { .. } if timed_out => {
                fail(Stage::EnterDfu, FlashErrorKind::StuckBeforeEnter)
            }
            k => fail(Stage::EnterDfu, k),
        })?
    } else {
        let matched = dev.serial.is_some();
        (dev, matched)
    };
    progress(Progress::InDfuMode {
        serial_matched: matched,
    });

    let link = usb.open(&dfu_dev).map_err(|e| fail(Stage::Download, e))?;
    let mut s = DfuSession { link, timing };
    let stage = Stage::Download;
    // One status read first, as the web app does in DFU mode (harmless
    // there; only runtime mode wedges on it).
    match s.get_status() {
        Ok(st) => tracing::debug!(
            "GETSTATUS status={} state={} ({})",
            st.status,
            st.state,
            state::name(st.state)
        ),
        Err(e) => tracing::debug!("initial GETSTATUS: {e}"),
    }
    s.prepare_idle().map_err(|k| fail(stage, k))?;
    s.out(request::SELECT_IMAGE, 0, &[], "select image (0xF4)")
        .map_err(|k| fail(stage, k))?;

    let bytes = image.bytes();
    let mut buf = [0u8; BLOCK];
    for (n, chunk) in bytes.chunks(BLOCK).enumerate() {
        buf.fill(0);
        buf[..chunk.len()].copy_from_slice(chunk);
        let n16 = u16::try_from(n).expect("checked above");
        if n == 0 {
            progress(Progress::Erasing);
        }
        s.send_block(usb, n16, &buf).map_err(|k| fail(stage, k))?;
        progress(Progress::Writing {
            sent: (n * BLOCK + chunk.len()).min(bytes.len()),
            total: bytes.len(),
        });
    }
    progress(Progress::Manifesting);
    let n_blocks = u16::try_from(blocks).expect("checked above");
    s.finish(usb, n_blocks).map_err(|k| fail(stage, k))?;

    progress(Progress::Leaving);
    if let Err(e) = s
        .link
        .control_out(request::LEAVE_DFU, 0, &[], timing.control)
    {
        tracing::debug!("0xF3 ended with {e} (device rebooting?)");
    }
    drop(s);
    let (back, _) = wait_for(
        usb,
        serial.as_deref(),
        PROTOCOL_RUNTIME,
        timing.runtime_return,
        timing.poll,
    )
    .map_err(|k| fail(Stage::Return, k))?;
    progress(Progress::Returned {
        bcd_device: back.bcd_device,
    });
    Ok(Outcome {
        bcd_device: back.bcd_device,
        serial: back.serial,
        dfu_serial_matched: matched,
    })
}

#[cfg(test)]
#[path = "dfu_tests.rs"]
mod tests;
