//! Windows: follow the system accent color live.
//!
//! Slint already tints its palette with the accent on every platform (see
//! `Colors` in `ui/app.slint`). On Linux and macOS it also follows changes
//! (the portal's `SettingChanged`, `NSSystemColorsDidChangeNotification`),
//! but on Windows it re-reads the color only when light or dark mode
//! changes. This reads `UISettings` Accent at startup and on every
//! `ColorValuesChanged`, and sets `Colors.system-accent` on each window.

use std::sync::OnceLock;

use slint::ComponentHandle;
use tracing::{debug, warn};
use windows::Foundation::TypedEventHandler;
use windows::UI::ViewManagement::{UIColorType, UISettings};

use crate::{Colors, ui};

/// Kept for the life of the process: dropping it would stop the events.
static SETTINGS: OnceLock<UISettings> = OnceLock::new();

/// Start following the accent. Call after `ui::install`.
pub fn watch() {
    let settings = match UISettings::new() {
        Ok(s) => s,
        Err(e) => {
            warn!("accent color: UISettings unavailable, keeping Slint's: {e}");
            return;
        }
    };
    push(&settings);
    // Called on a background thread; `push` hands over to the UI thread.
    let handler = TypedEventHandler::new(|_, _| {
        if let Some(s) = SETTINGS.get() {
            push(s);
        }
        Ok(())
    });
    if let Err(e) = settings.ColorValuesChanged(&handler) {
        warn!("accent color: no change events, it updates on restart only: {e}");
    }
    let _ = SETTINGS.set(settings);
}

fn push(settings: &UISettings) {
    let c = match settings.GetColorValue(UIColorType::Accent) {
        Ok(c) => c,
        Err(e) => {
            warn!("accent color: could not read it, keeping Slint's: {e}");
            return;
        }
    };
    debug!(r = c.R, g = c.G, b = c.B, "accent color");
    let color = slint::Color::from_rgb_u8(c.R, c.G, c.B);
    ui::with(move |w| {
        w.main.global::<Colors>().set_system_accent(color);
        w.settings.global::<Colors>().set_system_accent(color);
        w.scene.global::<Colors>().set_system_accent(color);
    });
}
