//! macOS desktop integration: CoreAudio and the volume keys. Only
//! `ffi_*.rs` may use `unsafe`.

#[cfg(target_os = "macos")]
mod ffi_audio;
#[cfg(target_os = "macos")]
mod ffi_keys;
pub mod sysdef;

#[cfg(target_os = "macos")]
pub use ffi_audio::connector;
#[cfg(target_os = "macos")]
pub use ffi_keys::EventTap;
