//! The volume keys on Windows: a WH_KEYBOARD_LL hook on its own thread.
//! While the keys are taken it swallows VK_VOLUME_UP, _DOWN and _MUTE, so
//! Windows neither changes its volume nor shows its flyout, and forwards
//! them to the controller. `unsafe` is allowed here and in ffi_audio.rs
//! only (docs/gui-design.md, "Unsafe code").
//!
//! The hook proc gets no user pointer, so its state is static. Windows
//! silently removes a low-level hook whose proc is slow
//! (`LowLevelHooksTimeout`), so the proc only reads atomics, decodes and
//! sends on a channel. Like the macOS tap, the hook thread starts on the
//! first `take_over` and then stays. No permission is needed, but the hook
//! doesn't see keys while an elevated window has focus; Windows handles
//! them then. A crash can't leave the keys stuck: the hook goes away with
//! the process.
#![allow(unsafe_code)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock};

use anyhow::{Result, anyhow};
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, HC_ACTION, KBDLLHOOKSTRUCT, MSG, SetWindowsHookExW,
    WH_KEYBOARD_LL, WM_KEYDOWN, WM_SYSKEYDOWN,
};

use super::vk::Decoder;
use crate::ctl::{Decoded, Key, Press, VolumeKeys};

static TAKEN: AtomicBool = AtomicBool::new(false);
static TX: Mutex<Option<Sender<(Key, Press)>>> = Mutex::new(None);
static DECODER: Mutex<Decoder> = Mutex::new(Decoder::new());
static STARTED: OnceLock<Result<(), String>> = OnceLock::new();

/// Whether to swallow one key event; the hook's only logic, kept out of
/// the `unsafe` code.
fn handle(vk_code: u32, message: u32) -> bool {
    if !TAKEN.load(Ordering::SeqCst) {
        return false;
    }
    let down = matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN);
    let decoded = DECODER
        .lock()
        .map(|mut d| d.decode(vk_code, down))
        .unwrap_or(Decoded::Other);
    match decoded {
        Decoded::Other => false,
        Decoded::Release => true,
        Decoded::Press(k, p) => {
            if let Some(tx) = TX.lock().ok().and_then(|g| g.clone()) {
                let _ = tx.send((k, p));
            }
            true
        }
    }
}

unsafe extern "system" fn hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for WH_KEYBOARD_LL with HC_ACTION, `lparam` points at a
        // KBDLLHOOKSTRUCT that is valid for the duration of the call.
        let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        if handle(kb.vkCode, wparam.0 as u32) {
            return LRESULT(1);
        }
    }
    // SAFETY: passing the event on, as the hook contract requires.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

fn start() -> Result<(), String> {
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("key-hook".into())
        .spawn(move || {
            // SAFETY: installs a global low-level hook whose proc is in
            // this module; this thread then runs the message loop that
            // low-level hooks are called from.
            let hooked = unsafe {
                GetModuleHandleW(None)
                    .and_then(|m| SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), Some(m.into()), 0))
            };
            if let Err(e) = hooked {
                let _ = ready_tx.send(Err(format!("SetWindowsHookExW: {e}")));
                return;
            }
            let _ = ready_tx.send(Ok(()));
            let mut msg = MSG::default();
            // SAFETY: a standard message loop on this thread; `msg` lives
            // for each call.
            while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {}
        })
        .map_err(|e| e.to_string())?;
    ready_rx.recv().map_err(|e| e.to_string())?
}

/// [`VolumeKeys`] through the low-level keyboard hook.
pub struct KeyHook;

impl VolumeKeys for KeyHook {
    fn take_over(&mut self) -> Result<()> {
        STARTED.get_or_init(start).clone().map_err(|e| anyhow!(e))?;
        TAKEN.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn release(&mut self) -> Result<()> {
        TAKEN.store(false, Ordering::SeqCst);
        if let Ok(mut d) = DECODER.lock() {
            d.reset();
        }
        Ok(())
    }

    fn is_taken(&self) -> bool {
        TAKEN.load(Ordering::SeqCst)
    }

    fn listen(&mut self, tx: Sender<(Key, Press)>) -> Result<()> {
        *TX.lock()
            .map_err(|_| anyhow!("key channel lock poisoned"))? = Some(tx);
        Ok(())
    }

    fn describe(&self) -> String {
        format!("keyboard hook, taken: {}", self.is_taken())
    }

    fn desktop(&self) -> &'static str {
        "Windows"
    }
}
