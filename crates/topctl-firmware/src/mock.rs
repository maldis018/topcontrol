//! A simulated E50 II for testing the DFU flow without hardware.
//!
//! It models what was seen on the real DAC: any DFU request other than
//! 0xF2 in normal mode wedges it (every later request times out, and it
//! never re-enumerates); 0xF2 makes it drop off the bus and come back in
//! DFU mode with the DFU interface as number 0; block 0 is slow while the
//! flash erases; 0xF3 reboots it into the new firmware after a delay.
//! Time is virtual: [`Usb::sleep`] advances a clock, so a 900 s erase
//! costs nothing.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use crate::dfu::{
    BLOCK, DfuInterface, Link, PROTOCOL_DFU, PROTOCOL_RUNTIME, Usb, UsbDevice, UsbError, XferError,
    request, state,
};

/// DFU status codes used by the mock.
const OK: u8 = 0;
const ERR_WRITE: u8 = 0x03;
const ERR_STALLED: u8 = 0x0F;

#[derive(Debug, Clone)]
pub struct MockConfig {
    pub serial: Option<String>,
    /// Serial shown in DFU mode (`None`: no serial string).
    pub serial_in_dfu: Option<String>,
    pub bcd_before: u16,
    pub bcd_after: u16,
    /// Start already in DFU mode (after a failed flash).
    pub start_in_dfu: bool,
    /// Off the bus between 0xF2 and DFU mode.
    pub enter_delay: Duration,
    /// Off the bus between 0xF3 and normal mode.
    pub return_delay: Duration,
    /// GETSTATUS answers dfuDNBUSY this many times after block 0.
    pub erase_busy_polls: u32,
    /// bwPollTimeout reported while busy.
    pub busy_poll_ms: u32,
    /// GETSTATUS fails (times out) this many times right after block 0.
    pub erase_status_errors: u32,
    /// The block 0 DNLOAD transfer itself reports a timeout (data still
    /// lands, as when the device stalls the status stage while erasing).
    pub block0_transfer_error: bool,
    /// Report a write error on this block.
    pub fail_block: Option<u16>,
    /// Ignore 0xF2 (never enters DFU mode).
    pub ignore_enter: bool,
    /// Never come back after 0xF3.
    pub never_return: bool,
    /// Other 152a:8750 devices on the bus.
    pub others: Vec<UsbDevice>,
    /// Advance the clock this much per control transfer.
    pub transfer_cost: Duration,
    /// Already wedged before the flash starts (something probed the DFU
    /// interface since it enumerated).
    pub start_wedged: bool,
    /// Reported by [`Usb::other_users`].
    pub other_users: Vec<String>,
}

impl Default for MockConfig {
    fn default() -> Self {
        Self {
            serial: Some("MOCK0001".into()),
            serial_in_dfu: Some("MOCK0001".into()),
            bcd_before: 0x0169,
            bcd_after: 0x0169,
            start_in_dfu: false,
            enter_delay: Duration::from_millis(1500),
            return_delay: Duration::from_secs(30),
            erase_busy_polls: 50,
            busy_poll_ms: 200,
            erase_status_errors: 0,
            block0_transfer_error: false,
            fail_block: None,
            ignore_enter: false,
            never_return: false,
            others: Vec::new(),
            transfer_cost: Duration::from_millis(1),
            start_wedged: false,
            other_users: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Runtime,
    /// A runtime request other than 0xF2 arrived first.
    Wedged,
    Absent,
    Dfu,
}

/// One control request as the device saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Logged {
    pub mode: Mode,
    pub request: u8,
    pub value: u16,
    pub len: usize,
    pub interface: u8,
    /// Virtual time when it arrived.
    pub at: Duration,
}

#[derive(Debug)]
pub struct MockState {
    pub cfg: MockConfig,
    pub mode: Mode,
    /// When an Absent device appears, and in which mode.
    pending: Option<(Duration, Mode)>,
    pub clock: Duration,
    pub dfu_state: u8,
    pub dfu_status: u8,
    pub bcd: u16,
    pub log: Vec<Logged>,
    pub selected: Option<u16>,
    next_block: u16,
    pub received: Vec<u8>,
    pub manifested: bool,
    busy_left: u32,
    status_errors_left: u32,
    manifest_left: u32,
    /// Bumped on every re-enumeration; links from before go stale.
    generation: u32,
}

impl MockState {
    fn settle(&mut self) {
        if let Some((at, mode)) = self.pending
            && self.clock >= at
        {
            self.mode = mode;
            self.pending = None;
            if mode == Mode::Dfu {
                self.dfu_state = state::DFU_IDLE;
                self.dfu_status = OK;
            }
        }
    }

