//! Windows desktop integration: WASAPI and the volume keys. Only
//! `ffi_*.rs` may use `unsafe`.

#[cfg(windows)]
mod ffi_audio;
#[cfg(windows)]
mod ffi_keys;
pub mod vk;

#[cfg(windows)]
pub use ffi_audio::connector;
#[cfg(windows)]
pub use ffi_keys::KeyHook;
