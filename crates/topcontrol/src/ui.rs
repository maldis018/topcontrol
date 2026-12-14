//! Bridge between the app state and the Slint windows. Windows live on the
//! UI thread; other threads reach them through `invoke_from_event_loop`.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};
use topctl_device::volume::{JUMP_MAX_DB, JUMP_MIN_DB};
use topctl_proto::command::{
    AUTO_POWER_TIMEOUTS, DIM_SCREEN_TIMEOUTS, DSD_FILTER_NAMES, PCM_FILTER_NAMES,
};
use topctl_proto::types::OptionMask;
use topctl_proto::types::{DecodeMode, OutputLevel, Polarity};
use tracing::warn;

use crate::{Choice, Dac, JumpOffDialog, MainWindow, SceneDialog, SettingsWindow, Snap};

pub struct Windows {
    pub main: MainWindow,
    pub settings: SettingsWindow,
    pub scene: SceneDialog,
    pub jump_off: JumpOffDialog,
}

/// How long the "volume is fixed" hint stays up after a volume change is
/// ignored in DAC mode.
const FIXED_HINT_FOR: Duration = Duration::from_secs(5);

/// The hint count last shown (`DacState::fixed_hint`) and the timer that
/// hides the hint again.
struct FixedHint {
    seen: Cell<u32>,
    timer: Timer,
}

thread_local! {
    static WINDOWS: RefCell<Option<Windows>> = const { RefCell::new(None) };
    static FIXED_HINT: FixedHint = FixedHint {
        seen: Cell::new(0),
        timer: Timer::default(),
    };
}

pub fn install(w: Windows) {
    WINDOWS.with(|cell| *cell.borrow_mut() = Some(w));
}

/// Run `f` with the windows on the UI thread.
pub fn with(f: impl FnOnce(&Windows) + Send + 'static) {
    let r = slint::invoke_from_event_loop(move || {
        WINDOWS.with(|cell| {
            if let Some(w) = cell.borrow().as_ref() {
                f(w);
            }
        });
    });
    if let Err(e) = r {
        warn!("UI not reachable: {e}");
    }
}

pub fn update(snap: Snap) {
    with(move |w| {
        apply(&w.main.global::<Dac>(), &snap);
        apply(&w.settings.global::<Dac>(), &snap);
        apply(&w.scene.global::<Dac>(), &snap);
        fixed_hint(w, snap.dac.fixed_hint);
    });
}

/// Show the hint for `FIXED_HINT_FOR` after each newly ignored volume
/// change; another one restarts the countdown.
fn fixed_hint(w: &Windows, count: u32) {
    FIXED_HINT.with(|h| {
        if h.seen.replace(count) == count {
            return;
        }
        w.main.global::<Dac>().set_fixed_hint(true);
        let main = w.main.as_weak();
        h.timer
            .start(TimerMode::SingleShot, FIXED_HINT_FOR, move || {
                if let Some(m) = main.upgrade() {
                    m.global::<Dac>().set_fixed_hint(false);
                }
            });
    });
}

// Used by the Linux tray, and on Windows by a left click on the tray icon.
#[cfg_attr(not(any(target_os = "linux", target_os = "windows")), allow(dead_code))]
pub fn toggle_main() {
    with(|w| {
        let r = if w.main.window().is_visible() {
            crate::remember_size(&w.main);
            w.main.hide()
        } else {
            w.main.show()
        };
        if let Err(e) = r {
            warn!("toggle window: {e}");
        }
    });
}

// Used by single-instance activation (every platform), the Unix test
// socket and the tray's Open item.
pub fn show_main() {
    with(|w| {
        if let Err(e) = w.main.show() {
            warn!("show window: {e}");
        }
        // show() leaves an already visible window where it is; a second
        // launch on macOS should bring this one to the front like any Mac
        // app (winit activates the app and makes the window key).
        #[cfg(target_os = "macos")]
        {
            use slint::winit_030::WinitWindowAccessor;
            w.main.window().with_winit_window(|win| {
                win.set_minimized(false);
                win.focus_window();
            });
        }
    });
}

