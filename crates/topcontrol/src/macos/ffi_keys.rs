//! The volume keys on macOS: a session event tap on NX_SYSDEFINED (media
//! key) events that, while the keys are taken, swallows the three volume
//! keys and forwards them to the controller. `unsafe` is allowed here and
//! in ffi_audio.rs only (docs/gui-design.md, "Unsafe code").
//!
//! A tap that can drop events needs the Accessibility permission. The tap
//! starts on the first `take_over`, which happens only when the E50 II is
//! the default output and the setting is on, so the permission prompt
//! appears only then. It lives on its own thread and run loop from then on;
//! taking and giving back the keys afterwards only flips a flag that the
//! callback reads. A crash can't leave the keys stuck: the tap goes away
//! with the process.
#![allow(unsafe_code)]

use std::ffi::c_void;
use std::ptr::{NonNull, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock};

use anyhow::{Result, anyhow};
use objc2_app_kit::NSEvent;
use objc2_application_services::{AXIsProcessTrustedWithOptions, kAXTrustedCheckOptionPrompt};
use objc2_core_foundation::{
    CFBoolean, CFDictionary, CFMachPort, CFRetained, CFRunLoop, CFString, kCFRunLoopCommonModes,
};
use objc2_core_graphics::{
    CGEvent, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement, CGEventTapProxy,
    CGEventType,
};

use super::sysdef;
use crate::ctl::{Decoded, Key, Press, VolumeKeys};

/// NX_SYSDEFINED, the event type of media keys; CGEventType has no name
/// for it.
const NX_SYSDEFINED: u32 = 14;

static TAKEN: AtomicBool = AtomicBool::new(false);
static TX: Mutex<Option<Sender<(Key, Press)>>> = Mutex::new(None);
thread_local! {
    /// The tap's port, so the callback can switch it back on. Only the tap
    /// thread touches it: the callback runs on that thread's run loop.
    static PORT: std::cell::OnceCell<CFRetained<CFMachPort>> = const { std::cell::OnceCell::new() };
}
/// Whether the tap started; an error is kept until the app restarts, since
/// macOS applies a newly granted Accessibility permission only then.
static STARTED: OnceLock<Result<(), String>> = OnceLock::new();

/// What to do with one event; the callback's only logic, kept out of the
/// `unsafe` code.
fn handle(ty: CGEventType, event: &CGEvent) -> bool {
    if ty == CGEventType::TapDisabledByTimeout || ty == CGEventType::TapDisabledByUserInput {
        // macOS switches a tap off when it is slow or on some user input;
        // switch it back on.
        PORT.with(|p| {
            if let Some(p) = p.get() {
                CGEvent::tap_enable(p, true);
            }
        });
        return false;
    }
    if ty.0 != NX_SYSDEFINED || !TAKEN.load(Ordering::SeqCst) {
        return false;
    }
    let decoded = objc2::rc::autoreleasepool(|_| {
        NSEvent::eventWithCGEvent(event).map(|ns| sysdef::decode(ns.subtype().0, ns.data1()))
    });
    match decoded {
        None | Some(Decoded::Other) => false,
        Some(Decoded::Release) => true,
        Some(Decoded::Press(k, p)) => {
            if let Some(tx) = TX.lock().ok().and_then(|g| g.clone()) {
                let _ = tx.send((k, p));
            }
            true
        }
    }
}

/// The tap callback: returns the event to pass it on, null to drop it.
unsafe extern "C-unwind" fn callback(
    _proxy: CGEventTapProxy,
    ty: CGEventType,
    event: NonNull<CGEvent>,
    _user_info: *mut c_void,
) -> *mut CGEvent {
    // SAFETY: CoreGraphics passes an event that is valid for the duration
    // of the callback.
    let swallow = handle(ty, unsafe { event.as_ref() });
    if swallow { null_mut() } else { event.as_ptr() }
}

/// Whether the app may use a tap that drops events; asks the user (once
/// per launch, through the system prompt) if not.
fn accessibility_prompt() -> bool {
    // SAFETY: the static key is a valid CFString for the process's life.
    let key: &CFString = unsafe { kAXTrustedCheckOptionPrompt };
    let yes = CFBoolean::new(true);
    let opts = CFDictionary::from_slices(&[key], &[yes]);
    // SAFETY: a CFString-to-CFBoolean dictionary, as the API documents.
    unsafe { AXIsProcessTrustedWithOptions(Some(opts.as_opaque())) }
}

fn start() -> Result<(), String> {
    if !accessibility_prompt() {
        return Err("needs the Accessibility permission (System Settings, Privacy & Security, Accessibility), then quit and reopen Top Control".into());
    }
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("event-tap".into())
        .spawn(move || {
            // SAFETY: `callback` has the CGEventTapCallBack signature and
            // reads only the statics above, so the null user pointer is never
            // used.
            let port = unsafe {
                CGEvent::tap_create(
                    CGEventTapLocation::SessionEventTap,
                    CGEventTapPlacement::HeadInsertEventTap,
                    CGEventTapOptions::Default,
                    1u64 << NX_SYSDEFINED,
                    Some(callback),
                    null_mut(),
                )
            };
            let Some(port) = port else {
                let _ = ready_tx.send(Err("macOS refused the event tap".to_string()));
                return;
            };
            let (Some(source), Some(run_loop)) = (
                CFMachPort::new_run_loop_source(None, Some(&port), 0),
                CFRunLoop::current(),
            ) else {
                let _ = ready_tx.send(Err("no run loop for the event tap".to_string()));
                return;
            };
            // SAFETY: kCFRunLoopCommonModes is a valid static for the
            // process's life.
            run_loop.add_source(Some(&source), unsafe { kCFRunLoopCommonModes });
            PORT.with(|p| {
                let _ = p.set(port);
            });
            let _ = ready_tx.send(Ok(()));
            CFRunLoop::run();
        })
        .map_err(|e| e.to_string())?;
    ready_rx.recv().map_err(|e| e.to_string())?
}

/// [`VolumeKeys`] through the event tap.
pub struct EventTap;

impl VolumeKeys for EventTap {
    fn take_over(&mut self) -> Result<()> {
        STARTED.get_or_init(start).clone().map_err(|e| anyhow!(e))?;
        TAKEN.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn release(&mut self) -> Result<()> {
        TAKEN.store(false, Ordering::SeqCst);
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
        format!("event tap, taken: {}", self.is_taken())
    }

    fn desktop(&self) -> &'static str {
        "macOS"
    }
}
