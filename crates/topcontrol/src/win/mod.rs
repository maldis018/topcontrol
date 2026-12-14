//! Windows desktop integration: WASAPI and the volume keys. Only
//! `ffi_*.rs` may use `unsafe`.

#[cfg(windows)]
mod ffi_audio;
// The key decoder is used once the keyboard hook lands.
#[cfg_attr(not(test), allow(dead_code))]
pub mod vk;

#[cfg(windows)]
pub use ffi_audio::connector;