pub fn show_settings() {
    with(|w| {
        if let Err(e) = w.settings.show() {
            warn!("show settings: {e}");
        }
    });
}

/// Ask before turning the jump limit off (the Settings switch): the system's
/// alert on macOS and Windows, the app's own dialog on Linux.
pub fn show_jump_off() {
    with(|w| {
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        crate::alert::ask_jump_off(&w.settings, &w.jump_off);
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        if let Err(e) = w.jump_off.show() {
            warn!("show jump-limit dialog: {e}");
        }
    });
}

pub fn quit() {
    let _ = slint::invoke_from_event_loop(|| {
        let _ = slint::quit_event_loop();
    });
}

fn choices(labels: &[&str], offered: impl Fn(i32) -> bool) -> Vec<Choice> {
    labels
        .iter()
        .enumerate()
        .map(|(i, l)| Choice {
            label: (*l).into(),
            enabled: offered(i as i32),
        })
        .collect()
}

/// Replace a model only when its contents change, so buttons aren't
/// rebuilt under the pointer on every update.
fn set_if_changed<T: Clone + PartialEq + 'static>(
    current: ModelRc<T>,
    new: Vec<T>,
    set: impl FnOnce(ModelRc<T>),
) {
    if current.iter().collect::<Vec<T>>() != new {
        set(ModelRc::new(VecModel::from(new)));
    }
}

/// The filters a dropdown lists: those the DAC offers, plus the current one
/// if the mask leaves it out, so the dropdown never hides the real setting.
/// Returns the names, the raw value of each entry, and the current entry.
fn filter_list(
    names: &[&str],
    mask: OptionMask,
    current: i32,
) -> (Vec<SharedString>, Vec<i32>, i32) {
    let raws: Vec<i32> = (0..names.len() as i32)
        .filter(|&r| mask.allows(r) || r == current)
        .collect();
    let labels = raws.iter().map(|&r| names[r as usize].into()).collect();
    let index = raws
        .iter()
        .position(|&r| r == current)
        .map_or(-1, |i| i as i32);
    (labels, raws, index)
}

