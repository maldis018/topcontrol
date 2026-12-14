//! `tray-icon` tray for macOS (menu bar) and Windows (notification area),
//! matching the Linux `ksni` tray in tray.rs: the same state icons, tooltip
//! and menu (mute, standby, input, output, PEQ and scenes, Open, Settings
//! and Quit).
//!
//! Left click opens the menu on macOS, as menu-bar items do, and toggles
//! the window on Windows (right click opens the menu there). `tray-icon`
//! reports no scroll and no usable middle click, so the Linux tray's scroll
//! for volume and middle click to mute have no equivalent here.
//!
//! Everything runs on the UI thread inside Slint's winit event loop: the
//! tray is created once the loop runs (macOS needs the run loop started),
//! and its menu and click handlers forward to the loop with
//! `invoke_from_event_loop`, so there is no second loop and no polling.

use std::cell::RefCell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use topctl_proto::Setting;
use topctl_proto::types::{Input, Output};
use tracing::{debug, warn};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use crate::device::Cmd;
use crate::{Snap, ui};

const INPUTS: [&str; 4] = ["USB", "Optical", "Coaxial", "Bluetooth"];
const OUTPUTS: [&str; 3] = ["RCA", "TRS", "Both"];
const PEQS: [&str; 4] = ["Off", "EQ1", "EQ2", "EQ3"];

/// Set once the tray icon exists: only then can a hidden window come back.
static ACTIVE: AtomicBool = AtomicBool::new(false);

thread_local! {
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
}

/// Whether the tray icon was created (closing the window then hides it).
pub fn active() -> bool {
    ACTIVE.load(Ordering::SeqCst)
}

/// Create the tray on the UI thread once the event loop runs. If that fails
/// the main window is shown, since nothing else could bring it back.
pub fn spawn() {
    slint::Timer::single_shot(std::time::Duration::ZERO, || {
        let snap = crate::app().snap.lock().expect("snap").clone();
        match Tray::new(snap) {
            Ok(t) => {
                TRAY.with(|cell| *cell.borrow_mut() = Some(t));
                ACTIVE.store(true, Ordering::SeqCst);
                install_handlers();
            }
            Err(e) => {
                warn!("tray: {e:#}");
                ui::show_main();
            }
        }
    });
}

/// Show `snap` in the tray (from any thread).
pub fn update(snap: &Snap) {
    let snap = snap.clone();
    // Before the loop runs there's no tray yet; `spawn` reads the latest
    // snap itself, so dropping this one loses nothing.
    let _ = slint::invoke_from_event_loop(move || {
        with_tray(|t| t.sync(snap));
    });
}

/// Remove the icon (call on the UI thread after the event loop ends).
/// Windows otherwise leaves a dead icon in the notification area until the
/// pointer passes over it.
pub fn shutdown() {
    ACTIVE.store(false, Ordering::SeqCst);
    TRAY.with(|cell| drop(cell.borrow_mut().take()));
}

fn with_tray(f: impl FnOnce(&mut Tray)) {
    TRAY.with(|cell| {
        if let Some(t) = cell.borrow_mut().as_mut() {
            f(t);
        }
    });
}

/// Route menu and icon events back into the Slint event loop. The handlers
/// run while the menu is being tracked, so the work is deferred until it
/// closes rather than changing the menu from inside its own callback.
fn install_handlers() {
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(|e: MenuEvent| {
        let id = e.id.0;
        if let Err(err) = slint::invoke_from_event_loop(move || on_menu(&id)) {
            warn!("tray menu: {err}");
        }
    })));
    #[cfg(target_os = "windows")]
    tray_icon::TrayIconEvent::set_event_handler(Some(|e: tray_icon::TrayIconEvent| {
        use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};
        // A double click arrives as click, double click, click. Without
        // this the second click would hide the window the first one
        // showed, so a double click (a common habit with tray icons) ends
        // with the window open.
        static SKIP_NEXT_CLICK: AtomicBool = AtomicBool::new(false);
        match e {
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } => {
                if !SKIP_NEXT_CLICK.swap(false, Ordering::SeqCst) {
                    debug!("tray: left click");
                    ui::toggle_main();
                }
            }
            TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            } => {
                debug!("tray: double click");
                SKIP_NEXT_CLICK.store(true, Ordering::SeqCst);
                ui::show_main();
            }
            // As on Linux: a middle click mutes or unmutes.
            TrayIconEvent::Click {
                button: MouseButton::Middle,
                button_state: MouseButtonState::Up,
                ..
            } => {
                debug!("tray: middle click");
                crate::app().send(Cmd::ToggleMute);
            }
            _ => {}
        }
    }));
}

