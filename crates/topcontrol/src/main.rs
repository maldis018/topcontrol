//! Top Control desktop app for TOPPING DACs (tested with the E50 II; Linux, KDE Plasma
//! first). See docs/gui-design.md.
//!
//! Threads: the Slint event loop on the main thread, the device thread
//! (owns the `Session`), the `ksni` tray, the audio controller (default
//! output, volume keys, optional OS-volume hold) and a logind listener for
//! suspend and resume.
//!
//! Usage: topcontrol [--hidden]
//!        topcontrol --restore-keys    give the volume keys back to Plasma
//!        topcontrol --version

// Windows release builds open no console window. Logs then go to a file as
// well (`logfile.rs`), and `--version` still prints to a pipe, which is how
// the updater checks a new binary. Debug builds keep the console.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

/// The app's display name.
pub const APP_NAME: &str = "Top Control";
/// Desktop entry and icon name (reverse-DNS, `dev.aldis` namespace).
pub const APP_ID: &str = "dev.aldis.topcontrol";

#[cfg(any(target_os = "macos", target_os = "windows"))]
mod alert;
mod autostart;
mod config;
mod ctl;
mod devbuild;
mod device;
#[cfg(windows)]
mod logfile;
#[cfg(any(target_os = "macos", test))]
mod macos;
mod scenes;
mod ui;
mod update;
#[cfg(any(windows, test))]
mod win;

#[cfg(any(windows, target_os = "macos"))]
mod accent;
#[cfg(target_os = "linux")]
mod audio;
#[cfg(target_os = "linux")]
mod keys;
#[cfg(target_os = "linux")]
mod single;
// Single instance without D-Bus; used on macOS and Windows, tested on
// every platform.
#[cfg_attr(target_os = "linux", allow(dead_code))]
mod instance;
#[cfg(target_os = "linux")]
mod sleep;
#[cfg(unix)]
mod testsock;
#[cfg(target_os = "linux")]
mod tray;
#[cfg(any(target_os = "macos", windows, test))]
mod wake;
// macOS and Windows tray (tray-icon).
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod systray;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Result, anyhow};
use slint::ComponentHandle;
use topctl_proto::command::{AUTO_POWER_TIMEOUTS, DIM_SCREEN_TIMEOUTS};
use topctl_proto::types::{Balance, DecodeMode};
use topctl_proto::{Setting, Settings};
use tracing::{info, warn};

use config::{Config, Prefs};
use device::{Cmd, DacState, LimitsChange, Link};
use scenes::{Field, Scene};

slint::include_modules!();

/// What the OS side reports (`ctl`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AudioState {
    pub default_is_e50: bool,
    /// E50 II sink's OS volume: percent and dB.
    pub e50_os: Option<(f64, f64)>,
    pub keys_taken: bool,
    /// Taking the keys waits for a permission (macOS: Accessibility); the
    /// Settings window offers to open the OS's settings for it.
    pub keys_permission: bool,
    pub keys: String,
    pub hold: String,
    /// Shown in the main window: something the user should know about.
    pub warning: String,
    /// Shown in the main window too, but not as an error.
    pub notice: String,
}

/// Everything the windows and the tray show.
#[derive(Debug, Clone, Default)]
pub struct Snap {
    pub dac: DacState,
    pub audio: AudioState,
    pub prefs: Prefs,
    pub scenes: Vec<Scene>,
    /// Settings window notes for autostart and updates.
    pub autostart: String,
    pub update: String,
}

impl Snap {
    pub fn powered(&self) -> bool {
        self.dac.settings.as_ref().is_none_or(|s| s.powered)
    }

    /// The DAC is connected and in DAC mode, so its level is fixed.
    pub fn dac_fixed(&self) -> bool {
        self.dac.connected()
            && self
                .dac
                .settings
                .as_ref()
                .is_some_and(|s| s.decode_mode == DecodeMode::Dac)
    }

    /// What the OS-volume hold depends on: connected, DAC mode, muted.
    fn hold_inputs(&self) -> (bool, bool, bool) {
        let muted = self.dac.settings.as_ref().is_some_and(|s| s.muted);
        (self.dac.connected(), self.dac_fixed(), muted)
    }

    pub fn status(&self) -> String {
        match &self.dac.link {
            Link::Searching => "Looking for the E50 II…".into(),
            Link::Suspended => "System asleep; reconnecting after resume".into(),
            Link::Lost(why) => format!("Not connected ({why}). Retrying…"),
            Link::Connected => match &self.dac.settings {
                None => "Connecting…".into(),
                Some(s) if !s.powered => "E50 II in standby".into(),
                Some(s) => {
                    let fw = self.dac.mcu_version.as_deref().unwrap_or("?");
                    format!(
                        "E50 II · firmware {fw} · {} · {}",
                        input_label(s),
                        s.sample_rate.label()
                    )
                }
            },
        }
    }

    pub fn tooltip(&self) -> String {
        if !self.dac.connected() {
            return "Not connected".into();
        }
        let Some(s) = &self.dac.settings else {
            return String::new();
        };
        if !s.powered {
            return "Standby".into();
        }
        let mute = if s.muted { ", muted" } else { "" };
        let level = if s.decode_mode == DecodeMode::Dac {
            "DAC mode (fixed level)".to_owned()
        } else {
            s.volume.to_string()
        };
        format!(
            "{level}{mute}\n{} · {}",
            input_label(s),
            s.sample_rate.label()
        )
    }
}

