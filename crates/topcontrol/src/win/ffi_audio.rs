//! WASAPI over COM: the default output, the E50 II's endpoint volume, and
//! callbacks that tell the controller when either changes. `unsafe` is
//! allowed here and in ffi_keys.rs only (docs/gui-design.md, "Unsafe
//! code").
//!
//! The endpoint has a master volume and per-channel volumes (balance). The
//! hold reads and sets only the master: raising it by N dB raises every
//! channel by N dB, which the DAC has already been lowered by, and the
//! user's balance stays as it is.
#![allow(unsafe_code)]

use std::sync::mpsc::Sender;

use anyhow::{Result, anyhow};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::{
    AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE, DEVICE_STATE_ACTIVE, EDataFlow, ERole, IMMDevice,
    IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl, MMDeviceEnumerator,
    eConsole, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, STGM_READ,
};
use windows::core::{GUID, PCWSTR, implement};

use super::vk;
use crate::ctl::{Msg, OsAudio, OsVolume};

/// Device add, remove and state changes: rebuild the connection so the
/// E50 II's volume callback follows it. A default-output change: just
/// re-evaluate.
#[implement(IMMNotificationClient)]
struct DeviceEvents(Sender<Msg>);

impl IMMNotificationClient_Impl for DeviceEvents_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> windows::core::Result<()> {
        let _ = self
            .0
            .send(Msg::OsLost("an audio device changed state".into()));
        Ok(())
    }

    fn OnDeviceAdded(&self, _: &PCWSTR) -> windows::core::Result<()> {
        let _ = self.0.send(Msg::OsLost("an audio device was added".into()));
        Ok(())
    }

    fn OnDeviceRemoved(&self, _: &PCWSTR) -> windows::core::Result<()> {
        let _ = self
            .0
            .send(Msg::OsLost("an audio device was removed".into()));
        Ok(())
    }

    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        role: ERole,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        if flow == eRender && role == eConsole {
            let _ = self.0.send(Msg::Os);
        }
        Ok(())
    }

    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> windows::core::Result<()> {
        Ok(())
    }
}

/// The E50 II's endpoint volume changed.
#[implement(IAudioEndpointVolumeCallback)]
struct VolumeEvents(Sender<Msg>);

impl IAudioEndpointVolumeCallback_Impl for VolumeEvents_Impl {
    fn OnNotify(&self, _: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> windows::core::Result<()> {
        let _ = self.0.send(Msg::Os);
        Ok(())
    }
}

struct E50 {
    volume: IAudioEndpointVolume,
    callback: IAudioEndpointVolumeCallback,
    name: String,
}

/// [`OsAudio`] over WASAPI. The callbacks stay registered as long as this
/// lives.
pub struct Wasapi {
    enumerator: IMMDeviceEnumerator,
    notify: IMMNotificationClient,
    e50: Option<E50>,
}

impl Drop for Wasapi {
    fn drop(&mut self) {
        // SAFETY: unregistering the same callback objects `connector`
        // registered, on interfaces this struct still holds.
        unsafe {
            if let Some(e) = &self.e50 {
                let _ = e.volume.UnregisterControlChangeNotify(&e.callback);
            }
            let _ = self
                .enumerator
                .UnregisterEndpointNotificationCallback(&self.notify);
        }
    }
}

/// Whether an endpoint is the E50 II: one of its string properties names
/// the USB device (`VID_152A&PID_8750`).
fn endpoint_is_e50(device: &IMMDevice) -> bool {
    // SAFETY: COM calls on a live IMMDevice and the property store it
    // returns; the values are copied out as strings.
    unsafe {
        let Ok(store) = device.OpenPropertyStore(STGM_READ) else {
            return false;
        };
        let count = store.GetCount().unwrap_or(0);
        (0..count).any(|i| {
            let mut key = PROPERTYKEY::default();
            store
                .GetAt(i, &mut key)
                .and_then(|()| store.GetValue(&key))
                .is_ok_and(|v| vk::is_e50_endpoint(&v.to_string()))
        })
    }
}

fn friendly_name(device: &IMMDevice) -> String {
    // SAFETY: as in `endpoint_is_e50`.
    unsafe {
        device
            .OpenPropertyStore(STGM_READ)
            .and_then(|s| s.GetValue(&PKEY_Device_FriendlyName))
            .map(|v| v.to_string())
            .unwrap_or_default()
    }
}

fn find_e50(enumerator: &IMMDeviceEnumerator) -> Result<Option<IMMDevice>> {
    // SAFETY: COM calls on the live enumerator and the collection it
    // returns.
    unsafe {
        let all = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for i in 0..all.GetCount()? {
            let device = all.Item(i)?;
            if endpoint_is_e50(&device) {
                return Ok(Some(device));
            }
        }
    }
    Ok(None)
}

fn read(e: &E50) -> Result<OsVolume> {
    let (mut min, mut max, mut step) = (0f32, 0f32, 0f32);
    // SAFETY: COM calls on a live IAudioEndpointVolume; the out-parameters
    // are locals that live for the call.
    let (scalar, db) = unsafe {
        e.volume.GetVolumeRange(&mut min, &mut max, &mut step)?;
        (
            e.volume.GetMasterVolumeLevelScalar()?,
            e.volume.GetMasterVolumeLevel()?,
        )
    };
    Ok(OsVolume {
        id: 0,
        name: e.name.clone(),
        percent: f64::from(scalar) * 100.0,
        max_db: f64::from(db - max),
        at_norm: scalar >= 0.9999,
    })
}

impl OsAudio for Wasapi {
    fn default_output(&mut self) -> Result<(String, bool)> {
        // SAFETY: a COM call on the live enumerator.
        let device = unsafe { self.enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }?;
        Ok((friendly_name(&device), endpoint_is_e50(&device)))
    }