fn on_menu(id: &str) {
    debug!(id, "tray: menu");
    match id {
        ID_OPEN => ui::show_main(),
        ID_SETTINGS => ui::show_settings(),
        ID_QUIT => ui::quit(),
        _ => with_tray(|t| t.activate(id)),
    }
}

const ID_MUTE: &str = "mute";
const ID_STANDBY: &str = "standby";
const ID_OPEN: &str = "open";
const ID_SETTINGS: &str = "settings";
const ID_QUIT: &str = "quit";

/// A submenu of check items, one of which (or none) is selected, standing
/// in for the radio groups the Linux tray has (muda has no radio items).
struct Radio {
    menu: Submenu,
    items: Vec<CheckMenuItem>,
}

impl Radio {
    fn new(prefix: &str, label: &str, options: &[&str]) -> Self {
        let items: Vec<CheckMenuItem> = options
            .iter()
            .enumerate()
            .map(|(i, l)| CheckMenuItem::with_id(format!("{prefix}:{i}"), l, false, false, None))
            .collect();
        let menu = Submenu::with_id(prefix, label, false);
        for item in &items {
            if let Err(e) = menu.append(item) {
                warn!("tray menu {label}: {e}");
            }
        }
        Radio { menu, items }
    }

    fn sync(&self, enabled: bool, selected: Option<usize>, offered: impl Fn(usize) -> bool) {
        self.menu.set_enabled(enabled);
        for (i, item) in self.items.iter().enumerate() {
            item.set_enabled(offered(i));
            item.set_checked(selected == Some(i));
        }
    }
}

struct Tray {
    icon: TrayIcon,
    snap: Snap,
    shown: Option<(TrayState, String)>,
    mute: CheckMenuItem,
    standby: CheckMenuItem,
    input: Radio,
    output: Radio,
    peq: Radio,
    scenes: Submenu,
    /// What the Scenes submenu was built from: names and whether enabled.
    scenes_built: Option<(Vec<String>, bool)>,
}

impl Tray {
    fn new(snap: Snap) -> anyhow::Result<Self> {
        let mute = CheckMenuItem::with_id(ID_MUTE, "Mute", false, false, None);
        let standby = CheckMenuItem::with_id(ID_STANDBY, "Standby", false, false, None);
        let input = Radio::new("input", "Input", &INPUTS);
        let output = Radio::new("output", "Output", &OUTPUTS);
        let peq = Radio::new("peq", "PEQ", &PEQS);
        let scenes = Submenu::with_id("scenes", "Scenes", true);
        let open = MenuItem::with_id(ID_OPEN, "Open", true, None);
        let settings = MenuItem::with_id(ID_SETTINGS, "Settings…", true, None);
        let quit = MenuItem::with_id(ID_QUIT, "Quit", true, None);
        let menu = Menu::new();
        menu.append_items(&[
            &mute,
            &standby,
            &PredefinedMenuItem::separator(),
            &input.menu,
            &output.menu,
            &peq.menu,
            &scenes,
            &PredefinedMenuItem::separator(),
            &open,
            &settings,
            &PredefinedMenuItem::separator(),
            &quit,
        ])?;

        let state = TrayState::of(&snap);
        let builder = TrayIconBuilder::new()
            .with_id(crate::APP_ID)
            .with_menu(Box::new(menu))
            .with_tooltip(tooltip(&snap));
        #[cfg(target_os = "macos")]
        let builder = builder
            .with_icon_templated(icon(state)?)
            // Keeps the icon's place in the menu bar if the user moves it.
            .with_autosave_name(crate::APP_ID);
        #[cfg(target_os = "windows")]
        let builder = builder
            .with_icon(icon(state)?)
            .with_menu_on_left_click(false);
        let icon = builder.build()?;

        let mut t = Tray {
            icon,
            snap: Snap::default(),
            shown: None,
            mute,
            standby,
            input,
            output,
            peq,
            scenes,
            scenes_built: None,
        };
        t.sync(snap);
        Ok(t)
    }