fn input_label(s: &Settings) -> &'static str {
    ["USB", "Optical", "Coaxial", "Bluetooth"]
        .get(s.input.raw() as usize)
        .copied()
        .unwrap_or("unknown input")
}

/// Shared app state: what is shown, and what is saved.
struct App {
    snap: Mutex<Snap>,
    config: Mutex<Config>,
    dev: OnceLock<device::Handle>,
    updater: OnceLock<update::Handle>,
    /// This binary, resolved at startup (before an update can replace it).
    exe: PathBuf,
    #[cfg(target_os = "linux")]
    tray: OnceLock<ksni::blocking::Handle<tray::Tray>>,
    ctl: OnceLock<ctl::Handle>,
}

static APP: OnceLock<Arc<App>> = OnceLock::new();

fn app() -> &'static Arc<App> {
    APP.get().expect("app initialized")
}

impl App {
    fn send(&self, cmd: Cmd) {
        match self.dev.get() {
            Some(d) => d.send(cmd),
            None => warn!("device thread not started"),
        }
    }

    /// Push the current state to the windows and the tray.
    fn publish(&self) {
        let snap = self.snap.lock().expect("snap").clone();
        #[cfg(target_os = "linux")]
        if let Some(t) = self.tray.get() {
            let s = snap.clone();
            t.update(move |tr| tr.snap = s);
        }
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        systray::update(&snap);
        ui::update(snap);
    }

    fn save(&self) {
        let c = self.config.lock().expect("config").clone();
        if let Err(e) = c.save() {
            warn!("saving config: {e:#}");
        }
    }

    fn set_prefs(&self, p: Prefs) {
        let old = {
            let mut c = self.config.lock().expect("config");
            if c.prefs == p {
                return;
            }
            std::mem::replace(&mut c.prefs, p.clone())
        };
        info!(?p, "preferences changed");
        self.save();
        let note = if old.autostart != p.autostart {
            Some(autostart_note(p.autostart, &self.exe))
        } else {
            None
        };
        if old.auto_update != p.auto_update
            && let Some(u) = self.updater.get()
        {
            u.send(update::Msg::Enabled(p.auto_update));
        }
        {
            let mut s = self.snap.lock().expect("snap");
            s.prefs = p.clone();
            if let Some(n) = note {
                s.autostart = n;
            }
        }
        self.send(Cmd::StepSize(p.step()));
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        if let Some(c) = self.ctl.get() {
            c.prefs(p);
        }
        self.publish();
    }

    fn set_scenes(&self, scenes: Vec<Scene>) {
        self.config.lock().expect("config").scenes = scenes.clone();
        self.save();
        self.snap.lock().expect("snap").scenes = scenes;
        self.publish();
    }

    fn on_dac(&self, st: &DacState) {
        let save = {
            let mut c = self.config.lock().expect("config");
            if st.limits.is_some() && c.limits != st.limits {
                c.limits = st.limits;
                true
            } else {
                false
            }
        };
        if save {
            self.save();
        }
        let (was, now) = {
            let mut s = self.snap.lock().expect("snap");
            let was = s.hold_inputs();
            s.dac = st.clone();
            (was, s.hold_inputs())
        };
        // The OS-volume hold depends on these but sees no OS audio event
        // when they change (after connecting, muting, switching mode).
        if was != now
            && let Some(c) = self.ctl.get()
        {
            c.dac_fixed(now.1);
        }
        self.publish();
    }
}

/// Make the login item match the setting; returns the note the Settings
/// window shows (empty when all is well).
fn autostart_note(enabled: bool, exe: &Path) -> String {
    use autostart::Outcome;
    match autostart::sync(enabled, exe) {
        Ok(Outcome::SkippedDevBuild) => {
            info!("development build: autostart entry left alone");
            "This is a development build, so no login entry is written.".into()
        }
        Ok(Outcome::Unsupported) => "Start at login isn't available on this platform yet.".into(),
        Ok(_) => String::new(),
        Err(e) => {
            warn!("autostart: {e:#}");
            format!("Couldn't update the login entry: {e:#}")
        }
    }
}

/// Whether closing the main window can hide it: only with a tray to bring
/// it back. Linux keeps hiding even when no StatusNotifierItem host is
/// running (as before); macOS and Windows need their tray to exist.
#[cfg(any(target_os = "macos", target_os = "windows"))]
fn has_tray() -> bool {
    systray::active()
}
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn has_tray() -> bool {
    cfg!(target_os = "linux")
}

/// Set when an update is in place; `main` re-executes after shutdown.
static RESTART: AtomicBool = AtomicBool::new(false);

/// The tallest a window opens, even on a tall screen: a 1080p screen at
/// 100% less a panel and a title bar.
const MAX_FIT_HEIGHT: f32 = 1000.0;

/// The shortest a fitted window gets, however short the screen.
const MIN_FIT_HEIGHT: f32 = 320.0;

/// What a fitted window leaves of the screen's logical height for the
/// desktop around it: a panel, dock or taskbar (Windows 11's taskbar is 48
/// px, a KDE panel 44, the GNOME top bar 32, the macOS menu bar 24 to 37)
/// plus the window's own title bar (about 30 to 40 px), which the
/// requested size leaves out.
const SCREEN_MARGIN: f32 = 80.0;

