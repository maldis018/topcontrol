//! Pure protocol code for the TOPPING E50 II HID control channel.
//!
//! No I/O lives here: frames, CRC, command IDs and the deny list, the
//! settings snapshot parser, multi-frame reassembly, and unit conversions.
//! See `topctl-device` for transport and session handling.

#![forbid(unsafe_code)]

pub mod command;
pub mod crc;
pub mod event;
pub mod frame;
pub mod reassembly;
pub mod settings;
pub mod synthetic;
pub mod types;
pub mod volume;

pub use command::{Request, Setting, WriteError};
pub use event::{Change, Event};
pub use frame::{Frame, FrameKind};
pub use reassembly::{Message, Reassembler};
pub use settings::Settings;
pub use volume::Volume;
