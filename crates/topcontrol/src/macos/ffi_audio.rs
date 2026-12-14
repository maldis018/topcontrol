//! CoreAudio: the default output, the E50 II's OS volume, and listeners
//! that tell the controller when either changes. `unsafe` is allowed here
//! and in ffi_keys.rs only (docs/gui-design.md, "Unsafe code").
#![allow(unsafe_code)]

use std::ffi::c_void;
use std::ptr::{NonNull, null};
use std::sync::mpsc::Sender;

use anyhow::{Result, anyhow};
use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2_core_audio::{
    AudioObjectAddPropertyListenerBlock, AudioObjectGetPropertyData,
    AudioObjectGetPropertyDataSize, AudioObjectHasProperty, AudioObjectID,
    AudioObjectPropertyAddress, AudioObjectRemovePropertyListenerBlock, AudioObjectSetPropertyData,
    kAudioDevicePropertyModelUID, kAudioDevicePropertyVolumeDecibels,
    kAudioDevicePropertyVolumeRangeDecibels, kAudioDevicePropertyVolumeScalar,
    kAudioHardwarePropertyDefaultOutputDevice, kAudioHardwarePropertyDevices,
    kAudioObjectPropertyElementMain, kAudioObjectPropertyName, kAudioObjectPropertyScopeGlobal,
    kAudioObjectPropertyScopeOutput, kAudioObjectSystemObject,
};
use objc2_core_foundation::{CFRetained, CFString};

use super::sysdef;
use crate::ctl::{Msg, NoVolume, OsAudio, OsVolume};

const SYS: AudioObjectID = kAudioObjectSystemObject as AudioObjectID;
const GLOBAL: u32 = kAudioObjectPropertyScopeGlobal;
const OUTPUT: u32 = kAudioObjectPropertyScopeOutput;
const MAIN: u32 = kAudioObjectPropertyElementMain;

fn addr(selector: u32, scope: u32, element: u32) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: scope,
        mElement: element,
    }
}

fn has(obj: AudioObjectID, a: AudioObjectPropertyAddress) -> bool {
    // SAFETY: `a` is a valid address for the duration of the call, which
    // only reads it.
    unsafe { AudioObjectHasProperty(obj, NonNull::from(&a)) }
}

/// Read a fixed-size property. Callers pass only selectors whose data is
/// a `T`.
fn get<T: Copy + Default>(obj: AudioObjectID, a: AudioObjectPropertyAddress) -> Result<T> {
    let mut out = T::default();
    let mut size = size_of::<T>() as u32;
    // SAFETY: `out` is a valid, writable `T` and `size` is its size, so
    // CoreAudio writes at most that many bytes; `a` and `size` live for the
    // call.
    let status = unsafe {
        AudioObjectGetPropertyData(
            obj,
            NonNull::from(&a),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::from(&mut out).cast::<c_void>(),
        )
    };
    if status != 0 {
        return Err(anyhow!(
            "CoreAudio: reading {:#x} failed (OSStatus {status})",
            a.mSelector
        ));
    }
    Ok(out)
}

fn set<T: Copy>(obj: AudioObjectID, a: AudioObjectPropertyAddress, value: T) -> Result<()> {
    // SAFETY: `value` is a valid `T` that lives for the call, and the size
    // passed is its size; CoreAudio only reads it.
    let status = unsafe {
        AudioObjectSetPropertyData(
            obj,
            NonNull::from(&a),
            0,
            null(),
            size_of::<T>() as u32,
            NonNull::from(&value).cast::<c_void>(),
        )
    };
    if status != 0 {
        return Err(anyhow!(
            "CoreAudio: writing {:#x} failed (OSStatus {status})",
            a.mSelector
        ));
    }
    Ok(())
}

/// Read a CFString property (a name or UID).
fn string(obj: AudioObjectID, selector: u32) -> Result<String> {
    let a = addr(selector, GLOBAL, MAIN);
    let mut p: *const CFString = null();
    let mut size = size_of::<*const CFString>() as u32;
    // SAFETY: CFString properties write one CFStringRef, which `p` has room
    // for.
    let status = unsafe {
        AudioObjectGetPropertyData(
            obj,
            NonNull::from(&a),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::from(&mut p).cast::<c_void>(),
        )
    };
    let p = NonNull::new(p.cast_mut())
        .filter(|_| status == 0)
        .ok_or_else(|| anyhow!("CoreAudio: reading {selector:#x} failed (OSStatus {status})"))?;
    // SAFETY: CoreAudio returns the string retained (the Copy rule), so we
    // take over that reference and release it on drop.
    Ok(unsafe { CFRetained::from_raw(p) }.to_string())
}

