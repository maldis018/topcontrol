//! Persistent settings: window size, volume limits, preferences and
//! scenes, in `<config dir>/topcontrol/gui.toml` (`~/.config/topcontrol/gui.toml`
//! on Linux).

use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tracing::warn;

use topctl_device::volume::Limits;

use crate::scenes::Scene;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Window {
    /// Logical pixels.
    pub width: f32,
    pub height: f32,
}

impl Default for Window {
    fn default() -> Self {
        Self {
            width: 720.0,
            height: 480.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// Volume keys drive the DAC while the E50 II is the default output.
    pub volume_keys: bool,
    /// Scale steps per key press or scroll notch (1 or 2).
    pub key_step: u8,
    /// Hold the E50 II's OS volume at 100%. Off by default: see
    /// docs/gui-design.md for the hearing-safety rule it follows.
    pub hold_os_volume: bool,
    /// Part of the hold: in DAC mode (fixed level), give the volume keys
    /// back to the desktop so they set the OS volume, and pause the hold.
    pub dac_mode_os_volume: bool,
    /// Start in the tray at login (Linux: an XDG autostart entry).
    pub autostart: bool,
    /// Check GitHub Releases at startup and daily, and install newer
    /// versions (see `update.rs`).
    pub auto_update: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            volume_keys: true,
            key_step: 1,
            hold_os_volume: false,
            dac_mode_os_volume: false,
            autostart: true,
            auto_update: true,
        }
    }
}

impl Prefs {
    pub fn step(&self) -> i32 {
        i32::from(self.key_step.clamp(1, 2))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// `None` until the main window is first resized or closed, so a first
    /// launch opens at the size that fits the content (app.slint).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<Window>,
    /// `None` until the first connection, which sets the ceiling to the
    /// level the DAC is at.
    pub limits: Option<Limits>,
    pub prefs: Prefs,
    #[serde(rename = "scene")]
    pub scenes: Vec<Scene>,
}

pub fn path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("topcontrol").join("gui.toml"))
}

/// Where versions before the rename kept the file.
fn old_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("e50ctl").join("gui.toml"))
}

/// Copy the settings from the pre-rename location if there are none at the
/// new one yet. The old file is left in place.
fn migrate(new: &std::path::Path) {
    let Some(old) = old_path() else { return };
    if new.exists() || !old.exists() {
        return;
    }
    let copied = new
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::copy(&old, new));
    match copied {
        Ok(_) => tracing::info!(from = %old.display(), to = %new.display(), "settings moved"),
        Err(e) => warn!("copying {} to {}: {e}", old.display(), new.display()),
    }
}

impl Config {
    /// Load the config, or the defaults if there is none. A file that
    /// can't be parsed is kept aside as `gui.toml.bad` rather than
    /// overwritten.
    pub fn load() -> Self {
        let Some(p) = path() else {
            return Self::default();
        };
        migrate(&p);
        let text = match std::fs::read_to_string(&p) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Self::default(),
            Err(e) => {
                warn!("reading {}: {e}", p.display());
                return Self::default();
            }
        };
        match toml::from_str::<Config>(&text) {
            Ok(mut c) => {
                c.limits = c.limits.map(Limits::normalized);
                c
            }
            Err(e) => {
                warn!("{}: {e}; starting with defaults", p.display());
                let _ = std::fs::rename(&p, p.with_extension("toml.bad"));
                Self::default()
            }
        }
    }

    /// Write atomically (temporary file, then rename).
    pub fn save(&self) -> Result<()> {
        let p = path().context("no config directory")?;
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = p.with_extension("toml.tmp");
        std::fs::write(&tmp, toml::to_string_pretty(self)?)?;
        std::fs::rename(&tmp, &p).with_context(|| format!("writing {}", p.display()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenes::{Entry, Field};

    #[test]
    fn round_trip_and_defaults() {
        let c = Config {
            limits: Some(Limits {
                floor_db: -60.0,
                ceiling_db: -7.5,
                jump_limit: false,
                max_jump_db: 3.0,
            }),
            scenes: vec![Scene {
                name: "Desk".into(),
                entries: vec![Entry {
                    field: Field::Input,
                    value: 0,
                }],
            }],
            ..Config::default()
        };
        let text = toml::to_string_pretty(&c).unwrap();
        assert_eq!(toml::from_str::<Config>(&text).unwrap(), c);
        let empty: Config = toml::from_str("").unwrap();
        assert!(!empty.prefs.hold_os_volume, "hold must default to off");
        assert!(empty.prefs.volume_keys);
        assert!(empty.prefs.autostart, "autostart defaults to on");
        assert!(empty.prefs.auto_update, "updates default to on");
        // A config written before these settings existed gets them on.
        let old: Config = toml::from_str("[prefs]\nvolume_keys = false\n").unwrap();
        assert!(old.prefs.autostart && old.prefs.auto_update);
        assert!(!old.prefs.volume_keys);
        assert_eq!(empty.limits, None);
    }

    /// No saved size until the window is first resized or closed, so a first
    /// launch opens at the size that fits the content; a size saved by an
    /// existing install still loads and round-trips.
    #[test]
    fn window_size_is_saved_only_once_set() {
        let empty: Config = toml::from_str("").unwrap();
        assert_eq!(empty.window, None);
        assert!(!toml::to_string_pretty(&empty).unwrap().contains("[window]"));
        let old: Config = toml::from_str("[window]\nwidth = 720.0\nheight = 614.0\n").unwrap();
        let size = old.window.as_ref().expect("saved size");
        assert_eq!((size.width, size.height), (720.0, 614.0));
        let text = toml::to_string_pretty(&old).unwrap();
        assert_eq!(toml::from_str::<Config>(&text).unwrap(), old);
    }

    /// A `gui.toml` as written by an existing install keeps loading: the
    /// `[limits]` field names are the file format, so renaming one in the
    /// shared `Limits` type would make existing files fail to parse. A file
    /// saved before the jump limit existed gets it on at 6 dB.
    #[test]
    fn limits_table_in_the_current_file_format_loads() {
        let c: Config = toml::from_str("[limits]\nfloor_db = -55.5\nceiling_db = -12.0\n").unwrap();
        assert_eq!(
            c.limits,
            Some(Limits {
                floor_db: -55.5,
                ceiling_db: -12.0,
                jump_limit: true,
                max_jump_db: 6.0,
            })
        );
    }

    /// An older version reading a file written by this one ignores keys it
    /// doesn't know, so a downgrade keeps the floor and ceiling.
    #[test]
    fn unknown_limits_keys_are_ignored() {
        let c: Config = toml::from_str(
            "[limits]\nfloor_db = -60.0\nceiling_db = -20.0\njump_limit = false\nmax_jump_db = 3.0\nsomething_new = 1\n",
        )
        .unwrap();
        let l = c.limits.unwrap();
        assert_eq!(
            (l.ceiling_db, l.jump_limit, l.max_jump_db),
            (-20.0, false, 3.0)
        );
    }

    /// The default limits are what a config with no saved limits is
    /// treated as by callers that need a value.
    #[test]
    fn default_limits_are_minus_60_and_minus_20_with_a_6_db_jump_limit() {
        assert_eq!(
            Limits::default(),
            Limits {
                floor_db: -60.0,
                ceiling_db: -20.0,
                jump_limit: true,
                max_jump_db: 6.0,
            }
        );
    }
}
