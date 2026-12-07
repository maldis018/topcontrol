//! Transport, discovery and session handling for the TOPPING E50 II.
//! Every platform goes through hidapi (on Linux its pure-Rust backend over
//! `/dev/hidraw`). Protocol details live in `topctl-proto`.

#![forbid(unsafe_code)]

pub mod discover;
pub mod guard;
pub mod session;
pub mod transport;

pub use discover::{DeviceInfo, discover, select};
pub use session::{ConnectInfo, Incoming, Session, SessionConfig, SessionError, WriteOutcome};

use std::sync::mpsc::Receiver;

use transport::{FrameReader, FrameWriter};

type Pair = (Box<dyn FrameReader>, Box<dyn FrameWriter>);

/// Open the reader and writer for a discovered (or hand-given) interface.
pub fn open_transport(dev: &DeviceInfo) -> std::io::Result<Pair> {
    let (r, w) = transport::open_hidapi(&dev.node)?;
    Ok((Box::new(r), Box::new(w)))
}

/// Open a session on a device.
pub fn open(dev: &DeviceInfo, config: SessionConfig) -> Result<Session, SessionError> {
    let (r, w) = open_transport(dev)?;
    Session::open(r, w, config)
}

/// Open a session and subscribe before the handshake, so connect-time
/// pushes are seen too.
pub fn open_subscribed(
    dev: &DeviceInfo,
    config: SessionConfig,
) -> Result<(Session, Receiver<Incoming>), SessionError> {
    let (r, w) = open_transport(dev)?;
    Session::open_subscribed(r, w, config)
}