/// The cap when the window's monitor isn't known (not a winit window, or
/// no monitor reported yet): the shortest common screen, a 1080p screen at
/// 150% (720 logical px), less `SCREEN_MARGIN`. That also fits a 1366 x
/// 768 laptop, so the window scrolls rather than running off the screen.
const UNKNOWN_SCREEN_FIT_HEIGHT: f32 = 640.0;

/// How the main window gets its size. Only the UI thread uses it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum MainFit {
    /// The user sized it: that size is saved and restored.
    User,
    /// To be fitted to its content after its first frame.
    Pending,
    /// Fitted to its content at this logical width and height, and fitted
    /// again when the content's height changes (a note appears or goes).
    /// Not saved, so the next launch fits it too.
    Fitted(f32, f32),
}

thread_local! {
    static MAIN_FIT: std::cell::Cell<MainFit> = const { std::cell::Cell::new(MainFit::User) };
}

fn near(size: slint::LogicalSize, width: f32, height: f32) -> bool {
    (size.width - width).abs() <= 1.0 && (size.height - height).abs() <= 1.0
}

/// The logical height of the monitor the window is on, if winit knows it.
fn screen_height(win: &slint::Window) -> Option<f32> {
    use slint::winit_030::WinitWindowAccessor;
    win.with_winit_window(|w| {
        let monitor = w.current_monitor()?;
        Some((f64::from(monitor.size().height) / monitor.scale_factor()) as f32)
    })
    .flatten()
}

/// The tallest a window can be fitted on a screen of this logical height:
/// the screen less `SCREEN_MARGIN`, at most `MAX_FIT_HEIGHT`.
fn fit_cap(screen_height: Option<f32>) -> f32 {
    match screen_height {
        Some(h) if h.is_finite() && h > 0.0 => {
            (h - SCREEN_MARGIN).clamp(MIN_FIT_HEIGHT, MAX_FIT_HEIGHT)
        }
        _ => UNKNOWN_SCREEN_FIT_HEIGHT,
    }
}

/// The height to give a window whose content is `fit_height` tall, on a
/// screen of `screen_height` logical px.
fn fitted_height(fit_height: f32, screen_height: Option<f32>) -> f32 {
    fit_height
        .ceil()
        .clamp(MIN_FIT_HEIGHT, fit_cap(screen_height))
}

fn fitted_height_for(win: &slint::Window, fit_height: f32) -> f32 {
    let screen = screen_height(win);
    if screen.is_none() {
        info!("window's monitor unknown: capping its height at {UNKNOWN_SCREEN_FIT_HEIGHT}");
    }
    fitted_height(fit_height, screen)
}

/// Sizes a window to show its content without scrolling, after its first
/// frame, and tells `on_fit` the size. Not sooner: the height depends on
/// the width (the main window stacks its columns when narrow, and text
/// wraps), the window system reports the real width only once the window
/// is up, and Slint switches between the wide and narrow layouts only when
/// it draws. Returns false, leaving the size alone, if the renderer can't
/// report frames.
fn fit_after_first_frame<C: ComponentHandle + 'static>(
    c: &C,
    fit_height: fn(&C) -> f32,
    on_fit: fn(f32, f32),
) -> bool {
    let weak = c.as_weak();
    let done = std::cell::Cell::new(false);
    let notifier = c.window().set_rendering_notifier(move |state, _| {
        if done.get() || !matches!(state, slint::RenderingState::AfterRendering) {
            return;
        }
        done.set(true);
        // Resize outside the renderer's callback.
        let weak = weak.clone();
        slint::Timer::single_shot(std::time::Duration::ZERO, move || {
            let Some(c) = weak.upgrade() else { return };
            let win = c.window();
            let size = win.size().to_logical(win.scale_factor());
            let height = fitted_height_for(win, fit_height(&c));
            info!(
                width = size.width,
                from = size.height,
                to = height,
                "fitting the window to its content"
            );
            on_fit(size.width, height);
            win.set_size(slint::LogicalSize::new(size.width, height));
            // On Wayland the compositor's first configure can arrive after
            // this and put the old size back: check once more.
            let weak = weak.clone();
            slint::Timer::single_shot(std::time::Duration::from_millis(300), move || {
                let Some(c) = weak.upgrade() else { return };
                let win = c.window();
                let now = win.size().to_logical(win.scale_factor());
                let height = fitted_height_for(win, fit_height(&c));
                if !near(now, size.width, height) {
                    info!(
                        now = now.height,
                        to = height,
                        "window size didn't take: fitting again"
                    );
                    on_fit(size.width, height);
                    win.set_size(slint::LogicalSize::new(size.width, height));
                }
            });
        });
    });
    if let Err(e) = &notifier {
        warn!("can't fit the window to its content: {e}");
    }
    notifier.is_ok()
}

/// Fits the main window to its content again after the content's height
/// changed, if it's still at the size the app gave it.
fn refit_main(m: &MainWindow) {
    let MainFit::Fitted(width, height) = MAIN_FIT.get() else {
        return;
    };
    let win = m.window();
    // Resized by the user, or not settled yet: leave it to remember_size.
    if !near(win.size().to_logical(win.scale_factor()), width, height) {
        return;
    }
    let new = fitted_height_for(win, m.get_fit_height());
    if (new - height).abs() > 1.0 {
        MAIN_FIT.set(MainFit::Fitted(width, new));
        win.set_size(slint::LogicalSize::new(width, new));
    }
}