    /// Bring the icon, tooltip and menu in line with `snap`.
    fn sync(&mut self, snap: Snap) {
        self.snap = snap;
        let snap = &self.snap;
        let state = TrayState::of(snap);
        let tip = tooltip(snap);
        if self.shown.as_ref().is_none_or(|(s, _)| *s != state) {
            match icon(state) {
                #[cfg(target_os = "macos")]
                Ok(i) => {
                    if let Err(e) = self.icon.set_icon_templated(Some(i)) {
                        warn!("tray icon: {e}");
                    }
                }
                #[cfg(target_os = "windows")]
                Ok(i) => {
                    if let Err(e) = self.icon.set_icon(Some(i)) {
                        warn!("tray icon: {e}");
                    }
                }
                Err(e) => warn!("tray icon: {e:#}"),
            }
        }
        if self.shown.as_ref().is_none_or(|(_, t)| *t != tip)
            && let Err(e) = self.icon.set_tooltip(Some(&tip))
        {
            warn!("tray tooltip: {e}");
        }
        self.shown = Some((state, tip));

        let s = snap.dac.settings.as_ref();
        let on = snap.dac.connected();
        let live = on && snap.powered();
        self.mute.set_enabled(on);
        self.mute.set_checked(s.is_some_and(|s| s.muted));
        self.standby.set_enabled(on);
        self.standby.set_checked(on && !snap.powered());
        self.input
            .sync(live, s.map(|s| s.input.raw() as usize), |i| {
                s.is_some_and(|s| s.masks.input.allows(i as i32))
            });
        self.output
            .sync(live, s.map(|s| s.output.raw() as usize), |i| {
                s.is_some_and(|s| s.masks.output.allows(i as i32))
            });
        self.peq
            .sync(live, s.map(|s| s.peq.clamp(0, 3) as usize), |_| true);

        let names: Vec<String> = snap.scenes.iter().map(|s| s.name.clone()).collect();
        let want = (names, on);
        if self.scenes_built.as_ref() != Some(&want) {
            self.rebuild_scenes(&want.0, want.1);
            self.scenes_built = Some(want);
        }
    }

    fn rebuild_scenes(&self, names: &[String], enabled: bool) {
        while self.scenes.remove_at(0).is_some() {}
        let r = if names.is_empty() {
            self.scenes
                .append(&MenuItem::new("No scenes yet", false, None))
        } else {
            names.iter().enumerate().try_for_each(|(i, n)| {
                self.scenes.append(&MenuItem::with_id(
                    format!("scene:{i}"),
                    menu_label(n),
                    enabled,
                    None,
                ))
            })
        };
        if let Err(e) = r {
            warn!("tray scenes menu: {e}");
        }
    }

    /// Handle a click on a DAC item.
    fn activate(&mut self, id: &str) {
        let cmd = match id {
            ID_MUTE => Some(Cmd::ToggleMute),
            ID_STANDBY => Some(Cmd::TogglePower),
            _ => match id.split_once(':') {
                Some((kind, i)) => i.parse::<usize>().ok().and_then(|i| self.command(kind, i)),
                None => None,
            },
        };
        match cmd {
            Some(c) => crate::app().send(c),
            None => warn!(id, "tray: unknown menu item"),
        }
        // muda flips a check item's tick on click. Put back what the DAC
        // last reported; its reply to the command updates it properly.
        let snap = self.snap.clone();
        self.sync(snap);
    }

    fn command(&self, kind: &str, i: usize) -> Option<Cmd> {
        Some(match kind {
            "input" if i < INPUTS.len() => {
                Cmd::Set(Setting::Input, Input::from_raw(i as i32).raw())
            }
            "output" if i < OUTPUTS.len() => {
                Cmd::Set(Setting::Output, Output::from_raw(i as i32).raw())
            }
            "peq" if i < PEQS.len() => Cmd::Set(Setting::PeqPreset, i as i32 - 1),
            "scene" => Cmd::ApplyScene(self.snap.scenes.get(i)?.clone()),
            _ => return None,
        })
    }
}

/// muda reads `&` as a mnemonic marker (and strips it on macOS); `&&`
/// shows one `&`.
fn menu_label(s: &str) -> String {
    s.replace('&', "&&")
}

