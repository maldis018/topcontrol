//! Follow the system accent color where Slint falls short.
//!
//! Slint tints its palette with the system accent (see `Colors` in
//! `ui/app.slint`), but in 1.19.1:
//!
//! - **Windows:** it reads DWM colorization only at startup and when light
//!   or dark mode changes. This reads `UISettings` Accent at startup and on
//!   every `ColorValuesChanged`.
//! - **macOS:** it never gets the accent. It probes for `controlAccentColor`
//!   with `responds_to`, which checks instance methods, but
//!   `+[NSColor controlAccentColor]` is a class method, so the probe always
//!   fails. This reads the accent itself and checks it twice a second: the
//!   change notification needs `unsafe`, which this crate denies.
//!
//! Either way the color goes to `Colors.system-accent` on each window.

use slint::ComponentHandle;

use crate::{Colors, ui};

/// Set the accent on every window, from the UI thread or any other.
fn set_windows(color: slint::Color) {
    ui::with(move |w| {
        w.main.global::<Colors>().set_system_accent(color);
        w.settings.global::<Colors>().set_system_accent(color);
        w.scene.global::<Colors>().set_system_accent(color);
    });
}

#[cfg(windows)]
pub use win::watch;

#[cfg(target_os = "macos")]
pub use mac::watch;

#[cfg(windows)]
mod win {
    use std::sync::OnceLock;

    use tracing::{debug, warn};
    use windows::Foundation::TypedEventHandler;
    use windows::UI::ViewManagement::{UIColorType, UISettings};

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
        // Called on a background thread; `set_windows` hands over to the UI
        // thread.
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
        super::set_windows(slint::Color::from_rgb_u8(c.R, c.G, c.B));
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::cell::{Cell, RefCell};
    use std::time::Duration;

    use objc2_app_kit::{NSColor, NSColorSpace};
    use tracing::debug;

    thread_local! {
        static TIMER: RefCell<Option<slint::Timer>> = const { RefCell::new(None) };
        static LAST: Cell<Option<slint::Color>> = const { Cell::new(None) };
    }

    /// Start following the accent. Call on the UI thread, after
    /// `ui::install`.
    pub fn watch() {
        tick();
        let timer = slint::Timer::default();
        timer.start(slint::TimerMode::Repeated, Duration::from_millis(500), tick);
        TIMER.with(|t| *t.borrow_mut() = Some(timer));
    }

    fn tick() {
        let Some(color) = read() else { return };
        if LAST.get() != Some(color) {
            debug!(
                r = color.red(),
                g = color.green(),
                b = color.blue(),
                "accent color"
            );
            LAST.set(Some(color));
            super::set_windows(color);
        }
        // Standard widgets read Slint's own accent. Slint resets it to "none"
        // whenever it creates a native window (opening a window for the
        // first time), so put it back on every tick, not just on a change.
        // Pinned to Slint's exact version (see Cargo.toml).
        let _ = i_slint_core::context::with_existing_context(|ctx| {
            if ctx.accent_color() != color {
                ctx.set_accent_color(color);
            }
        });
    }

    /// The accent in sRGB. Apple says not to assume the color space of
    /// `controlAccentColor`, so convert before reading the components (on
    /// macOS 27 every accent, Graphite included, was already sRGB).
    fn read() -> Option<slint::Color> {
        let c =
            NSColor::controlAccentColor().colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())?;
        Some(slint::Color::from_argb_f32(
            1.0,
            c.redComponent() as f32,
            c.greenComponent() as f32,
            c.blueComponent() as f32,
        ))
    }
}