/// Remember the main window's logical size (saved on exit), once the user
/// has sized it; a window the app fitted to its content isn't saved.
pub fn remember_size(w: &MainWindow) {
    let win = w.window();
    let size = win.size().to_logical(win.scale_factor());
    match MAIN_FIT.get() {
        MainFit::Pending => return,
        MainFit::Fitted(width, height) if near(size, width, height) => return,
        MainFit::Fitted(..) => {
            info!(
                width = size.width,
                height = size.height,
                "window resized: keeping that size"
            );
            MAIN_FIT.set(MainFit::User);
        }
        MainFit::User => {}
    }
    if size.width >= 100.0 && size.height >= 100.0 {
        app().config.lock().expect("config").window = Some(config::Window {
            width: size.width,
            height: size.height,
        });
    }
}

/// Map a UI setting key and index to a DAC write.
fn ui_setting(key: &str, i: i32) -> Option<(Setting, i32)> {
    Some(match key {
        "input" => (Setting::Input, i),
        "output" => (Setting::Output, i),
        "peq" => (Setting::PeqPreset, i - 1),
        "pcm-filter" => (Setting::PcmFilter, i),
        "dsd-filter" => (Setting::DsdFilter, i),
        "polarity" => (Setting::Polarity, i),
        "brightness" => (Setting::Brightness, i),
        "decode-mode" => (Setting::DecodeMode, i),
        "output-level" => (Setting::OutputLevel, i),
        "auto-off" => (
            Setting::AutoPowerTimeout,
            *AUTO_POWER_TIMEOUTS.get(usize::try_from(i).ok()?)?,
        ),
        "dim" => (
            Setting::DimScreenTimeout,
            *DIM_SCREEN_TIMEOUTS.get(usize::try_from(i).ok()?)?,
        ),
        _ => return None,
    })
}

/// Wire the callbacks of one window's `Dac` global.
fn wire(g: &Dac) {
    g.on_step(|n| app().send(Cmd::Step(n)));
    g.on_set_volume(|db, seq| app().send(Cmd::SetVolume(f64::from(db), seq)));
    g.on_toggle_mute(|| app().send(Cmd::ToggleMute));
    g.on_toggle_power(|| app().send(Cmd::TogglePower));
    g.on_limits_changed(|floor, ceiling| {
        app().send(Cmd::Limits(LimitsChange::Markers {
            floor_db: f64::from(floor),
            ceiling_db: f64::from(ceiling),
        }));
    });
    g.on_jump_set(|db| app().send(Cmd::Limits(LimitsChange::JumpOn(f64::from(db)))));
    g.on_ask_jump_off(ui::show_jump_off);
    g.on_set(|key, i| match ui_setting(&key, i) {
        Some((setting, value)) => app().send(Cmd::Set(setting, value)),
        None => warn!(%key, i, "unknown UI setting"),
    });
    g.on_set_balance(|db| {
        let snapped = (f64::from(db) * 2.0).round() / 2.0;
        match Balance::from_db(snapped) {
            Some(b) => app().send(Cmd::Set(Setting::Balance, b.0)),
            None => warn!(db, "balance out of range"),
        }
    });
    g.on_apply_scene(|i| {
        let scene = app()
            .snap
            .lock()
            .expect("snap")
            .scenes
            .get(i as usize)
            .cloned();
        if let Some(s) = scene {
            app().send(Cmd::ApplyScene(s));
        }
    });
    g.on_delete_scene(|i| {
        let mut scenes = app().snap.lock().expect("snap").scenes.clone();
        if (i as usize) < scenes.len() {
            let gone = scenes.remove(i as usize);
            info!(name = %gone.name, "scene deleted");
            app().set_scenes(scenes);
        }
    });
    g.on_open_scene_dialog(|| {
        ui::with(|w| {
            let d = &w.scene;
            let n = app().snap.lock().expect("snap").scenes.len();
            d.set_name(format!("Scene {}", n + 1).into());
            d.set_summary(
                "Loud settings (DAC mode, output level) and power are never part of a scene. \
                 Volume is applied within your floor and ceiling."
                    .into(),
            );
            if let Err(e) = d.show() {
                warn!("scene dialog: {e}");
            }
        });
    });
    g.on_open_settings(ui::show_settings);
    g.on_open_key_permission(|| {
        // Only macOS asks for a permission (Accessibility, for the event
        // tap); the URL opens that pane of System Settings.
        #[cfg(target_os = "macos")]
        if let Err(e) = std::process::Command::new("/usr/bin/open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
            .spawn()
        {
            warn!("opening Accessibility settings: {e}");
        }
    });
    g.on_check_updates(|| {
        if let Some(u) = app().updater.get() {
            u.send(update::Msg::CheckNow);
        }
    });
    g.on_prefs_changed(|| {
        ui::with(|w| {
            let g = w.settings.global::<Dac>();
            let p = Prefs {
                volume_keys: g.get_keys_enabled(),
                key_step: if g.get_key_step_index() == 1 { 2 } else { 1 },
                hold_os_volume: g.get_hold_enabled(),
                dac_mode_os_volume: g.get_dac_os_volume_enabled(),
                autostart: g.get_autostart_enabled(),
                auto_update: g.get_update_enabled(),
            };
            app().set_prefs(p);
        });
    });
}

fn save_scene(d: &SceneDialog) {
    let ticked = [
        (d.get_volume(), Field::Volume),
        (d.get_input(), Field::Input),
        (d.get_output(), Field::Output),
        (d.get_peq(), Field::Peq),
        (d.get_filters(), Field::PcmFilter),
        (d.get_filters(), Field::DsdFilter),
        (d.get_balance(), Field::Balance),
        (d.get_polarity(), Field::Polarity),
        (d.get_brightness(), Field::Brightness),
    ];
    let fields: Vec<Field> = ticked.iter().filter(|t| t.0).map(|t| t.1).collect();
    let name = d.get_name().to_string();
    if name.trim().is_empty() || fields.is_empty() {
        return;
    }
    let (settings, mut scenes) = {
        let s = app().snap.lock().expect("snap");
        (s.dac.settings.clone(), s.scenes.clone())
    };
    let Some(settings) = settings else {
        warn!("not connected: scene not saved");
        return;
    };
    let scene = Scene::capture(&name, &fields, &settings);
    info!(name = %scene.name, n = scene.entries.len(), "scene saved");
    match scenes.iter_mut().find(|s| s.name == scene.name) {
        Some(existing) => *existing = scene,
        None => scenes.push(scene),
    }
    app().set_scenes(scenes);
    let _ = d.hide();
}

struct Args {
    hidden: bool,
    restore_keys: bool,
    /// Started by the updater's restart (`restart`): wait for the exiting
    /// copy's single-instance lock instead of handing over to it. Only
    /// Windows needs it (its restart spawns the new copy before this one
    /// exits); Linux ignores it, and the macOS `exec` frees the lock at
    /// once. Every later version must keep accepting it, since the version
    /// before restarts into it with this flag.
    restarted: bool,
}

/// The arguments `restart` starts the new copy with.
fn restart_args(hidden: bool) -> Vec<&'static str> {
    let mut v = vec!["--restarted"];
    if hidden {
        v.push("--hidden");
    }
    v
}

