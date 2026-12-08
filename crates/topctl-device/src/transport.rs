//! Byte transports: hidapi (every platform but Android), a callback
//! transport for front ends that own the USB I/O (Android), and an in-memory
//! mock for tests.
//!
//! Writers only accept [`GuardedBytes`], which can only be made from a
//! [`Request`] that passed [`check_outgoing`]. A transport therefore cannot
//! be handed a denied or malformed frame. Every real writer re-checks the
//! bytes with [`check_outgoing`] right before handing them to the OS, and
//! only ever performs plain output-report writes: no feature reports, no
//! control requests, no DFU.

pub mod callback;
#[cfg(not(target_os = "android"))]
pub mod hid;

pub use callback::{CallbackReader, CallbackWriter, ReportFeeder, ReportSink, callback_transport};
#[cfg(not(target_os = "android"))]
pub use hid::{HidapiReader, HidapiWriter, open_hidapi};

use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use topctl_proto::Request;
use topctl_proto::command::{RefusedError, check_outgoing};
use topctl_proto::frame::{FRAME_LEN, Frame, WRITE_LEN};

/// One report as read from the device (zero-padded to 16 bytes).
pub type Report = [u8; FRAME_LEN];

/// Bytes that passed the outgoing guard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GuardedBytes([u8; WRITE_LEN]);

impl GuardedBytes {
    pub fn new(req: &Request, crc: bool) -> Result<Self, RefusedError> {
        let bytes = req.to_hidraw(crc);
        check_outgoing(&bytes)?;
        Ok(Self(bytes))
    }

    pub fn as_bytes(&self) -> &[u8; WRITE_LEN] {
        &self.0
    }
}

pub trait FrameReader: Send {
    /// Wait up to `timeout` for one report. `Ok(None)` on timeout.
    fn read(&mut self, timeout: Duration) -> io::Result<Option<Report>>;
}

pub trait FrameWriter: Send {
    fn write(&mut self, bytes: &GuardedBytes) -> io::Result<()>;
}

/// Decides what a mock device sends back for each frame it receives.
pub type Responder = Box<dyn FnMut(&Frame) -> Vec<Report> + Send>;

#[derive(Default)]
struct MockState {
    inbox: VecDeque<Report>,
    written: Vec<[u8; WRITE_LEN]>,
    closed: bool,
}

/// In-memory device for tests and replays. Clone handles share state.
#[derive(Clone)]
pub struct Mock {
    state: Arc<(Mutex<MockState>, Condvar)>,
    responder: Arc<Mutex<Option<Responder>>>,
}

impl Default for Mock {
    fn default() -> Self {
        Self::new()
    }
}

impl Mock {
    pub fn new() -> Self {
        Self {
            state: Arc::new((Mutex::new(MockState::default()), Condvar::new())),
            responder: Arc::new(Mutex::new(None)),
        }
    }

    pub fn set_responder(&self, r: Responder) {
        *self.responder.lock().expect("mock lock") = Some(r);
    }

    pub fn push(&self, report: Report) {
        let (lock, cv) = &*self.state;
        lock.lock().expect("mock lock").inbox.push_back(report);
        cv.notify_all();
    }

    /// Make further reads fail, as an unplug would.
    pub fn close(&self) {
        let (lock, cv) = &*self.state;
        lock.lock().expect("mock lock").closed = true;
        cv.notify_all();
    }

    /// Every frame written so far.
    pub fn written(&self) -> Vec<Frame> {
        let (lock, _) = &*self.state;
        lock.lock()
            .expect("mock lock")
            .written
            .iter()
            .filter_map(|b| Frame::decode(&b[1..]).ok().flatten())
            .collect()
    }

    pub fn split(&self) -> (MockReader, MockWriter) {
        (MockReader(self.clone()), MockWriter(self.clone()))
    }
}

pub struct MockReader(Mock);
pub struct MockWriter(Mock);

impl FrameReader for MockReader {
    fn read(&mut self, timeout: Duration) -> io::Result<Option<Report>> {
        let deadline = Instant::now() + timeout;
        let (lock, cv) = &*self.0.state;
        let mut st = lock.lock().expect("mock lock");
        loop {
            if let Some(r) = st.inbox.pop_front() {
                return Ok(Some(r));
            }
            if st.closed {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "mock closed"));
            }
            let now = Instant::now();
            if now >= deadline {
                return Ok(None);
            }
            st = cv.wait_timeout(st, deadline - now).expect("mock lock").0;
        }
    }
}

impl FrameWriter for MockWriter {
    fn write(&mut self, bytes: &GuardedBytes) -> io::Result<()> {
        check_outgoing(bytes.as_bytes()).map_err(io::Error::other)?;
        let frame = Frame::decode(&bytes.as_bytes()[1..])
            .ok()
            .flatten()
            .ok_or_else(|| io::Error::other("mock got a malformed frame"))?;
        {
            let (lock, _) = &*self.0.state;
            lock.lock()
                .expect("mock lock")
                .written
                .push(*bytes.as_bytes());
        }
        let replies = match self.0.responder.lock().expect("mock lock").as_mut() {
            Some(r) => r(&frame),
            None => Vec::new(),
        };
        for r in replies {
            self.0.push(r);
        }
        Ok(())
    }
}