    fn reenumerate(&mut self, after: Duration, mode: Mode) {
        self.mode = Mode::Absent;
        self.generation += 1;
        self.pending = Some((self.clock + after, mode));
    }

    fn device(&self) -> Option<UsbDevice> {
        match self.mode {
            Mode::Runtime | Mode::Wedged => Some(UsbDevice {
                location: "mock:1".into(),
                serial: self.cfg.serial.clone(),
                bcd_device: self.bcd,
                dfu: Some(DfuInterface {
                    number: 2,
                    protocol: PROTOCOL_RUNTIME,
                }),
                port: Some("mock-1".into()),
            }),
            Mode::Dfu => Some(UsbDevice {
                location: "mock:1".into(),
                serial: self.cfg.serial_in_dfu.clone(),
                bcd_device: self.bcd,
                dfu: Some(DfuInterface {
                    number: 0,
                    protocol: PROTOCOL_DFU,
                }),
                port: Some("mock-1".into()),
            }),
            Mode::Absent => None,
        }
    }

    fn stall(&mut self) -> XferError {
        self.dfu_state = state::ERROR;
        self.dfu_status = ERR_STALLED;
        XferError::Stall
    }

    fn handle_out(&mut self, req: u8, value: u16, data: &[u8]) -> Result<(), XferError> {
        match self.mode {
            Mode::Absent => return Err(XferError::Disconnected),
            Mode::Wedged => return Err(XferError::Timeout),
            Mode::Runtime => {
                if req == request::ENTER_DFU && value == 0 && data.is_empty() {
                    if !self.cfg.ignore_enter {
                        let d = self.cfg.enter_delay;
                        self.reenumerate(d, Mode::Dfu);
                    }
                    return Ok(());
                }
                self.mode = Mode::Wedged;
                return Err(XferError::Timeout);
            }
            Mode::Dfu => {}
        }
        match req {
            request::CLRSTATUS => {
                if self.dfu_state == state::ERROR {
                    self.dfu_state = state::DFU_IDLE;
                    self.dfu_status = OK;
                }
                Ok(())
            }
            request::ABORT => {
                self.dfu_state = state::DFU_IDLE;
                Ok(())
            }
            request::SELECT_IMAGE if self.dfu_state == state::DFU_IDLE => {
                self.selected = Some(value);
                Ok(())
            }
            request::DNLOAD if !data.is_empty() => {
                let first = value == 0 && self.dfu_state == state::DFU_IDLE;
                let next = value == self.next_block && self.dfu_state == state::DNLOAD_IDLE;
                if self.selected != Some(0) || data.len() != BLOCK || !(first || next) {
                    return Err(self.stall());
                }
                if self.cfg.fail_block == Some(value) {
                    self.dfu_state = state::ERROR;
                    self.dfu_status = ERR_WRITE;
                    return Ok(());
                }
                if first {
                    self.received.clear();
                    self.busy_left = self.cfg.erase_busy_polls;
                    self.status_errors_left = self.cfg.erase_status_errors;
                }
                self.received.extend_from_slice(data);
                self.next_block = value + 1;
                self.dfu_state = state::DNLOAD_SYNC;
                if first && self.cfg.block0_transfer_error {
                    self.cfg.block0_transfer_error = false;
                    return Err(XferError::Timeout);
                }
                Ok(())
            }
            request::DNLOAD => {
                if self.dfu_state != state::DNLOAD_IDLE || value != self.next_block {
                    return Err(self.stall());
                }
                self.dfu_state = state::MANIFEST_SYNC;
                self.manifest_left = 2;
                Ok(())
            }
            request::LEAVE_DFU => {
                if !self.cfg.never_return {
                    if self.manifested {
                        self.bcd = self.cfg.bcd_after;
                    }
                    let d = self.cfg.return_delay;
                    self.reenumerate(d, Mode::Runtime);
                } else {
                    self.mode = Mode::Absent;
                    self.generation += 1;
                }
                Ok(())
            }
            _ => Err(self.stall()),
        }
    }

