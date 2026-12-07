//! `ksni` tray icon (StatusNotifierItem). Left click toggles the window,
//! scroll changes the volume, middle click toggles mute. The menu has
//! mute, standby, input, output, PEQ and scenes, Open, Settings and Quit.

use ksni::menu::{CheckmarkItem, RadioGroup, RadioItem, StandardItem, SubMenu};
use ksni::{Icon, MenuItem, Orientation, ToolTip};
use topctl_proto::Setting;
use topctl_proto::types::{Input, Output};
use tracing::debug;

use crate::device::{self, Cmd};
use crate::{Snap, ui};

pub struct Tray {
    pub snap: Snap,
    pub dev: device::Handle,
}

const INPUTS: [&str; 4] = ["USB", "Optical", "Coaxial", "Bluetooth"];
const OUTPUTS: [&str; 3] = ["RCA", "TRS", "Both"];
const PEQS: [&str; 4] = ["Off", "EQ1", "EQ2", "EQ3"];

impl Tray {
    fn connected(&self) -> bool {
        self.snap.dac.connected()
    }

    fn radio(
        &self,
        label: &str,
        options: &[&str],
        selected: Option<usize>,
        offered: impl Fn(usize) -> bool,
        select: impl Fn(&mut Self, usize) + Send + 'static,
    ) -> MenuItem<Self> {
        SubMenu {
            label: label.into(),
            enabled: self.connected() && self.snap.powered(),
            submenu: vec![
                RadioGroup {
                    // An out-of-range index shows nothing selected.
                    selected: selected.unwrap_or(usize::MAX),
                    select: Box::new(select),
                    options: options
                        .iter()
                        .enumerate()
                        .map(|(i, l)| RadioItem {
                            label: (*l).into(),
                            enabled: offered(i),
                            ..Default::default()
                        })
                        .collect(),
                }
                .into(),
            ],
            ..Default::default()
        }
        .into()
    }
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "topcontrol".into()
    }

    fn title(&self) -> String {
        crate::APP_NAME.into()
    }

    fn icon_name(&self) -> String {
        // Empty, so hosts use `icon_pixmap` (the app's own icon).
        String::new()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        let state = if !self.connected() {
            TrayState::Disconnected
        } else if !self.snap.powered() {
            TrayState::Standby
        } else if self.snap.dac.settings.as_ref().is_some_and(|s| s.muted) {
            TrayState::Muted
        } else {
            TrayState::Normal
        };
        icons(state)
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: crate::APP_NAME.into(),
            description: self.snap.tooltip(),
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        debug!("tray: left click");
        ui::toggle_main();
    }

    fn secondary_activate(&mut self, _x: i32, _y: i32) {
        debug!("tray: middle click");
        self.dev.send(Cmd::ToggleMute);
    }

    fn scroll(&mut self, delta: i32, orientation: Orientation) {
        debug!(delta, ?orientation, "tray: scroll");
        if orientation != Orientation::Vertical || delta == 0 {
            return;
        }
        // Plasma sends 120 per wheel notch; smaller deltas come from
        // touchpads. One notch, or any smaller movement, is one step.
        // Positive is taken as wheel up (G0; not yet checked with a real
        // mouse).
        let notches = (delta.abs() / 120).max(1) * delta.signum();
        self.dev.send(Cmd::Step(notches));
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let s = self.snap.dac.settings.as_ref();
        let on = self.connected();
        let mut items: Vec<MenuItem<Self>> = vec![
            CheckmarkItem {
                label: "Mute".into(),
                checked: s.is_some_and(|s| s.muted),
                enabled: on,
                activate: Box::new(|t: &mut Self| t.dev.send(Cmd::ToggleMute)),
                ..Default::default()
            }
            .into(),
            CheckmarkItem {
                label: "Standby".into(),
                checked: on && !self.snap.powered(),
                enabled: on,
                activate: Box::new(|t: &mut Self| t.dev.send(Cmd::TogglePower)),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            self.radio(
                "Input",
                &INPUTS,
                s.map(|s| s.input.raw() as usize),
                |i| s.is_some_and(|s| s.masks.input.allows(i as i32)),
                |t, i| {
                    t.dev
                        .send(Cmd::Set(Setting::Input, Input::from_raw(i as i32).raw()))
                },
            ),
            self.radio(
                "Output",
                &OUTPUTS,
                s.map(|s| s.output.raw() as usize),
                |i| s.is_some_and(|s| s.masks.output.allows(i as i32)),
                |t, i| {
                    t.dev
                        .send(Cmd::Set(Setting::Output, Output::from_raw(i as i32).raw()))
                },
            ),
            self.radio(
                "PEQ",
                &PEQS,
                s.map(|s| s.peq.clamp(0, 3) as usize),
                |_| true,
                |t, i| t.dev.send(Cmd::Set(Setting::PeqPreset, i as i32 - 1)),
            ),
        ];
        let scenes: Vec<MenuItem<Self>> = if self.snap.scenes.is_empty() {
            vec![
                StandardItem {
                    label: "No scenes yet".into(),
                    enabled: false,
                    ..Default::default()
                }
                .into(),
            ]
        } else {
            self.snap
                .scenes
                .iter()
                .map(|sc| {
                    let scene = sc.clone();
                    StandardItem {
                        label: sc.name.replace('_', "__"),
                        enabled: on,
                        activate: Box::new(move |t: &mut Self| {
                            t.dev.send(Cmd::ApplyScene(scene.clone()))
                        }),
                        ..Default::default()
                    }
                    .into()
                })
                .collect()
        };
        items.push(
            SubMenu {
                label: "Scenes".into(),
                submenu: scenes,
                ..Default::default()
            }
            .into(),
        );
        items.extend([
            MenuItem::Separator,
            StandardItem {
                label: "Open".into(),
                activate: Box::new(|_| ui::show_main()),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Settings…".into(),
                icon_name: "configure".into(),
                activate: Box::new(|_| ui::show_settings()),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Quit".into(),
                icon_name: "application-exit".into(),
                activate: Box::new(|_| ui::quit()),
                ..Default::default()
            }
            .into(),
        ]);
        items
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TrayState {
    Normal,
    Muted,
    Standby,
    Disconnected,
}

/// Tray pixel sizes handed to the host, which picks the closest one.
const SIZES: [u32; 4] = [16, 22, 32, 48];

/// The tray icon for `state`, rendered once per state and kept.
fn icons(state: TrayState) -> Vec<Icon> {
    use std::sync::OnceLock;
    static CACHE: [OnceLock<Vec<Icon>>; 4] = [const { OnceLock::new() }; 4];
    let (i, svg) = match state {
        TrayState::Normal => (0, include_str!("../ui/tray/normal.svg")),
        TrayState::Muted => (1, include_str!("../ui/tray/muted.svg")),
        TrayState::Standby => (2, include_str!("../ui/tray/standby.svg")),
        TrayState::Disconnected => (3, include_str!("../ui/tray/disconnected.svg")),
    };
    CACHE[i].get_or_init(|| render(svg)).clone()
}

fn render(svg: &str) -> Vec<Icon> {
    use resvg::{tiny_skia, usvg};
    let tree = match usvg::Tree::from_str(svg, &usvg::Options::default()) {
        Ok(t) => t,
        Err(e) => {
            tracing::warn!(error = %e, "tray icon SVG did not parse");
            return Vec::new();
        }
    };
    SIZES
        .iter()
        .filter_map(|&px| {
            let mut pixmap = tiny_skia::Pixmap::new(px, px)?;
            let scale = px as f32 / tree.size().width();
            resvg::render(
                &tree,
                tiny_skia::Transform::from_scale(scale, scale),
                &mut pixmap.as_mut(),
            );
            // tiny-skia gives premultiplied RGBA; StatusNotifierItem wants
            // straight ARGB32 in network byte order.
            let data = pixmap
                .pixels()
                .iter()
                .flat_map(|p| {
                    let c = p.demultiply();
                    [c.alpha(), c.red(), c.green(), c.blue()]
                })
                .collect();
            Some(Icon {
                width: px as i32,
                height: px as i32,
                data,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tray_state_renders_at_every_size() {
        for state in [
            TrayState::Normal,
            TrayState::Muted,
            TrayState::Standby,
            TrayState::Disconnected,
        ] {
            let icons = icons(state);
            assert_eq!(icons.len(), SIZES.len());
            for (icon, px) in icons.iter().zip(SIZES) {
                assert_eq!(icon.data.len(), (px * px * 4) as usize);
                // Not blank.
                assert!(icon.data.chunks(4).any(|p| p[0] > 0));
            }
        }
    }
}