/// How long a starting copy waits for another copy's single-instance lock.
#[cfg_attr(target_os = "linux", allow(dead_code))]
fn instance_wait(a: &Args) -> std::time::Duration {
    if a.restarted {
        std::time::Duration::from_secs(20)
    } else {
        std::time::Duration::ZERO
    }
}

fn parse_args() -> Result<Args> {
    parse_args_from(std::env::args().skip(1))
}

fn parse_args_from(args: impl IntoIterator<Item = String>) -> Result<Args> {
    let mut a = Args {
        hidden: false,
        restore_keys: false,
        restarted: false,
    };
    for arg in args {
        match arg.as_str() {
            "--hidden" => a.hidden = true,
            "--restore-keys" => a.restore_keys = true,
            // Internal: passed by `restart`, so not in --help.
            "--restarted" => a.restarted = true,
            // The updater runs a downloaded binary with this to check it.
            "-V" | "--version" => {
                println!("topcontrol {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            "-h" | "--help" => {
                println!(
                    "topcontrol [--hidden]\n  --hidden        start in the tray\n  \
                     --restore-keys  give the volume keys back to Plasma and exit\n  \
                     --version       print the version and exit"
                );
                std::process::exit(0);
            }
            other => return Err(anyhow!("unknown argument {other}")),
        }
    }
    Ok(a)
}

#[cfg(target_os = "linux")]
fn restore_keys(why: &str) {
    match zbus::blocking::Connection::session() {
        Ok(c) => match keys::restore(&c) {
            Ok(()) => info!("Plasma volume keys restored ({why})"),
            Err(e) => warn!("restoring Plasma volume keys ({why}): {e:#}"),
        },
        Err(e) => warn!("D-Bus session bus ({why}): {e}"),
    }
}

/// Start the audio controller (volume keys and the OS-volume hold).
fn spawn_ctl(
    app_: &Arc<App>,
    prefs: Prefs,
    dev: device::Handle,
    keys: Box<dyn ctl::VolumeKeys>,
    connect: ctl::Connect,
) {
    match ctl::spawn(prefs, dev, keys, connect, |a| {
        app().snap.lock().expect("snap").audio = a.clone();
        app().publish();
    }) {
        Ok(h) => {
            // Set the handle first, then send the current state: a change
            // reported before the handle was set went nowhere, and one
            // reported after it is sent by `on_dac` itself.
            let _ = app_.ctl.set(h.clone());
            h.dac_fixed(app_.snap.lock().expect("snap").dac_fixed());
        }
        Err(e) => warn!("audio controller: {e:#}"),
    }
}

fn main() -> Result<()> {
    let log = tracing_subscriber::fmt().with_env_filter(
        tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
    );
    #[cfg(windows)]
    {
        use tracing_subscriber::fmt::writer::MakeWriterExt;
        log.with_ansi(false)
            .with_writer(std::io::stderr.and(|| logfile::LogFile))
            .init();
    }
    #[cfg(not(windows))]
    log.init();
    let args = parse_args()?;

    // Only one copy runs. This comes first: a second copy must not touch the
    // volume keys, which the running copy holds.
    #[cfg(target_os = "linux")]
    let _instance = if args.restore_keys {
        None
    } else {
        match single::claim(args.hidden) {
            Ok(single::Claim::First(conn)) => Some(conn),
            Ok(single::Claim::Handed) => {
                if args.hidden {
                    info!("already running; left it in the tray");
                } else {
                    info!("already running; showed its window");
                }
                return Ok(());
            }
            Err(e) => {
                warn!("single-instance check: {e:#}");
                None
            }
        }
    };

    #[cfg(target_os = "linux")]
    {
        // Crash recovery: a run killed with SIGKILL may have left the volume
        // keys bound to a component that no longer exists.
        restore_keys("startup");
        if args.restore_keys {
            println!("Plasma volume keys restored");
            return Ok(());
        }
        // Give the keys back if any thread panics, too.
        let default_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            ctl::SHUTTING_DOWN.store(true, std::sync::atomic::Ordering::SeqCst);
            restore_keys("panic");
            default_hook(info);
        }));
    }
    #[cfg(not(target_os = "linux"))]
    if args.restore_keys {
        return Ok(());
    }
    // macOS and Windows: one copy only (on macOS, LaunchServices covers a
    // second `open` of the bundle, but not `open -n` or running the binary
    // directly; Windows has nothing of its own). A copy the updater
    // restarted waits for the exiting one (see `restart`).
    #[cfg(not(target_os = "linux"))]
    let _instance = {
        let wait = instance_wait(&args);
        match instance::default_dir().map(|d| instance::claim(&d, args.hidden, wait, ui::show_main))
        {
            Some(Ok(instance::Claim::First(guard))) => Some(guard),
            Some(Ok(instance::Claim::Handed)) => {
                // Record why this copy exits in the running copy's log.
                #[cfg(windows)]
                logfile::append();
                return Ok(());
            }
            Some(Err(e)) => {
                warn!("single-instance check: {e:#}");
                None
            }
            None => None,
        }
    };
    // Only the copy that runs opens (and so rotates) the log file: a second
    // copy handing over, or the updater's `--version` check, leaves the
    // running copy's log alone.
    #[cfg(windows)]
    logfile::start();

    // Resolved now: after an update replaces the file, /proc/self/exe
    // points at the old, unlinked image.
    // If canonicalizing fails (some Windows RAM and network drives), keep
    // the unresolved path: autostart writes it into the login item, where a
    // bare name would start nothing.
    let exe = std::env::current_exe()
        .map(|p| p.canonicalize().unwrap_or(p))
        .unwrap_or_else(|_| PathBuf::from("topcontrol"));
    let config = Config::load();
    info!(
        path = ?config::path(),
        hold = config.prefs.hold_os_volume,
        keys = config.prefs.volume_keys,
        "starting"
    );
    let app_ = Arc::new(App {
        snap: Mutex::new(Snap {
            prefs: config.prefs.clone(),
            scenes: config.scenes.clone(),
            // First run with the default (on) creates the entry.
            autostart: autostart_note(config.prefs.autostart, &exe),
            // Shown straight away where there's nothing to check.
            update: if update::asset_name().is_none() {
                update::Status::Unsupported.label()
            } else {
                String::new()
            },
            ..Snap::default()
        }),
        config: Mutex::new(config.clone()),
        dev: OnceLock::new(),
        updater: OnceLock::new(),
        exe: exe.clone(),
        #[cfg(target_os = "linux")]
        tray: OnceLock::new(),
        ctl: OnceLock::new(),
    });
    let _ = APP.set(app_.clone());

    let main = MainWindow::new()?;
    // Wayland compositors take the window and taskbar icon from the
    // .desktop file whose name matches this id (see packaging/linux). It
    // needs the platform, which creating the first window sets up, and must
    // come before any window is shown.
    if let Err(e) = slint::set_xdg_app_id(APP_ID) {
        tracing::warn!(error = %e, "could not set the xdg app id");
    }
    let settings = SettingsWindow::new()?;
    settings.set_version(display_version().into());
    // The main window fits its content until the user resizes it (then
    // that size is saved); the settings window always opens that way (its
    // size isn't saved), when the DAC's status lines are known.
    if config.window.is_none() {
        MAIN_FIT.set(MainFit::Pending);
        if !fit_after_first_frame(&main, MainWindow::get_fit_height, |w, h| {
            MAIN_FIT.set(MainFit::Fitted(w, h));
        }) {
            MAIN_FIT.set(MainFit::User);
        }
        let weak = main.as_weak();
        main.on_fit_changed(move || {
            if let Some(m) = weak.upgrade() {
                refit_main(&m);
            }
        });
    }
    fit_after_first_frame(&settings, SettingsWindow::get_fit_height, |_, _| {});
    let scene = SceneDialog::new()?;
    let jump_off = JumpOffDialog::new()?;
    wire(&main.global::<Dac>());
    wire(&settings.global::<Dac>());
    wire(&scene.global::<Dac>());
    if let Some(size) = &config.window {
        main.window().set_size(slint::LogicalSize::new(
            size.width.max(340.0),
            size.height.max(320.0),
        ));
    }
    {
        // Save the window size half a second after it stops changing.
        let timer = std::rc::Rc::new(slint::Timer::default());
        let weak = main.as_weak();
        main.on_resized(move || {
            let weak = weak.clone();
            timer.start(
                slint::TimerMode::SingleShot,
                std::time::Duration::from_millis(500),
                move || {
                    if let Some(m) = weak.upgrade()
                        && m.window().is_visible()
                    {
                        remember_size(&m);
                        app().save();
                    }
                },
            );
        });
    }
    {
        let weak = main.as_weak();
        main.window().on_close_requested(move || {
            if let Some(m) = weak.upgrade() {
                remember_size(&m);
            }
            if has_tray() {
                info!("window closed: hiding to the tray");
            } else {
                // No tray (and winit doesn't reopen a window from the
                // Dock), so a hidden window could never come back: quit.
                info!("window closed: quitting (no tray)");
                ui::quit();
            }
            slint::CloseRequestResponse::HideWindow
        });
    }
    {
        // Both ways of closing Settings save (or put back) a number typed
        // in the jump-limit field but not yet committed.
        let weak = settings.as_weak();
        settings.on_close_requested(move || {
            if let Some(s) = weak.upgrade() {
                s.invoke_commit_jump();
                let _ = s.hide();
            }
        });
        let weak = settings.as_weak();
        settings.window().on_close_requested(move || {
            if let Some(s) = weak.upgrade() {
                s.invoke_commit_jump();
            }
            slint::CloseRequestResponse::HideWindow
        });
        scene
            .window()
            .on_close_requested(|| slint::CloseRequestResponse::HideWindow);
        // Closing the jump-limit dialog is a Cancel: the limit stays on.
        jump_off.window().on_close_requested(|| {
            info!("jump limit: turning off cancelled");
            slint::CloseRequestResponse::HideWindow
        });
    }
    {
        let weak = jump_off.as_weak();
        jump_off.on_confirm(move || {
            if let Some(d) = weak.upgrade() {
                let _ = d.hide();
            }
            info!("jump limit: turning off confirmed");
            app().send(Cmd::Limits(LimitsChange::JumpOff));
        });
        let weak = jump_off.as_weak();
        jump_off.on_cancel(move || {
            if let Some(d) = weak.upgrade() {
                let _ = d.hide();
            }
            info!("jump limit: turning off cancelled");
        });
    }
    {
        let weak = scene.as_weak();
        scene.on_save(move || {
            if let Some(d) = weak.upgrade() {
                save_scene(&d);
            }
        });
        let weak = scene.as_weak();
        scene.on_cancel(move || {
            if let Some(d) = weak.upgrade() {
                let _ = d.hide();
            }
        });
    }
    ui::install(ui::Windows {
        main: main.clone_strong(),
        settings,
        scene,
        jump_off,
    });
    #[cfg(any(windows, target_os = "macos"))]
    accent::watch();

    let (dev, dev_thread) =
        device::spawn(config.limits, config.prefs.step(), |st| app().on_dac(st));
    let _ = app_.dev.set(dev.clone());
    let updater = update::spawn(
        config.prefs.auto_update,
        exe.clone(),
        |st| {
            app().snap.lock().expect("snap").update = st.label();
            app().publish();
        },
        || {
            RESTART.store(true, Ordering::SeqCst);
            ui::quit();
        },
    );
    let _ = app_.updater.set(updater);
    #[cfg(unix)]
    if let Err(e) = testsock::spawn() {
        warn!("test socket: {e:#}");
    }

    #[cfg(target_os = "linux")]
    {
        use ksni::blocking::TrayMethods;
        let tray = tray::Tray {
            snap: app_.snap.lock().expect("snap").clone(),
            dev: dev.clone(),
        };
        match tray.spawn() {
            Ok(h) => {
                let _ = app_.tray.set(h);
            }
            Err(e) => warn!("tray (StatusNotifierItem): {e}"),
        }
        let keys: Box<dyn ctl::VolumeKeys> = match keys::KGlobalAccel::new() {
            Ok(k) => Box::new(k),
            Err(e) => {
                warn!("D-Bus session bus for kglobalaccel: {e:#}");
                Box::new(ctl::NoKeys {
                    desktop: "the desktop",
                    why: format!("kglobalaccel is not reachable: {e:#}"),
                })
            }
        };
        spawn_ctl(
            &app_,
            config.prefs.clone(),
            dev.clone(),
            keys,
            audio::connector(),
        );
        if let Err(e) = sleep::spawn(dev.clone()) {
            warn!("logind (suspend and resume): {e:#}");
        }
    }
    #[cfg(any(target_os = "macos", windows))]
    if let Err(e) = wake::spawn(dev.clone()) {
        warn!("sleep detection: {e:#}");
    }
    #[cfg(target_os = "macos")]
    spawn_ctl(
        &app_,
        config.prefs.clone(),
        dev.clone(),
        Box::new(macos::EventTap),
        macos::connector(),
    );
    #[cfg(windows)]
    spawn_ctl(
        &app_,
        config.prefs.clone(),
        dev.clone(),
        Box::new(win::KeyHook),
        win::connector(),
    );
    #[cfg(unix)]
    {
        let mut signals = signal_hook::iterator::Signals::new([
            signal_hook::consts::SIGINT,
            signal_hook::consts::SIGTERM,
            signal_hook::consts::SIGHUP,
        ])?;
        std::thread::spawn(move || {
            if let Some(sig) = signals.forever().next() {
                info!(sig, "signal: quitting");
                ui::quit();
            }
        });
    }

    // macOS and Windows: the tray appears once the loop runs; if it can't
    // be created, it shows the window instead (systray::spawn).
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    systray::spawn();
    // Without a tray a hidden start would leave no way to reach the window.
    let tray_platform = cfg!(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "windows"
    ));
    if !args.hidden || !tray_platform {
        main.show()?;
    }
    app_.publish();
    slint::run_event_loop_until_quit()?;

    // Every exit path (tray Quit, SIGINT, SIGTERM, SIGHUP) ends here.
    info!("quitting");
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    systray::shutdown();
    ctl::SHUTTING_DOWN.store(true, std::sync::atomic::Ordering::SeqCst);
    if let Some(c) = app_.ctl.get() {
        c.shutdown(std::time::Duration::from_secs(3));
    }
    #[cfg(target_os = "linux")]
    restore_keys("exit");
    let was_visible = main.window().is_visible();
    if was_visible {
        remember_size(&main);
    }
    app_.save();
    dev.send(Cmd::Quit);
    let _ = dev_thread.join();
    #[cfg(target_os = "linux")]
    if let Some(t) = app_.tray.get() {
        t.shutdown().wait();
    }
    if RESTART.load(Ordering::SeqCst) {
        // Let the new copy claim the single-instance name straight away.
        #[cfg(target_os = "linux")]
        if let Some(c) = &_instance {
            let _ = c.release_name(APP_ID);
        }
        restart(&exe, !was_visible);
    }
    Ok(())
}

