//! Volume-key takeover on KDE Plasma through KGlobalAccel over D-Bus.
//!
//! A key can belong to only one global action. Plasma's audio applet
//! (plasma-pa) owns Volume Up, Volume Down and Mute as component `kmix`.
//! Taking over: clear the three `kmix` actions with `setForeignShortcutKeys`,
//! then give the keys to our own component. Releasing does the reverse.
//! kglobalaccel persists both changes to `~/.config/kglobalshortcutsrc`, so a
//! crash would leave the keys bound to a dead component. The app therefore
//! runs [`restore`] at startup before taking the keys, and on every exit
//! path; `topcontrol --restore-keys` runs it on its own.

use std::sync::mpsc::Sender;
use std::thread;

use anyhow::{Result, anyhow};
use tracing::{info, warn};
use zbus::blocking::{Connection, Proxy};

use crate::ctl::{Key, Press};

const QT_KEY_VOLUME_DOWN: i32 = 0x0100_0070;
const QT_KEY_VOLUME_MUTE: i32 = 0x0100_0071;
const QT_KEY_VOLUME_UP: i32 = 0x0100_0072;

/// kglobalaccel setter flags: SetPresent | NoAutoloading.
const FLAGS: u32 = 2 | 4;

const OUR_COMPONENT: &str = "topcontrol";
const OUR_FRIENDLY: &str = crate::APP_NAME;

const ALL_KEYS: [Key; 3] = [Key::Up, Key::Down, Key::Mute];

/// KGlobalAccel names and key codes for the shared [`Key`].
trait KeyExt: Sized {
    fn qt(self) -> i32;
    fn ours(self) -> Vec<String>;
    fn kmix(self) -> Vec<String>;
    fn from_action(action: &str) -> Option<Self>;
}

impl KeyExt for Key {
    fn qt(self) -> i32 {
        match self {
            Key::Up => QT_KEY_VOLUME_UP,
            Key::Down => QT_KEY_VOLUME_DOWN,
            Key::Mute => QT_KEY_VOLUME_MUTE,
        }
    }

    fn ours(self) -> Vec<String> {
        let (id, name) = match self {
            Key::Up => ("dac_volume_up", "DAC volume up"),
            Key::Down => ("dac_volume_down", "DAC volume down"),
            Key::Mute => ("dac_mute", "DAC mute"),
        };
        vec![
            OUR_COMPONENT.into(),
            id.into(),
            OUR_FRIENDLY.into(),
            name.into(),
        ]
    }

    /// plasma-pa's action for the same key.
    fn kmix(self) -> Vec<String> {
        let (id, name) = match self {
            Key::Up => ("increase_volume", "Increase Volume"),
            Key::Down => ("decrease_volume", "Decrease Volume"),
            Key::Mute => ("mute", "Mute"),
        };
        vec!["kmix".into(), id.into(), "Audio Volume".into(), name.into()]
    }

    fn from_action(action: &str) -> Option<Key> {
        ALL_KEYS.into_iter().find(|k| k.ours()[1] == action)
    }
}

/// `QList<QKeySequence>`: each sequence is a struct of up to four keys.
type Keys = Vec<(Vec<i32>,)>;

pub struct KGlobalAccel {
    conn: Connection,
    taken: bool,
}

impl KGlobalAccel {
    pub fn new() -> Result<Self> {
        Ok(Self {
            conn: Connection::session()?,
            taken: false,
        })
    }