    fn e50(&mut self) -> Result<Option<OsVolume>> {
        self.e50.as_ref().map(read).transpose()
    }

    fn set_norm(&mut self, _: &OsVolume) -> Result<OsVolume> {
        let e = self
            .e50
            .as_ref()
            .ok_or_else(|| anyhow!("the E50 II went away"))?;
        // SAFETY: a COM call on a live interface; the event-context GUID
        // lives for the call.
        unsafe { e.volume.SetMasterVolumeLevelScalar(1.0, &GUID::zeroed()) }?;
        read(e)
    }

    fn set_db(&mut self, _: &OsVolume, max_db: f64) -> Result<OsVolume> {
        let e = self
            .e50
            .as_ref()
            .ok_or_else(|| anyhow!("the E50 II went away"))?;
        let (mut min, mut max, mut step) = (0f32, 0f32, 0f32);
        // SAFETY: COM calls on a live interface; the out-parameters and the
        // event-context GUID are locals that live for the call.
        unsafe {
            e.volume.GetVolumeRange(&mut min, &mut max, &mut step)?;
            let db = (f64::from(max) + max_db.min(0.0)).max(f64::from(min)) as f32;
            e.volume.SetMasterVolumeLevel(db, &GUID::zeroed())?;
        }
        read(e)
    }
}

/// `ctl::Connect` for WASAPI. The controller thread calls this, so COM is
/// initialised on that thread here, multithreaded so the callbacks need no
/// message loop. A device change sends `OsLost` and the controller
/// reconnects, which finds the E50 II again and re-registers its volume
/// callback.
pub fn connector() -> crate::ctl::Connect {
    Box::new(|tx: Sender<Msg>| {
        // SAFETY: initialises COM for the calling thread. Calling it again
        // on a reconnect returns S_FALSE, which `ok()` accepts.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok()?;
        // SAFETY: creates the system's device enumerator object.
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }?;
        let notify: IMMNotificationClient = DeviceEvents(tx.clone()).into();
        // SAFETY: `notify` goes into `wasapi` right after, whose Drop
        // unregisters it.
        unsafe { enumerator.RegisterEndpointNotificationCallback(&notify) }?;
        // From here on, Drop unregisters whatever was registered, also if a
        // later step fails.
        let mut wasapi = Wasapi {
            enumerator,
            notify,
            e50: None,
        };
        if let Some(device) = find_e50(&wasapi.enumerator)? {
            // SAFETY: activates a documented interface on a live device.
            let volume: IAudioEndpointVolume = unsafe { device.Activate(CLSCTX_ALL, None) }?;
            let callback: IAudioEndpointVolumeCallback = VolumeEvents(tx).into();
            // SAFETY: `callback` goes into `wasapi` right after, whose Drop
            // unregisters it.
            unsafe { volume.RegisterControlChangeNotify(&callback) }?;
            wasapi.e50 = Some(E50 {
                volume,
                callback,
                name: friendly_name(&device),
            });
        }
        Ok(Box::new(wasapi) as Box<dyn OsAudio>)
    })
}