fn devices() -> Result<Vec<AudioObjectID>> {
    let a = addr(kAudioHardwarePropertyDevices, GLOBAL, MAIN);
    let mut size = 0u32;
    // SAFETY: a size query; `a` and `size` live for the call.
    let status = unsafe {
        AudioObjectGetPropertyDataSize(SYS, NonNull::from(&a), 0, null(), NonNull::from(&mut size))
    };
    if status != 0 {
        return Err(anyhow!("CoreAudio: device list size (OSStatus {status})"));
    }
    let mut ids = vec![0 as AudioObjectID; size as usize / size_of::<AudioObjectID>()];
    if ids.is_empty() {
        return Ok(ids);
    }
    // SAFETY: `ids` has room for `size` bytes, and CoreAudio writes no more
    // than `size` (it lowers it if the list shrank meanwhile).
    let status = unsafe {
        AudioObjectGetPropertyData(
            SYS,
            NonNull::from(&a),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::from(&mut ids[0]).cast::<c_void>(),
        )
    };
    if status != 0 {
        return Err(anyhow!("CoreAudio: device list (OSStatus {status})"));
    }
    ids.truncate(size as usize / size_of::<AudioObjectID>());
    Ok(ids)
}

fn is_e50(dev: AudioObjectID) -> bool {
    string(dev, kAudioDevicePropertyModelUID).is_ok_and(|m| sysdef::is_e50(&m))
}

fn find_e50() -> Result<Option<AudioObjectID>> {
    Ok(devices()?.into_iter().find(|&d| is_e50(d)))
}

/// Output volume elements: the main element if it has a volume (the
/// E50 II does, probed 2026-12-14), else channels 1 and 2.
fn volume_elements(dev: AudioObjectID) -> Vec<u32> {
    if has(dev, addr(kAudioDevicePropertyVolumeScalar, OUTPUT, MAIN)) {
        return vec![MAIN];
    }
    (1..=2)
        .filter(|&e| has(dev, addr(kAudioDevicePropertyVolumeScalar, OUTPUT, e)))
        .collect()
}

/// [`OsAudio`] over CoreAudio. The listeners stay registered as long as
/// this lives.
pub struct CoreAudio {
    _listeners: Vec<Listener>,
}

impl OsAudio for CoreAudio {
    fn default_output(&mut self) -> Result<(String, bool)> {
        let id: AudioObjectID = get(
            SYS,
            addr(kAudioHardwarePropertyDefaultOutputDevice, GLOBAL, MAIN),
        )?;
        Ok((
            string(id, kAudioObjectPropertyName).unwrap_or_default(),
            is_e50(id),
        ))
    }

    fn e50(&mut self) -> Result<Option<OsVolume>> {
        let Some(dev) = find_e50()? else {
            return Ok(None);
        };
        let elements = volume_elements(dev);
        let Some(&first) = elements.first() else {
            return Err(NoVolume.into());
        };
        let (mut percent, mut db, mut at_norm) = (0f64, f64::NEG_INFINITY, true);
        for e in elements {
            let scalar: f32 = get(dev, addr(kAudioDevicePropertyVolumeScalar, OUTPUT, e))?;
            let decibels: f32 = get(dev, addr(kAudioDevicePropertyVolumeDecibels, OUTPUT, e))?;
            percent = percent.max(f64::from(scalar) * 100.0);
            db = db.max(f64::from(decibels));
            at_norm &= scalar >= 0.9999;
        }
        // An AudioValueRange is two f64s (minimum, maximum). The dB value is
        // absolute; the controller wants it below the top of the range.
        let [_, top]: [f64; 2] = get(
            dev,
            addr(kAudioDevicePropertyVolumeRangeDecibels, OUTPUT, first),
        )?;
        Ok(Some(OsVolume {
            id: dev,
            name: string(dev, kAudioObjectPropertyName)?,
            percent,
            max_db: db - top,
            at_norm,
        }))
    }

    fn set_norm(&mut self, v: &OsVolume) -> Result<OsVolume> {
        for e in volume_elements(v.id) {
            set(
                v.id,
                addr(kAudioDevicePropertyVolumeScalar, OUTPUT, e),
                1.0f32,
            )?;
        }
        self.e50()?.ok_or_else(|| anyhow!("the E50 II went away"))
    }

    fn set_db(&mut self, v: &OsVolume, max_db: f64) -> Result<OsVolume> {
        for e in volume_elements(v.id) {
            let [_, top]: [f64; 2] = get(
                v.id,
                addr(kAudioDevicePropertyVolumeRangeDecibels, OUTPUT, e),
            )?;
            let db = (top + max_db.min(0.0)) as f32;
            set(
                v.id,
                addr(kAudioDevicePropertyVolumeDecibels, OUTPUT, e),
                db,
            )?;
        }
        self.e50()?.ok_or_else(|| anyhow!("the E50 II went away"))
    }
}

