//! The highlight follows the system accent and stays readable.
//!
//! Drives the real `ui/app.slint` through Slint's testing backend, which
//! sets the accent the way the platform backends do (portal on Linux,
//! controlAccentColor on macOS, DWM on Windows). One `#[test]`: the testing
//! backend can be set up only once per process.

use slint::{Color, ComponentHandle};

slint::include_modules!();

/// Accents the desktops ship: Plasma, GNOME 47, Windows and macOS, plus
/// the extremes. "Plasma orange" is Breeze's orange (#f67400); the orange
/// swatch in Plasma's accent picker is #e9643a (plasma-workspace,
/// kcms/colors/ui/AccentColorUI.qml).
const ACCENTS: &[(&str, u32)] = &[
    ("Plasma blue", 0x3daee9),
    ("Plasma orange", 0xf67400),
    ("Plasma swatch orange", 0xe9643a),
    ("Plasma yellow", 0xfdbc4b),
    ("Plasma red", 0xda4453),
    ("Plasma green", 0x27ae60),
    ("Plasma purple", 0x9b59b6),
    ("GNOME blue", 0x3584e4),
    ("GNOME teal", 0x2190a4),
    ("GNOME yellow", 0xc88800),
    ("GNOME orange", 0xed5b00),
    ("GNOME pink", 0xd56199),
    ("GNOME slate", 0x6f8396),
    ("Windows gold", 0xffb900),
    ("Windows default blue", 0x0078d4),
    ("macOS orange", 0xf7821b),
    ("macOS graphite", 0x8c8c8c),
    ("white", 0xffffff),
    ("black", 0x000000),
];

fn rgb(v: u32) -> Color {
    Color::from_rgb_u8((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// WCAG 2 relative luminance.
fn luminance(c: Color) -> f64 {
    let lin = |v: u8| {
        let v = f64::from(v) / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.red()) + 0.7152 * lin(c.green()) + 0.0722 * lin(c.blue())
}

/// WCAG 2 contrast ratio, 1 to 21.
fn contrast(a: Color, b: Color) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// Hue gap in degrees, or `None` for a gray.
fn hue_gap(a: Color, b: Color) -> Option<f32> {
    let (a, b) = (a.to_oklch(), b.to_oklch());
    if a.chroma < 0.04 || b.chroma < 0.04 {
        return None;
    }
    let d = (a.hue - b.hue).abs();
    Some(d.min(360.0 - d))
}

fn close(a: Color, b: Color) -> bool {
    let d = |x: u8, y: u8| x.abs_diff(y) <= 2;
    d(a.red(), b.red()) && d(a.green(), b.green()) && d(a.blue(), b.blue())
}

fn set_dark(ui: &MainWindow, dark: bool) {
    ui.global::<Palette>().set_color_scheme(if dark {
        slint::language::ColorScheme::Dark
    } else {
        slint::language::ColorScheme::Light
    });
}

#[test]
fn accent_color() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    let colors = ui.global::<Colors>();
    let palette = ui.global::<Palette>();

    // No accent reported: today's Fluent blue.
    for (dark, fluent) in [(false, 0x005fb8), (true, 0x60cdff)] {
        set_dark(&ui, dark);
        assert_eq!(colors.get_accent(), rgb(fluent), "fallback, dark={dark}");
        assert_eq!(
            colors.get_outside(),
            colors.get_warning(),
            "fallback cue is amber"
        );
    }

    let mut fails = Vec::new();
    let mut check = |ok: bool, msg: String| {
        if !ok {
            fails.push(msg);
        }
    };
    for &(name, v) in ACCENTS {
        let system = rgb(v);
        i_slint_backend_testing::set_system_accent_color(system);
        for dark in [false, true] {
            set_dark(&ui, dark);
            let what = format!("{name} (dark={dark})");
            let accent = colors.get_accent();
            let bg = palette.get_background().color();
            let outside = colors.get_outside();

            // Follows the accent's hue. Very bright accents (gold) fall
            // outside the screen's gamut at Fluent's lightness, so their hue
            // drifts a little when clipped.
            if let Some(gap) = hue_gap(accent, system) {
                check(gap < 25.0, format!("{what}: accent hue off by {gap}"));
            }
            // Non-text UI needs 3:1 against the window; the primary
            // button's text needs 4.5:1 on the accent.
            let r = contrast(accent, bg);
            check(r >= 3.0, format!("{what}: accent on background: {r:.2}"));
            let on_accent = palette.get_accent_foreground().color();
            let r = contrast(on_accent, accent);
            check(r >= 4.5, format!("{what}: text on accent: {r:.2}"));
            // The hearing-safety cue stays visible and apart from the accent.
            let r = contrast(outside, bg);
            check(r >= 3.0, format!("{what}: warning on background: {r:.2}"));
            if let Some(gap) = hue_gap(accent, outside) {
                check(
                    gap >= 20.0,
                    format!("{what}: warning {gap} degrees from accent"),
                );
            }

            // Windows' live path (Colors.system-accent) gives the same color
            // as Slint's own tint.
            colors.set_system_accent(system);
            check(
                close(colors.get_accent(), accent),
                format!("{what}: Windows path"),
            );
            colors.set_system_accent(Color::default());
        }
    }

    assert!(fails.is_empty(), "{}", fails.join("\n"));

    // The warning turns red when the tinted accent's hue is within 40
    // degrees of amber's and further from red's. Yellow does on both themes,
    // red and blue never do. Orange sits near the switch point (in Oklch, a
    // hue of about 45 on the light theme and 52 on the dark one), and the
    // tint moves its hue when it clips: on the light theme every orange
    // here lands at 35 to 40 and keeps amber; on the dark theme Breeze and
    // macOS orange land at 56 and 60 and get red. Values from ACCENTS above.
    let cases: &[(u32, bool, bool)] = &[
        // (accent, red on light, red on dark)
        (0xfdbc4b, true, true),   // Plasma yellow
        (0xda4453, false, false), // Plasma red
        (0x3daee9, false, false), // Plasma blue
        (0xf67400, false, true),  // Plasma (Breeze) orange
        (0xe9643a, false, false), // Plasma swatch orange
        (0xf7821b, false, true),  // macOS orange
    ];
    for dark in [false, true] {
        set_dark(&ui, dark);
        for &(v, red_light, red_dark) in cases {
            let red = if dark { red_dark } else { red_light };
            i_slint_backend_testing::set_system_accent_color(rgb(v));
            let want = if red {
                colors.get_danger()
            } else {
                colors.get_warning()
            };
            assert_eq!(colors.get_outside(), want, "accent {v:06x}, dark={dark}");
        }
    }
    set_dark(&ui, false);

    // The accent going away again restores the fallback.
    i_slint_backend_testing::set_system_accent_color(Color::default());
    assert_eq!(colors.get_accent(), rgb(0x005fb8), "accent cleared");
}
