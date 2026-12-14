//! macOS desktop integration: CoreAudio and the volume keys. Only
//! `ffi_*.rs` may use `unsafe`.

#[cfg(target_os = "macos")]
mod ffi_audio;
// The key decoder is used once the event tap lands.
#[cfg_attr(not(test), allow(dead_code))]
pub mod sysdef;

#[cfg(target_os = "macos")]
pub use ffi_audio::connector;
