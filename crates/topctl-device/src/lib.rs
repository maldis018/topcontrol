//! Transport, discovery and session handling for the TOPPING E50 II.
//! The hidapi transport is used on every platform except Android (on Linux
//! through hidapi's pure-Rust backend over `/dev/hidraw`). On Android the
//! front end owns the USB I/O and supplies it through the
//! [`transport::callback`] transport; hidapi, discovery and the `open*`
//! helpers are not built there. Protocol details live in `topctl-proto`.
//! [`volume`] holds the volume-limit rules (floor, ceiling, steps), kept
//! here so other front ends (such as a planned Android app) can share them.

#![forbid(unsafe_code)]

pub mod discover;
pub mod guard;
pub mod session;
pub mod transport;
pub mod volume;

#[cfg(not(target_os = "android"))]
pub use discover::discover;
pub use discover::{DeviceInfo, select};
pub use session::{ConnectInfo, Incoming, Session, SessionConfig, SessionError, WriteOutcome};

#[cfg(not(target_os = "android"))]
use std::sync::mpsc::Receiver;

#[cfg(not(target_os = "android"))]
use transport::{FrameReader, FrameWriter};

#[cfg(not(target_os = "android"))]
type Pair = (Box<dyn FrameReader>, Box<dyn FrameWriter>);

#[cfg(not(target_os = "android"))]
/// Open the reader and writer for a discovered (or hand-given) interface.
pub fn open_transport(dev: &DeviceInfo) -> std::io::Result<Pair> {
    let (r, w) = transport::open_hidapi(&dev.node)?;
    Ok((Box::new(r), Box::new(w)))
}

#[cfg(not(target_os = "android"))]
/// Open a session on a device.
pub fn open(dev: &DeviceInfo, config: SessionConfig) -> Result<Session, SessionError> {
    let (r, w) = open_transport(dev)?;
    Session::open(r, w, config)
}

#[cfg(not(target_os = "android"))]
/// Open a session and subscribe before the handshake, so connect-time
/// pushes are seen too.
pub fn open_subscribed(
    dev: &DeviceInfo,
    config: SessionConfig,
) -> Result<(Session, Receiver<Incoming>), SessionError> {
    let (r, w) = open_transport(dev)?;
    Session::open_subscribed(r, w, config)
}