/// The Linux tray's title and description in one tooltip.
fn tooltip(snap: &Snap) -> String {
    let d = snap.tooltip();
    if d.is_empty() {
        crate::APP_NAME.into()
    } else {
        format!("{}\n{d}", crate::APP_NAME)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TrayState {
    Normal,
    Muted,
    Standby,
    Disconnected,
}

impl TrayState {
    fn of(snap: &Snap) -> Self {
        if !snap.dac.connected() {
            TrayState::Disconnected
        } else if !snap.powered() {
            TrayState::Standby
        } else if snap.dac.settings.as_ref().is_some_and(|s| s.muted) {
            TrayState::Muted
        } else {
            TrayState::Normal
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// macOS: monochrome template images, which the menu bar tints for light
/// and dark mode (only their alpha counts). Windows: the Linux tray's
/// colored icons.
#[cfg(target_os = "macos")]
fn svg(state: TrayState) -> &'static str {
    match state {
        TrayState::Normal => include_str!("../ui/tray/template/normal.svg"),
        TrayState::Muted => include_str!("../ui/tray/template/muted.svg"),
        TrayState::Standby => include_str!("../ui/tray/template/standby.svg"),
        TrayState::Disconnected => include_str!("../ui/tray/template/disconnected.svg"),
    }
}

#[cfg(target_os = "windows")]
fn svg(state: TrayState) -> &'static str {
    match state {
        TrayState::Normal => include_str!("../ui/tray/normal.svg"),
        TrayState::Muted => include_str!("../ui/tray/muted.svg"),
        TrayState::Standby => include_str!("../ui/tray/standby.svg"),
        TrayState::Disconnected => include_str!("../ui/tray/disconnected.svg"),
    }
}

/// Pixel size of the rendered icon. macOS: 36 px drawn at 2x, so 18 pt,
/// the usual menu-bar icon height, sharp on Retina. Windows: 32 px, which
/// the shell scales down to 16 px at 100% and shows as is at 200%.
#[cfg(target_os = "macos")]
const PX: u32 = 36;
#[cfg(target_os = "windows")]
const PX: u32 = 32;

fn icon(state: TrayState) -> anyhow::Result<Icon> {
    let rgba = rgba(state).ok_or_else(|| anyhow::anyhow!("tray icon SVG did not render"))?;
    #[cfg(target_os = "macos")]
    let icon = Icon::from_rgba_with_scale(rgba.to_vec(), PX, PX, 2.0)?;
    #[cfg(target_os = "windows")]
    let icon = Icon::from_rgba(rgba.to_vec(), PX, PX)?;
    Ok(icon)
}

/// The icon for `state` as straight RGBA, rendered once and kept.
fn rgba(state: TrayState) -> Option<&'static [u8]> {
    static CACHE: [OnceLock<Option<Vec<u8>>>; 4] = [const { OnceLock::new() }; 4];
    CACHE[state.index()]
        .get_or_init(|| render(svg(state), PX))
        .as_deref()
}

fn render(svg: &str, px: u32) -> Option<Vec<u8>> {
    use resvg::{tiny_skia, usvg};
    let tree = match usvg::Tree::from_str(svg, &usvg::Options::default()) {
        Ok(t) => t,
        Err(e) => {
            warn!(error = %e, "tray icon SVG did not parse");
            return None;
        }
    };
    let mut pixmap = tiny_skia::Pixmap::new(px, px)?;
    let scale = px as f32 / tree.size().width();
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    // tiny-skia gives premultiplied RGBA; tray-icon wants it straight.
    Some(
        pixmap
            .pixels()
            .iter()
            .flat_map(|p| {
                let c = p.demultiply();
                [c.red(), c.green(), c.blue(), c.alpha()]
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATES: [TrayState; 4] = [
        TrayState::Normal,
        TrayState::Muted,
        TrayState::Standby,
        TrayState::Disconnected,
    ];

    #[test]
    fn every_tray_state_renders() {
        for state in STATES {
            let px = rgba(state).expect("renders");
            assert_eq!(px.len(), (PX * PX * 4) as usize, "{state:?}");
            assert!(px.chunks(4).any(|p| p[3] > 0), "{state:?} is blank");
            // Each state looks different from the others.
            for other in STATES.iter().filter(|&&o| o != state) {
                assert_ne!(Some(px), rgba(*other), "{state:?} vs {other:?}");
            }
            assert!(icon(state).is_ok());
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn template_icons_are_monochrome() {
        for state in STATES {
            let px = rgba(state).expect("renders");
            assert!(
                px.chunks(4).all(|p| p[3] == 0 || p[..3] == [0, 0, 0]),
                "{state:?} has color; template images use only alpha"
            );
        }
    }

    #[test]
    fn menu_labels_escape_mnemonics() {
        assert_eq!(menu_label("Rock & Roll"), "Rock && Roll");
        assert_eq!(menu_label("Plain"), "Plain");
    }

    #[test]
    fn tray_state_follows_the_dac() {
        let snap = Snap::default();
        assert_eq!(TrayState::of(&snap), TrayState::Disconnected);
        assert_eq!(
            tooltip(&snap),
            format!("{}\nNot connected", crate::APP_NAME)
        );
    }
}
