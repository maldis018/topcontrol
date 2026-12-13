//! Firmware updates for the TOPPING E50 II: Topping's release catalog,
//! image checks, and the USB DFU flow.
//!
//! This crate is the only place in the workspace that can send USB control
//! requests, and it is separate from the HID path (`topctl-device`), which
//! cannot. Features:
//!
//! - `online`: query Topping's public API and download images.
//! - `usb`: real USB access through nusb.
//! - `mock`: export the simulated DAC ([`mock`]) for other crates' tests.

#![forbid(unsafe_code)]

pub mod catalog;
pub mod dfu;
pub mod image;
pub mod version;

#[cfg(feature = "online")]
pub mod api;
#[cfg(any(test, feature = "mock"))]
pub mod mock;
#[cfg(feature = "usb")]
pub mod usb;

pub use catalog::Release;
pub use image::{Image, ImageError, Md5Hex};
pub use version::Version;