type ListenerBlock = RcBlock<dyn Fn(u32, NonNull<AudioObjectPropertyAddress>)>;

/// One property listener; removed on drop.
struct Listener {
    obj: AudioObjectID,
    addr: AudioObjectPropertyAddress,
    block: ListenerBlock,
    queue: DispatchRetained<DispatchQueue>,
}

impl Listener {
    fn new(
        obj: AudioObjectID,
        addr: AudioObjectPropertyAddress,
        queue: &DispatchRetained<DispatchQueue>,
        tx: Sender<Msg>,
        msg: fn() -> Msg,
    ) -> Result<Self> {
        let block: ListenerBlock =
            RcBlock::new(move |_: u32, _: NonNull<AudioObjectPropertyAddress>| {
                let _ = tx.send(msg());
            });
        // SAFETY: the block and the queue are kept in `self` until `drop`
        // removes the listener with the same object, address, queue and
        // block. The block only sends on a channel, which is thread-safe.
        let status = unsafe {
            AudioObjectAddPropertyListenerBlock(
                obj,
                NonNull::from(&addr),
                Some(queue),
                RcBlock::as_ptr(&block),
            )
        };
        if status != 0 {
            return Err(anyhow!(
                "CoreAudio: listening to {:#x} failed (OSStatus {status})",
                addr.mSelector
            ));
        }
        Ok(Self {
            obj,
            addr,
            block,
            queue: queue.clone(),
        })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        // SAFETY: the same object, address, queue and block that `new`
        // registered, all still alive.
        unsafe {
            AudioObjectRemovePropertyListenerBlock(
                self.obj,
                NonNull::from(&self.addr),
                Some(&self.queue),
                RcBlock::as_ptr(&self.block),
            );
        }
    }
}

/// `ctl::Connect` for CoreAudio. Listens to the default output, the device
/// list and, while it is present, the E50 II's volume. A change to the
/// device list sends `OsLost`, so the controller reconnects and the
/// E50 II's own listeners follow it being plugged in or out.
pub fn connector() -> crate::ctl::Connect {
    let queue = DispatchQueue::new("dev.aldis.topcontrol.coreaudio", None);
    Box::new(move |tx: Sender<Msg>| {
        let mut listeners = vec![
            Listener::new(
                SYS,
                addr(kAudioHardwarePropertyDefaultOutputDevice, GLOBAL, MAIN),
                &queue,
                tx.clone(),
                || Msg::Os,
            )?,
            Listener::new(
                SYS,
                addr(kAudioHardwarePropertyDevices, GLOBAL, MAIN),
                &queue,
                tx.clone(),
                || Msg::OsLost("the audio devices changed".into()),
            )?,
        ];
        if let Some(dev) = find_e50()? {
            for e in volume_elements(dev) {
                listeners.push(Listener::new(
                    dev,
                    addr(kAudioDevicePropertyVolumeScalar, OUTPUT, e),
                    &queue,
                    tx.clone(),
                    || Msg::Os,
                )?);
            }
        }
        Ok(Box::new(CoreAudio {
            _listeners: listeners,
        }) as Box<dyn OsAudio>)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs an E50 II as the default output, and changes the macOS volume
    /// (down to 90%, then back to 100%):
    /// `TOPCTL_HW=1 cargo test -p topcontrol coreaudio_hardware -- --ignored --nocapture`
    #[test]
    #[ignore = "needs an E50 II as the default output"]
    fn coreaudio_hardware() {
        assert!(std::env::var_os("TOPCTL_HW").is_some(), "set TOPCTL_HW=1");
        let (tx, rx) = std::sync::mpsc::channel();
        let mut os = connector()(tx).expect("connect");
        let (name, is_e50) = os.default_output().unwrap();
        println!("default output: {name} (E50 II: {is_e50})");
        assert!(is_e50);
        let v = os.e50().unwrap().expect("E50 II present");
        println!("before: {v:?}");
        let id = v.id;
        set(
            id,
            addr(kAudioDevicePropertyVolumeScalar, OUTPUT, MAIN),
            0.9f32,
        )
        .unwrap();
        let msg = rx.recv_timeout(std::time::Duration::from_secs(2));
        println!(
            "listener after the change: {:?}",
            msg.as_ref().map(|m| matches!(m, Msg::Os))
        );
        assert!(matches!(msg, Ok(Msg::Os)));
        let low = os.e50().unwrap().unwrap();
        println!("lowered: {low:?}");
        assert!(!low.at_norm && low.max_db < 0.0);
        let back = os.set_norm(&low).unwrap();
        println!("after set_norm: {back:?}");
        assert!(back.at_norm && back.max_db.abs() < 0.01);
    }
}
