# Accent color

The app's highlight (volume level, slider handle, floor-to-ceiling band, ceiling marker, selected buttons) follows the desktop's accent color on every platform, and changes live when the user changes it in system settings.

## Where the color comes from

Slint's Fluent style does most of the work: it reads the system accent and tints `Palette.accent-background` with it. The app's own drawing uses `Colors.accent` in `ui/app.slint`, which is that palette color.

| Platform | Setting | How Slint reads it | Live updates |
|---|---|---|---|
| KDE Plasma | System Settings, Colors, Accent (including "from wallpaper") | XDG settings portal, `org.freedesktop.appearance` `accent-color` | Portal `SettingChanged` |
| GNOME 47 and later | Settings, Appearance, Accent color | Same portal key | Same signal |
| Windows | Settings, Personalization, Colors, Accent color | DWM colorization (`DwmGetColorizationColor`) | Only when light or dark mode changes, so the app adds its own (below) |
| macOS | System Settings, Appearance, Theme, Color | The app reads `NSColor.controlAccentColor` itself: Slint 1.19.1 never gets it (below) | The app checks twice a second |

- **Windows:** `src/accent.rs` reads `UISettings.GetColorValue(UIColorType::Accent)` at startup and on every `ColorValuesChanged`, and sets `Colors.system-accent` on each window. It uses the same tint as Slint. Standard widgets (switches, combo boxes, selected buttons) still take Slint's color, so after a change they catch up at the next light or dark switch or restart. The lighter and darker accent shades (`AccentLight1` to `AccentLight3`, `AccentDark1` to `AccentDark3`) aren't used.
- **macOS:** Slint 1.19.1 checks `NSColor::class().responds_to(sel!(controlAccentColor))` before reading the accent. objc2's `responds_to` checks instance methods, but `controlAccentColor` is a class method, so the check always fails and Slint reports no accent. `src/accent.rs` reads `controlAccentColor` in sRGB at startup and every 500 ms. It sets `Colors.system-accent` and Slint's own accent, so standard widgets follow too. macOS's change notification needs `unsafe`, which the crate denies, so the app polls instead. Slint clears its accent when it opens a native window, so standard widgets can show Fluent blue for up to half a second when a window first opens. Setting Slint's accent uses the internal `i-slint-core` crate, pinned to Slint's exact version. Drop this once Slint fixes the check. The separate Text highlight color (`selectedTextBackgroundColor`) isn't used.
- **Plasma:** the portal reports the color scheme's selection background, which Breeze Dark makes a little darker than the raw `AccentColor` in `kdeglobals`. The hue is the same, and the tint only uses hue and chroma.
- **No accent reported** (an older desktop, no portal, or a failed read): the app keeps Fluent's own blue, as before.

## The tint keeps contrast

Slint doesn't use the accent as is. It takes the accent's hue and chroma in Oklch and keeps the lightness of Fluent's default accent for the theme (`#005FB8` light, `#60CDFF` dark). The highlight is then always about as light or dark as before, so it keeps its contrast with the window and with the text on primary buttons. A yellow accent becomes a dark gold on a light theme, for example. Grays (macOS Graphite, white, black) give a neutral gray.

`tests/accent.rs` checks 19 desktop accents on both themes: the highlight against the window background (at least 3:1), primary-button text on it (at least 4.5:1), and the hue staying within 25 degrees of the accent. Very bright accents such as Windows gold can't be shown at Fluent's dark-theme lightness, so their hue moves a little when clipped.

## Hearing-safety cues

The warning for a volume outside the markers mustn't look like the normal level:

- **Color:** amber, unless the highlight's hue is within 40 degrees of amber and red is further from it. Then it's red. Hues are Oklch and taken after the tint, which can move an accent's hue when it clips. Yellow and gold accents get red; red and blue keep amber. Orange sits near the switch point (a hue of about 45 on the light theme and 52 on the dark one): on the light theme the oranges tested (Breeze `#f67400`, Plasma's accent swatch `#e9643a`, macOS `#f7821b`) all keep amber, and on the dark theme Breeze and macOS orange get red while Plasma's swatch keeps amber. The test checks that the warning is always at least 20 degrees of hue away from the accent and at least 3:1 against the background.
- **Shape:** the slider handle turns square and outlined, the ruler's value line gets thicker, and the dB reading gets a ⚠. None of these depend on color.
- **Ceiling marker:** outlined, so it stays distinct from the gray floor marker even with a gray accent.

The status dot (green, amber, red), the danger color and the tray icon don't follow the accent.

## Snapshots

`cargo run -p topcontrol --example snapshot -- <out-dir>` also writes `main-accent-purple-light.png`, `main-accent-green-dark.png` and `main-accent-yellow-light.png`, each with the volume above the ceiling so the warning shows next to the accent.
