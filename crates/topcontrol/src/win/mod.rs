//! Windows desktop integration: WASAPI and the volume keys. Only
//! `ffi_*.rs` may use `unsafe`.
// Until the WASAPI and keyboard-hook modules use them.
#![cfg_attr(not(test), allow(dead_code))]

pub mod vk;
