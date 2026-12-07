# Accent color

The app's highlight (volume level, slider handle, floor-to-ceiling band, ceiling marker, selected buttons) follows the desktop's accent color on every platform, and changes live when the user changes it in system settings.

## Where the color comes from

Slint's Fluent style does most of the work: it reads the system accent and tints `Palette.accent-background` with it. The app's own drawing uses `Colors.accent` in `ui/app.slint`, which is that palette color.

| Platform | Setting | How Slint reads it | Live updates |
|---|---|---|---|
| KDE Plasma | System Settings, Colors, Accent (including "from wallpaper") | XDG settings portal, `org.freedesktop.appearance` `accent-color` | Portal `SettingChanged` |
| GNOME 47 and later | Settings, Appearance, Accent color | Same portal key | Same signal |
| Windows | Settings, Personalization, Colors, Accent color | DWM colorization (`DwmGetColorizationColor`) | Only when light or dark mode changes, so the app adds its own (below) |
| macOS | System Settings, Appearance, Accent color | `NSColor.controlAccentColor` | `NSSystemColorsDidChangeNotification` |

- **Windows:** `src/accent.rs` reads `UISettings.GetColorValue(UIColorType::Accent)` at startup and on every `ColorValuesChanged`, and sets `Colors.system-accent` on each window. It uses the same tint as Slint. Standard widgets (switches, combo boxes, selected buttons) still take Slint's color, so after a change they catch up at the next light or dark switch or restart. The lighter and darker accent shades (`AccentLight1` to `AccentLight3`, `AccentDark1` to `AccentDark3`) aren't used.
- **macOS:** the separate Highlight color (`selectedTextBackgroundColor`) isn't used.
- **Plasma:** the portal reports the color scheme's selection background, which Breeze Dark makes a little darker than the raw `AccentColor` in `kdeglobals`. The hue is the same, and the tint only uses hue and chroma.
- **No accent reported** (an older desktop, no portal, or a failed read): the app keeps Fluent's own blue, as before.

## The tint keeps contrast

Slint doesn't use the accent as is. It takes the accent's hue and chroma in Oklch and keeps the lightness of Fluent's default accent for the theme (`#005FB8` light, `#60CDFF` dark). The highlight is then always about as light or dark as before, so it keeps its contrast with the window and with the text on primary buttons. A yellow accent becomes a dark gold on a light theme, for example. Grays (macOS Graphite, white, black) give a neutral gray.

`tests/accent.rs` checks 18 desktop accents on both themes: the highlight against the window background (at least 3:1), primary-button text on it (at least 4.5:1), and the hue staying within 25 degrees of the accent. Very bright accents such as Windows gold can't be shown at Fluent's dark-theme lightness, so their hue moves a little when clipped.

## Hearing-safety cues

The warning for a volume outside the markers mustn't look like the normal level:

- **Color:** amber, unless the accent's hue is within 40 degrees of amber and red is further from it (yellow and gold accents). Then it's red. Orange and red accents keep amber. The test checks that the warning is always at least 20 degrees of hue away from the accent and at least 3:1 against the background.
- **Shape:** the slider handle turns square and outlined, the ruler's value line gets thicker, and the dB reading gets a ⚠. None of these depend on color.
- **Ceiling marker:** outlined, so it stays distinct from the gray floor marker even with a gray accent.

The status dot (green, amber, red), the danger color and the tray icon don't follow the accent.

## Snapshots

`cargo run -p topcontrol --example snapshot -- <out-dir>` also writes `main-accent-purple-light.png`, `main-accent-green-dark.png` and `main-accent-yellow-light.png`, each with the volume above the ceiling so the warning shows next to the accent.
