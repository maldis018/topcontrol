//! One running copy. The first copy owns the D-Bus name `dev.aldis.topcontrol`
//! and serves `Activate`, which shows the main window. A later launch (from
//! the app menu, say) calls `Activate` and exits before it touches the volume
//! keys or the DAC. A later `--hidden` launch (the login autostart entry while
//! the app already runs as a service, say) exits without showing anything.

use anyhow::{Context, Result};
use tracing::info;
use zbus::blocking::{Connection, Proxy};
use zbus::fdo::RequestNameFlags;

use crate::APP_ID;

const PATH: &str = "/dev/aldis/topcontrol";
const IFACE: &str = "dev.aldis.topcontrol.App";

struct Instance;

#[zbus::interface(name = "dev.aldis.topcontrol.App")]
impl Instance {
    fn activate(&self) {
        info!("activated by another launch");
        crate::ui::show_main();
    }
}

pub enum Claim {
    /// This is the first copy. Keep the connection for the app's lifetime.
    First(Connection),
    /// Another copy was running (and, unless `hidden`, has been asked to
    /// show its window).
    Handed,
}

pub fn claim(hidden: bool) -> Result<Claim> {
    let conn = Connection::session().context("D-Bus session bus")?;
    conn.object_server()
        .at(PATH, Instance)
        .context("registering the activation object")?;
    match conn.request_name_with_flags(APP_ID, RequestNameFlags::DoNotQueue.into()) {
        Ok(_) => Ok(Claim::First(conn)),
        Err(zbus::Error::NameTaken) if hidden => Ok(Claim::Handed),
        Err(zbus::Error::NameTaken) => {
            let proxy = Proxy::new(&conn, APP_ID, PATH, IFACE)?;
            proxy
                .call_method("Activate", &())
                .context("asking the running copy to show its window")?;
            Ok(Claim::Handed)
        }
        Err(e) => Err(e).context("claiming the D-Bus name"),
    }
}