    fn handle_in(&mut self, req: u8, _value: u16, len: u16) -> Result<Vec<u8>, XferError> {
        match self.mode {
            Mode::Absent => return Err(XferError::Disconnected),
            Mode::Wedged => return Err(XferError::Timeout),
            Mode::Runtime => {
                // The real device answers once, then wedges.
                self.mode = Mode::Wedged;
                return Ok(vec![0, 0, 0, 0, 0, 0][..usize::from(len).min(6)].to_vec());
            }
            Mode::Dfu => {}
        }
        match req {
            request::GETSTATE if len >= 1 => Ok(vec![self.dfu_state]),
            request::GETSTATUS if len >= 6 => {
                if self.status_errors_left > 0 {
                    self.status_errors_left -= 1;
                    return Err(XferError::Timeout);
                }
                let mut poll = 0u32;
                match self.dfu_state {
                    state::DNLOAD_SYNC | state::DNBUSY => {
                        if self.busy_left > 0 {
                            self.busy_left -= 1;
                            self.dfu_state = state::DNBUSY;
                            poll = self.cfg.busy_poll_ms;
                        } else {
                            self.dfu_state = state::DNLOAD_IDLE;
                        }
                    }
                    state::MANIFEST_SYNC | state::MANIFEST => {
                        if self.manifest_left > 0 {
                            self.manifest_left -= 1;
                            self.dfu_state = state::MANIFEST;
                            poll = 100;
                        } else {
                            // Manifestation tolerant: back to dfuIDLE.
                            self.dfu_state = state::DFU_IDLE;
                            self.manifested = true;
                        }
                    }
                    _ => {}
                }
                let p = poll.to_le_bytes();
                Ok(vec![self.dfu_status, p[0], p[1], p[2], self.dfu_state, 0])
            }
            _ => Err(self.stall()),
        }
    }
}

/// The simulated bus. Clone it to keep a handle for assertions.
#[derive(Debug, Clone)]
pub struct MockUsb {
    pub state: Rc<RefCell<MockState>>,
}

impl MockUsb {
    pub fn new(cfg: MockConfig) -> Self {
        let mode = if cfg.start_in_dfu {
            Mode::Dfu
        } else if cfg.start_wedged {
            Mode::Wedged
        } else {
            Mode::Runtime
        };
        let bcd = cfg.bcd_before;
        Self {
            state: Rc::new(RefCell::new(MockState {
                cfg,
                mode,
                pending: None,
                clock: Duration::ZERO,
                dfu_state: state::DFU_IDLE,
                dfu_status: OK,
                bcd,
                log: Vec::new(),
                selected: None,
                next_block: 0,
                received: Vec::new(),
                manifested: false,
                busy_left: 0,
                status_errors_left: 0,
                manifest_left: 0,
                generation: 0,
            })),
        }
    }
}

pub struct MockLink {
    state: Rc<RefCell<MockState>>,
    interface: u8,
    generation: u32,
}

impl MockLink {
    fn pre(&self, req: u8, value: u16, len: usize) -> Result<(), XferError> {
        let mut s = self.state.borrow_mut();
        let cost = s.cfg.transfer_cost;
        s.clock += cost;
        s.settle();
        let mode = if s.generation == self.generation {
            s.mode
        } else {
            Mode::Absent
        };
        let at = s.clock;
        s.log.push(Logged {
            mode,
            request: req,
            value,
            len,
            interface: self.interface,
            at,
        });
        if !request::ALLOWED.contains(&req) {
            return Err(XferError::Refused(req));
        }
        if s.generation != self.generation {
            return Err(XferError::Disconnected);
        }
        Ok(())
    }
}

impl Link for MockLink {
    fn control_out(
        &mut self,
        req: u8,
        value: u16,
        data: &[u8],
        _timeout: Duration,
    ) -> Result<(), XferError> {
        self.pre(req, value, data.len())?;
        self.state.borrow_mut().handle_out(req, value, data)
    }

    fn control_in(
        &mut self,
        req: u8,
        value: u16,
        length: u16,
        _timeout: Duration,
    ) -> Result<Vec<u8>, XferError> {
        self.pre(req, value, usize::from(length))?;
        self.state.borrow_mut().handle_in(req, value, length)
    }
}

impl Usb for MockUsb {
    type Link = MockLink;

    fn scan(&mut self) -> Result<Vec<UsbDevice>, UsbError> {
        let mut s = self.state.borrow_mut();
        s.settle();
        let mut out: Vec<UsbDevice> = s.device().into_iter().collect();
        out.extend(s.cfg.others.iter().cloned());
        Ok(out)
    }

    fn open(&mut self, dev: &UsbDevice) -> Result<MockLink, UsbError> {
        let mut s = self.state.borrow_mut();
        s.settle();
        let ours = s.device().ok_or(UsbError::NotFound)?;
        if ours.location != dev.location {
            return Err(UsbError::Other(
                "mock: only the simulated DAC can be opened".into(),
            ));
        }
        let interface = ours.dfu.map_or(0, |d| d.number);
        Ok(MockLink {
            state: Rc::clone(&self.state),
            interface,
            generation: s.generation,
        })
    }

    fn sleep(&mut self, d: Duration) {
        let mut s = self.state.borrow_mut();
        s.clock += d;
        s.settle();
    }

    fn elapsed(&self) -> Duration {
        self.state.borrow().clock
    }

    fn other_users(&mut self, _dev: &UsbDevice) -> Vec<String> {
        self.state.borrow().cfg.other_users.clone()
    }
}