fn apply(g: &Dac, snap: &Snap) {
    let d = &snap.dac;
    g.set_connected(d.connected());
    g.set_status(snap.status().into());
    let mut notes: Vec<&str> = Vec::new();
    if !d.note.is_empty() {
        notes.push(&d.note);
    }
    if !snap.audio.warning.is_empty() {
        notes.push(&snap.audio.warning);
    }
    if !snap.audio.notice.is_empty() {
        notes.push(&snap.audio.notice);
    }
    g.set_note(notes.join("  ").into());
    g.set_note_is_error(d.note_is_error || !snap.audio.warning.is_empty());
    let lim = d.limits.unwrap_or_default();
    g.set_ceiling_db(lim.ceiling_db as f32);
    g.set_floor_db(lim.floor_db as f32);
    g.set_jump_known(d.limits.is_some());
    g.set_jump_enabled(lim.jump_limit);
    g.set_jump_db(lim.max_jump_db as f32);
    g.set_jump_min(JUMP_MIN_DB as f32);
    g.set_jump_max(JUMP_MAX_DB as f32);
    g.set_keys_enabled(snap.prefs.volume_keys);
    g.set_key_step_index(i32::from(snap.prefs.key_step.clamp(1, 2)) - 1);
    g.set_hold_enabled(snap.prefs.hold_os_volume);
    g.set_dac_os_volume_enabled(snap.prefs.dac_mode_os_volume);
    g.set_autostart_enabled(snap.prefs.autostart);
    g.set_update_enabled(snap.prefs.auto_update);
    g.set_autostart_status(snap.autostart.as_str().into());
    g.set_update_status(snap.update.as_str().into());
    g.set_keys_status(snap.audio.keys.as_str().into());
    g.set_keys_permission(snap.audio.keys_permission);
    g.set_audio_status(snap.audio.hold.as_str().into());
    g.set_desktop_integration(cfg!(any(target_os = "linux", target_os = "macos", windows)));
    g.set_desktop_name(if cfg!(target_os = "macos") {
        "macOS".into()
    } else if cfg!(windows) {
        "Windows".into()
    } else {
        "Plasma".into()
    });
    g.set_autostart_supported(cfg!(any(target_os = "linux", target_os = "macos", windows)));
    g.set_updates_supported(crate::update::asset_name().is_some());
    set_if_changed(
        g.get_scenes(),
        snap.scenes
            .iter()
            .map(|s| SharedString::from(s.name.as_str()))
            .collect(),
        |m| g.set_scenes(m),
    );

    g.set_volume_ack(d.volume_ack);
    g.set_volume_has_target(d.volume_target.is_some());
    g.set_volume_target_db(d.volume_target.unwrap_or_default() as f32);
    let Some(s) = d.settings.as_ref().filter(|_| d.connected()) else {
        g.set_powered(true);
        g.set_muted(false);
        return;
    };
    g.set_powered(s.powered);
    g.set_volume_db(s.volume.db() as f32);
    g.set_muted(s.muted);
    g.set_volume_fixed(s.decode_mode == DecodeMode::Dac);

    let m = &s.masks;
    set_if_changed(
        g.get_inputs(),
        choices(&["USB", "Optical", "Coaxial", "Bluetooth"], |i| {
            m.input.allows(i)
        }),
        |x| g.set_inputs(x),
    );
    g.set_input(s.input.raw());
    set_if_changed(
        g.get_outputs(),
        choices(&["RCA", "TRS", "Both"], |i| m.output.allows(i)),
        |x| g.set_outputs(x),
    );
    g.set_output(s.output.raw());
    set_if_changed(
        g.get_brightnesses(),
        choices(&["1", "2", "3"], |i| m.brightness.allows(i)),
        |x| g.set_brightnesses(x),
    );
    g.set_brightness(s.screen_brightness);
    g.set_peq(s.peq.clamp(0, 3));
    let (labels, raws, index) = filter_list(&PCM_FILTER_NAMES, m.pcm_filter, s.pcm_filter);
    set_if_changed(g.get_pcm_filters(), labels, |x| g.set_pcm_filters(x));
    set_if_changed(g.get_pcm_filter_values(), raws, |x| {
        g.set_pcm_filter_values(x)
    });
    g.set_pcm_filter(index);
    let (labels, raws, index) = filter_list(&DSD_FILTER_NAMES, m.dsd_filter, s.dsd_filter);
    set_if_changed(g.get_dsd_filters(), labels, |x| g.set_dsd_filters(x));
    set_if_changed(g.get_dsd_filter_values(), raws, |x| {
        g.set_dsd_filter_values(x)
    });
    g.set_dsd_filter(index);
    g.set_dsd_filter_locked(s.output_level == OutputLevel::High);
    g.set_balance_db(s.balance.db() as f32);
    g.set_polarity_reversed(s.polarity == Polarity::Reverse);
    g.set_decode_mode(s.decode_mode.raw());
    g.set_output_level(i32::from(s.output_level == OutputLevel::High));
    g.set_auto_off_index(
        AUTO_POWER_TIMEOUTS
            .iter()
            .position(|&v| v == s.auto_power_timeout)
            .map_or(-1, |i| i as i32),
    );
    g.set_dim_index(
        DIM_SCREEN_TIMEOUTS
            .iter()
            .position(|&v| v == s.dim_screen_timeout)
            .map_or(-1, |i| i as i32),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_list_keeps_offered_and_current() {
        // Mask offers F-1, F-2 and F-4; the DAC is set to F-6.
        let (labels, raws, index) = filter_list(&PCM_FILTER_NAMES, OptionMask(0b1011), 5);
        assert_eq!(raws, vec![0, 1, 3, 5]);
        assert_eq!(labels[2], "F-4: SD Slow Roll-Off");
        assert_eq!(index, 3);
        let (_, raws, index) = filter_list(&DSD_FILTER_NAMES, OptionMask(0b11), 1);
        assert_eq!((raws, index), (vec![0, 1], 1));
    }
}
