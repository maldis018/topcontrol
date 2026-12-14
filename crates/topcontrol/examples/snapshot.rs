//! Render the GUI's windows offscreen to PNG with Slint's software
//! renderer, filled with representative DAC state. For documentation and
//! for checking the layout without a display (for example while the
//! session is locked).
//!
//! cargo run -p topcontrol --example snapshot -- <out-dir>

use std::rc::Rc;

use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{Platform, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, ModelRc, PhysicalSize, VecModel};

slint::include_modules!();

struct Offscreen(Rc<MinimalSoftwareWindow>);

impl Platform for Offscreen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}

fn fill(g: &Dac) {
    g.set_connected(true);
    g.set_status("E50 II · firmware 1.69 · USB · 48 kHz".into());
    g.set_volume_db(-7.5);
    g.set_ceiling_db(-7.5);
    g.set_floor_db(-60.0);
    g.set_jump_known(true);
    g.set_input(0);
    g.set_output(2);
    g.set_peq(0);
    g.set_pcm_filter(2);
    g.set_brightness(1);
    g.set_auto_off_index(2);
    g.set_dim_index(0);
    g.set_keys_status("Volume keys: controlling the DAC.".into());
    g.set_audio_status("E50 II OS volume 35% (-27.4 dB). Hold off.".into());
    g.set_scenes(ModelRc::new(VecModel::from(vec![
        "Desk".into(),
        "Late night".into(),
    ])));
}

fn save(win: &MinimalSoftwareWindow, w: u32, h: u32, path: &str) {
    let mut buf = vec![PremultipliedRgbaColor::default(); (w * h) as usize];
    win.request_redraw();
    win.draw_if_needed(|r| {
        r.render(&mut buf, w as usize);
    });
    let mut bytes = Vec::with_capacity(buf.len() * 4);
    for p in &buf {
        bytes.extend_from_slice(&[p.red, p.green, p.blue, 255]);
    }
    let file = std::fs::File::create(path).expect("create png");
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .and_then(|mut wr| wr.write_image_data(&bytes))
        .expect("write png");
    println!("{path}");
}

fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Offscreen(win.clone()))).expect("platform");
    let scale = 1.25_f32;
    win.dispatch_event(WindowEvent::ScaleFactorChanged {
        scale_factor: scale,
    });
    let shots: [(&str, &str, f32, f32, bool); 9] = [
        ("main", "main-dark.png", 720.0, 480.0, true),
        ("main", "main-light.png", 720.0, 480.0, false),
        ("main", "main-narrow-dark.png", 420.0, 640.0, true),
        ("main", "main-wide-light.png", 1280.0, 560.0, false),
        ("settings", "settings-dark.png", 520.0, 640.0, true),
        // As on macOS: no volume keys, OS volume hold, autostart or updates.
        (
            "settings-macos",
            "settings-macos-dark.png",
            520.0,
            640.0,
            true,
        ),
        ("scene", "scene-dialog-light.png", 380.0, 470.0, false),
        // The jump limit turned off, and the dialog asked first.
        (
            "settings-jump-off",
            "settings-jump-off-light.png",
            520.0,
            640.0,
            false,
        ),
        ("jump-off", "jump-off-dialog-dark.png", 440.0, 170.0, true),
    ];
    for (which, name, lw, lh, dark) in shots {
        let (w, h) = ((lw * scale) as u32, (lh * scale) as u32);
        win.set_size(PhysicalSize::new(w, h));
        let scheme = if dark {
            slint::language::ColorScheme::Dark
        } else {
            slint::language::ColorScheme::Light
        };
        let path = format!("{out}/{name}");
        match which {
            "main" => {
                let ui = MainWindow::new().expect("main");
                ui.global::<Palette>().set_color_scheme(scheme);
                fill(&ui.global::<Dac>());
                if name.contains("narrow") {
                    ui.global::<Dac>().set_volume_db(-5.0);
                    ui.global::<Dac>().set_dsd_filter_locked(true);
                    ui.global::<Dac>()
                        .set_note("At your ceiling (-7.5 dB).".into());
                }
                ui.show().expect("show");
                save(&win, w, h, &path);
                ui.hide().ok();
            }
            "jump-off" => {
                let ui = JumpOffDialog::new().expect("jump-off");
                ui.global::<Palette>().set_color_scheme(scheme);
                ui.show().expect("show");
                save(&win, w, h, &path);
                ui.hide().ok();
            }
            "settings" | "settings-macos" | "settings-jump-off" => {
                let ui = SettingsWindow::new().expect("settings");
                ui.global::<Palette>().set_color_scheme(scheme);
                fill(&ui.global::<Dac>());
                if which == "settings-jump-off" {
                    ui.global::<Dac>().set_jump_enabled(false);
                    ui.global::<Dac>().set_jump_db(4.5);
                }
                if which == "settings-macos" {
                    // macOS (and Windows): volume keys and the OS-volume
                    // hold with the OS's name, start at login and updates
                    // (ui::apply).
                    let g = ui.global::<Dac>();
                    g.set_desktop_integration(true);
                    g.set_desktop_name("macOS".into());
                    g.set_autostart_supported(true);
                    g.set_updates_supported(true);
                }
                ui.show().expect("show");
                save(&win, w, h, &path);
                ui.hide().ok();
            }
            _ => {
                let ui = SceneDialog::new().expect("scene");
                ui.global::<Palette>().set_color_scheme(scheme);
                fill(&ui.global::<Dac>());
                ui.set_name("Desk".into());
                ui.show().expect("show");
                save(&win, w, h, &path);
                ui.hide().ok();
            }
        }
    }

    // System accent colors (Slint's testing backend sets it the way the
    // platform backends do). Each shows the volume above the ceiling, so the
    // hearing-safety cue is visible next to the accent.
    let accents: [(&str, u32, bool); 3] = [
        ("main-accent-purple-light.png", 0x9b59b6, false),
        ("main-accent-green-dark.png", 0x27ae60, true),
        ("main-accent-yellow-light.png", 0xfdbc4b, false),
    ];
    let (w, h) = ((720.0 * scale) as u32, (480.0 * scale) as u32);
    win.set_size(PhysicalSize::new(w, h));
    for (name, rgb, dark) in accents {
        let ui = MainWindow::new().expect("main");
        i_slint_backend_testing::set_system_accent_color(slint::Color::from_rgb_u8(
            (rgb >> 16) as u8,
            (rgb >> 8) as u8,
            rgb as u8,
        ));
        ui.global::<Palette>().set_color_scheme(if dark {
            slint::language::ColorScheme::Dark
        } else {
            slint::language::ColorScheme::Light
        });
        let g = ui.global::<Dac>();
        fill(&g);
        g.set_ceiling_db(-12.0);
        g.set_volume_db(-7.5);
        ui.show().expect("show");
        save(&win, w, h, &format!("{out}/{name}"));
        ui.hide().ok();
    }
    i_slint_backend_testing::set_system_accent_color(slint::Color::default());
}
