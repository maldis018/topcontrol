//! System suspend and resume (Linux): logind's `PrepareForSleep` signal.
//! Before sleep the device thread closes its session; after resume it
//! reconnects from scratch (the DAC drops a session that has had no
//! heartbeat for about 10 s, and USB may re-enumerate).

use std::thread;

use anyhow::Result;
use tracing::{info, warn};
use zbus::blocking::{Connection, Proxy};

use crate::device::{self, Cmd};

pub fn spawn(dev: device::Handle) -> Result<()> {
    let conn = Connection::system()?;
    thread::Builder::new()
        .name("logind".into())
        .spawn(move || {
            let proxy = match Proxy::new(
                &conn,
                "org.freedesktop.login1",
                "/org/freedesktop/login1",
                "org.freedesktop.login1.Manager",
            ) {
                Ok(p) => p,
                Err(e) => return warn!("logind proxy: {e}"),
            };
            let signals = match proxy.receive_signal("PrepareForSleep") {
                Ok(s) => s,
                Err(e) => return warn!("PrepareForSleep: {e}"),
            };
            for m in signals {
                match m.body().deserialize::<bool>() {
                    Ok(true) => {
                        info!("logind: going to sleep");
                        dev.send(Cmd::Sleep);
                    }
                    Ok(false) => {
                        info!("logind: resumed");
                        dev.send(Cmd::Wake);
                    }
                    Err(e) => warn!("PrepareForSleep body: {e}"),
                }
            }
            warn!("logind signal stream ended");
        })?;
    Ok(())
}