/// Start the (updated) binary in place of this process, in the tray if the
/// window was hidden. On Unix this is `exec`, so a systemd service keeps
/// its PID.
///
/// macOS: `exe` is `<bundle>/Contents/MacOS/topcontrol`, and the updater
/// has swapped the new bundle in at the same path, so this runs the new
/// one. `exec`, not `open -n`, because it keeps a single copy: the
/// instance lock and socket (`instance.rs`) are close-on-exec, so the lock
/// is free the moment the new image starts, in the same process. With
/// `open -n` the new copy would start while this one still held the lock,
/// find it taken and hand over to this exiting copy, leaving none running.
///
/// Windows: the running `.exe` was renamed to `<exe>.old`, so `exe` is the
/// new binary; it is spawned and this process exits. The new copy waits
/// (`--restarted`) for this one to release the instance lock, then deletes
/// the `.old` file once this one is gone.
fn restart(exe: &Path, hidden: bool) {
    let mut cmd = std::process::Command::new(exe);
    cmd.args(restart_args(hidden));
    info!(exe = %exe.display(), hidden, "restarting after update");
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let e = cmd.exec();
        warn!("restart failed: {e}");
    }
    #[cfg(not(unix))]
    if let Err(e) = cmd.spawn() {
        warn!("restart failed: {e}");
    }
}

