//! macOS desktop integration: CoreAudio and the volume keys. Only
//! `ffi_*.rs` may use `unsafe`.
// Until the CoreAudio and event-tap modules use them.
#![cfg_attr(not(test), allow(dead_code))]

pub mod sysdef;