    fn proxy(&self) -> Result<Proxy<'_>> {
        Ok(Proxy::new(
            &self.conn,
            "org.kde.kglobalaccel",
            "/kglobalaccel",
            "org.kde.KGlobalAccel",
        )?)
    }

    fn shortcut_keys(&self, action: &[String]) -> Result<Keys> {
        Ok(self.proxy()?.call("shortcutKeys", &(action,))?)
    }

    pub fn is_taken(&self) -> bool {
        self.taken
    }

    /// Clear plasma-pa's three volume actions and bind the keys to ours.
    /// Returns an error (after undoing what it did) if any key could not
    /// be bound.
    pub fn take_over(&mut self) -> Result<()> {
        if self.taken {
            return Ok(());
        }
        let failed = self.bind()?;
        self.taken = true;
        if !failed.is_empty() {
            self.release()?;
            return Err(anyhow!("kglobalaccel refused keys {failed:?}"));
        }
        Ok(())
    }

    fn bind(&self) -> Result<Vec<Key>> {
        let p = self.proxy()?;
        for k in ALL_KEYS {
            let _: () = p.call("doRegister", &(k.ours(),))?;
        }
        for k in ALL_KEYS {
            let empty: Keys = vec![];
            let _: () = p.call("setForeignShortcutKeys", &(k.kmix(), empty))?;
        }
        let mut failed = vec![];
        for k in ALL_KEYS {
            let want: Keys = vec![(vec![k.qt(), 0, 0, 0],)];
            let got: Keys = p.call("setShortcutKeys", &(k.ours(), want, FLAGS))?;
            info!(?k, ?got, "bound");
            if got.first().and_then(|s| s.0.first()) != Some(&k.qt()) {
                failed.push(k);
            }
        }
        Ok(failed)
    }

    /// Unbind ours and give the keys back to plasma-pa.
    pub fn release(&mut self) -> Result<()> {
        restore(&self.conn)?;
        self.taken = false;
        Ok(())
    }

    /// Current owners, for the status line and the evidence log.
    pub fn describe(&self) -> String {
        ALL_KEYS
            .iter()
            .map(|k| {
                let ours = self.shortcut_keys(&k.ours()).unwrap_or_default();
                let kmix = self.shortcut_keys(&k.kmix()).unwrap_or_default();
                format!("{k:?}: ours={ours:?} kmix={kmix:?}")
            })
            .collect::<Vec<_>>()
            .join("; ")
    }

    /// Forward presses of our actions. Runs on its own thread.
    pub fn listen(&self, tx: Sender<(Key, Press)>) -> Result<()> {
        let p = self.proxy()?;
        let path: zbus::zvariant::OwnedObjectPath = p.call("getComponent", &(OUR_COMPONENT,))?;
        let conn = self.conn.clone();
        thread::Builder::new().name("keys".into()).spawn(move || {
            let comp = match Proxy::new(
                &conn,
                "org.kde.kglobalaccel",
                path,
                "org.kde.kglobalaccel.Component",
            ) {
                Ok(c) => c,
                Err(e) => return warn!("component proxy: {e}"),
            };
            let pressed = comp.receive_signal("globalShortcutPressed");
            let repeated = comp.receive_signal("globalShortcutRepeated");
            let (Ok(pressed), Ok(repeated)) = (pressed, repeated) else {
                return warn!("could not subscribe to shortcut signals");
            };
            let tx2 = tx.clone();
            thread::spawn(move || {
                for m in repeated {
                    if let Ok((_, action, _)) = m.body().deserialize::<(String, String, i64)>()
                        && let Some(k) = Key::from_action(&action)
                        && tx2.send((k, Press::Repeated)).is_err()
                    {
                        break;
                    }
                }
            });
            for m in pressed {
                if let Ok((_, action, _)) = m.body().deserialize::<(String, String, i64)>()
                    && let Some(k) = Key::from_action(&action)
                    && tx.send((k, Press::Pressed)).is_err()
                {
                    break;
                }
            }
        })?;
        Ok(())
    }
}

/// Put Plasma's volume keys back: unbind and unregister our actions (which
/// removes our section from `kglobalshortcutsrc`), then give each of
/// plasma-pa's three actions its default key if it has none. Actions the
/// user has bound to other keys are left alone. Idempotent.
pub fn restore(conn: &Connection) -> Result<()> {
    let p = Proxy::new(
        conn,
        "org.kde.kglobalaccel",
        "/kglobalaccel",
        "org.kde.KGlobalAccel",
    )?;
    for k in ALL_KEYS {
        let empty: Keys = vec![];
        // Our component may not exist; ignore errors here.
        let _ = p.call::<_, _, Keys>("setShortcutKeys", &(k.ours(), empty, FLAGS));
        let _ = p.call::<_, _, ()>("unRegister", &(k.ours(),));
    }
    for k in ALL_KEYS {
        let current: Keys = p.call("shortcutKeys", &(k.kmix(),)).unwrap_or_default();
        let has_key = current.iter().any(|s| s.0.iter().any(|&c| c != 0));
        if !has_key {
            let keys: Keys = vec![(vec![k.qt(), 0, 0, 0],)];
            let _: () = p.call("setForeignShortcutKeys", &(k.kmix(), keys))?;
        }
    }
    Ok(())
}

impl crate::ctl::VolumeKeys for KGlobalAccel {
    fn take_over(&mut self) -> Result<()> {
        KGlobalAccel::take_over(self)
    }
    fn release(&mut self) -> Result<()> {
        KGlobalAccel::release(self)
    }
    fn is_taken(&self) -> bool {
        KGlobalAccel::is_taken(self)
    }
    fn listen(&mut self, tx: Sender<(Key, Press)>) -> Result<()> {
        KGlobalAccel::listen(self, tx)
    }
    fn describe(&self) -> String {
        KGlobalAccel::describe(self)
    }
    fn desktop(&self) -> &'static str {
        "Plasma"
    }
}