/// The version the settings window shows: `v0.6.0 (abc1234)`, the commit
/// in its 7-character short form, or just `v0.6.0` when the build had no
/// git checkout (see build.rs).
fn display_version() -> String {
    let version = env!("CARGO_PKG_VERSION");
    match env!("TOPCONTROL_GIT_SHA") {
        "" => format!("v{version}"),
        sha => format!("v{version} ({sha})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restart_args_parse_back_and_make_the_new_copy_wait() {
        let a = parse_args_from(restart_args(true).into_iter().map(String::from)).unwrap();
        assert!(a.restarted && a.hidden && !a.restore_keys);
        assert_eq!(instance_wait(&a), std::time::Duration::from_secs(20));
        let a = parse_args_from(restart_args(false).into_iter().map(String::from)).unwrap();
        assert!(a.restarted && !a.hidden);
        // An ordinary start (a second launch, a login start) hands over at once.
        let a = parse_args_from(["--hidden".to_string()]).unwrap();
        assert!(!a.restarted);
        assert_eq!(instance_wait(&a), std::time::Duration::ZERO);
        assert!(parse_args_from(["--bogus".to_string()]).is_err());
    }

    #[test]
    fn fitted_height_stays_on_the_screen() {
        // Settings' content on Linux, on a 1366 x 768 laptop and a 1080p
        // screen at 125% (864 logical px): the screen less the margin.
        assert_eq!(fitted_height(948.3, Some(768.0)), 688.0);
        assert_eq!(fitted_height(948.3, Some(864.0)), 784.0);
        // Content that fits is left alone, rounded up.
        assert_eq!(fitted_height(600.2, Some(864.0)), 601.0);
        // A tall screen still stops at MAX_FIT_HEIGHT.
        assert_eq!(fitted_height(1400.0, Some(2160.0)), MAX_FIT_HEIGHT);
        // Unknown monitor: the conservative cap.
        assert_eq!(fitted_height(948.3, None), UNKNOWN_SCREEN_FIT_HEIGHT);
        assert_eq!(
            fitted_height(948.3, Some(f32::NAN)),
            UNKNOWN_SCREEN_FIT_HEIGHT
        );
        // A tiny screen and tiny content: never below the minimum.
        assert_eq!(fitted_height(948.3, Some(300.0)), MIN_FIT_HEIGHT);
        assert_eq!(fitted_height(100.0, Some(864.0)), MIN_FIT_HEIGHT);
    }
}
