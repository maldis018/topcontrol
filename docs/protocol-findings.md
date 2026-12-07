# On-device protocol findings (M3)

Verified on a TOPPING E50 II, firmware V1.69, 2026-12-05.

## Volume scale

The web app's mapping is correct: raw 0..=100 is 0 to -50 dB in 0.5 dB steps, then 1 dB steps to -99 dB at raw 149. Checked by stepping the volume with the IR remote and reading the panel: raw 25 showed -12.5 dB, and every click from raw 1 to 7 tracked the formula. The earlier note of "-0.5 dB at raw 3" was a stale reading. The second slope is confirmed too: raw 113 showed -63.0 dB on the panel.

## Unsolicited pushes

Every remote volume step pushes a `0x7102` frame (type 0x20, total 1, cur 1) with the new raw value. Holding a remote volume button can jump several steps per push. Every `0x710C` read is followed by fresh `0x7134` system status, `0x7135` screen state and `0x7132` serial pushes. A new handshake from any client re-sends the connect-time pushes, including the three `0x1106` PEQ presets.

## Write acknowledgement

A write (tested: `0x7103` mute = 1, then = 0) is echoed once as a type 0x20 frame with the same command and data and a valid CRC. There is no 0x21 frame. The echo looks exactly like an unsolicited push, so writes are confirmed by waiting for the matching echo and then re-reading `0x710C` and checking the field.

## Writes (M4)

Every writable setting was written and confirmed by echo plus readback on the device: mute, input, output, PCM and DSD filter, brightness, balance (including negative values), polarity, preamp/DAC mode, output level, auto-off, dim timeout and volume. In DAC mode the volume write is refused by topctl, as the web app does.

Any volume write unmutes the device, like a volume step from the remote. No other write changes mute. topctl's 6 dB volume-jump guard therefore applies whether or not the device is muted.

## CRC

The device always sends a correct CRC-16/MODBUS over frame bytes 2..11, big-endian in bytes 11..12. It does not check CRCs it receives: a zero CRC, a correct CRC and a wrong one (0xBEEF on a `0x710C` read) are all accepted. topctl sends zero by default, like the web app.

## Heartbeat timeout

With no `0x7136` heartbeat after the handshake, the device still answered `0x710C` reads at 3 s and 5 s and stopped answering by 10 s. Reads do not keep the session alive. The 1 s heartbeat leaves a wide margin.

## Filter names (from the TOPPING Home bundle, 2026-12-06)

Raw filter values are zero-based: raw `n` is filter F-(n+1). Evidence, all in the TOPPING Home web app (`web/.next/server/chunks/ssr/_b163c452._.js`; the same code is in `static/chunks/89cb53a070b12200.js`):

- The dropdowns are built as ``[1,2,3,4,5,6].map((b,c)=>({value:c,label:a(`e50iiPcmFilterF${b}`)}))`` and `[1,2].map(...)` for DSD: entry value 0 has the F-1 label.
- The snapshot parser copies offsets 92 (`pcmFilter`) and 96 (`dsdFilter`) unchanged, and the 0x710D push handler accepts 0 to 5 as `{pcmFilter:b}`. Brightness, by contrast, is shown as `screenBrightness+1`, so the app does add 1 where the display differs from the raw value.
- The demo defaults use `pcmFilter:2`, and the Chinese strings mark F-3 as the default, which fits raw 2 = F-3.

Names (English strings `e50iiPcmFilterF1..F6`, `e50iiDsdFilterF1..F2`; tables in `topctl_proto::command`):

| Raw | PCM (0x710D) | DSD (0x711A) |
|---|---|---|
| 0 | F-1: Sharp Roll-Off | F-1: 37kHz |
| 1 | F-2: Slow Roll-Off | F-2: 65kHz |
| 2 | F-3: SD Sharp Roll-Off | |
| 3 | F-4: SD Slow Roll-Off | |
| 4 | F-5: Super Slow Roll-Off | |
| 5 | F-6: LD Short Delay | |

At high output level the web app disables the DSD dropdown with "High output level is fixed to DSD F-1; switch to Low to choose a filter" (`homeE50iiDsdFilterHighOutputLocked`) and doesn't send DSD filter writes. topcontrol does the same; topctl still sends them. The web app lists all six PCM filters without checking the 0x712A mask; topcontrol lists the masked ones (on this unit both masks offer every filter: 63 and 3). Not cross-checked against the DAC's own display.

## Not tested

`0x7110` (DisableController) arrives with data 1 on some connects. Its meaning is unknown and it stays on the deny list for reads and writes.

## Remote-equivalent commands (from the web bundle)

Source: the E50 II driver in Topping's web app (`2zmgxe1nan3sd.js`). Power and PEQ preset have since been tested on the device; display and scenes have not.

### Power and standby

Tested on the device 2026-12-05: `topctl power off`, 5 s, `topctl power on`. Both writes were echoed and read back, and the settings afterwards matched the starting snapshot exactly.


- `0x7101` write, data 1 = on, 0 = standby. The web app sends it like any other setting and waits for the usual type 0x20 echo.
- The web app has no special standby path for the E50 II: the session, heartbeat and settings reads carry on while `powered` is 0, and waking is the same write with 1.
- Observed 2026-12-05 (read-only watch, remote power button, about 29 s in standby): the HID channel stays fully up in standby. Every 2 s settings read got all 49 frames, and heartbeats kept being answered.
- Entering standby pushes `0x7101`=0 then `0x7103` mute=1. Waking pushes `0x7104` input, `0x7101`=1, `0x7103` mute=0, then `0x710F` sample rate (briefly 96 kHz, settling back to 48 kHz within about 90 ms while the input relocks). The settings snapshot shows `muted` true for the whole standby period. Not yet checked: whether a DAC that was muted before standby comes back muted.
- Auto power-off (`0x711D`) puts the DAC into the same standby state, so standby can be observed without any write: watch while the DAC times out or while the remote's power button is pressed.

### PEQ preset

Tested on the device 2026-12-05 (off to EQ1 and back, twice): works as below.


- Selected with legacy command `0x110E` (switchMcuConfig), type 0x20 write, total 1, cur 1. Data is the preset index 0..2 (EQ1 to EQ3), or -1 (`0xFFFFFFFF`) for off.
- The device echoes `0x110E` with the new value (type 0x20, like every other write), then pushes `0x1204`: 0xC1 with EQ1 on, 0xC0 when off (bit 0 = enabled).
- Read the current preset from the settings snapshot's `peq` word (offset 112): 0 = off, 1..=3 = EQ1 to EQ3. The snapshot's `eq_enabled` word (offset 52) read 0 even with EQ1 active, so it is not a reliable indicator. The handshake-time `0x1204`/`0x1206` pushes arrive late enough to be mistaken for a reply, so never treat them as confirmation.
- `check_outgoing` allows `0x110E` only as a write with data -1..=2; every other legacy write is still refused.
- The snapshot's `eq_config_index` word (offset 56) is the last preset selected (0..=2 for EQ1 to EQ3) and keeps that value when PEQ is switched off. Seen 2026-12-06: it read 1 with PEQ off; EQ1 then off left it at 0, and EQ2 then off put it back to 1. A test that switches PEQ should end by selecting the original slot before switching off, so the snapshot matches.
- Checked against the front panel with a webcam (2026-12-05): with snapshot `peq` = 1 the panel lights EQ1 alone, and with `peq` = 0 no EQ label is lit. So the `peq` word is what the panel shows, and topctl reads it.
- Seen once, cause unknown: after a full test run ending in power off and on, the panel lit EQ1, EQ2 and EQ3 together while snapshot `peq` was 0, `0x1204` read 0xC1 (enabled) and snapshot `eq_enabled` read 1. Four off/EQ1 switches left `0x1204` at 0xC1. A later switch cleared it (0xC0, no labels lit), and a separate power cycle did not bring it back. The web app derives its PEQ display from `eq_enabled` and `0x1204`/`0x1206`, not from the `peq` word, so the two sources can disagree; this state is where they did.

### Display

- Resident display is a plain setting: `0x711C`, 0 = volume, 1 = sample rate.
- There is no dedicated screen-off command. The web app only turns the screen off by running a power/SEL button action (`0x7126` or `0x7127`, on the deny list) when that action is set to `display_off`. `0x7135` only reports screen state. The dim timeout (`0x711B`) is the only direct control.
- Action codes for `0x7120`, `0x7121`, `0x7124` and `0x7125`, by index: input, brightness, filter, output, peq, scene_c1, scene_c2, scene, display_mode, polarity, adat_channel, display_off, mute, play_pause, previous, next, none (16). Current values on this unit: button single press 0 (input), button double press 16 (none), remote C1 5 (scene C1), remote C2 6 (scene C2). `0x7120` and `0x7121` are the single- and double-press actions of the front panel's only control, a capacitive power/SEL button (single press selecting the input matches the SEL label). The E50 II has no volume knob.

### Scenes

- Recall is `0x7111` / `0x7112` with data 1; save is `0x712E` / `0x712F`. All four stay on the deny list.
- The web app never reads scene contents from the device. Its scene list is a local default, so the device does not appear to expose what a scene holds.
- A saved scene covers input, UAC mode, Bluetooth mode, aptX, ADAT, output, decode mode, output level, volume, balance, polarity, filters, PEQ and display settings. On recall the web app expects the DAC may drop off USB and re-enumerate (it watches for a disconnect for 5 s and allows 45 s to reconnect), since a scene can change UAC mode.
- Conclusion: device scenes cannot be checked before recall. App-side scenes, applied one setting at a time through the normal guards, are the safe equivalent.

## USB audio volume vs panel volume (tested 2026-12-05, Linux)

- The USB Audio interface exposes a Feature Unit volume, ALSA control `E50 II` (0..127, -127 to 0 dB in 1 dB steps, plus a mute switch). PipeWire's sink reports `HARDWARE DECIBEL_VOLUME`.
- Moving the PipeWire sink volume (35% to 30% to 20% and back) changed neither the ALSA control nor the panel volume. On this setup the OS slider is software volume only.
- Setting the ALSA control directly (127 to 117 to 100 and back) changed neither the panel volume (`0x7102` stayed at -7.5 dB, no push) nor anything in the settings snapshot. The USB volume is a separate attenuator, presumably in the USB receiver and applied only to the USB input. Not yet checked by ear.
- So the OS cannot drive the panel volume natively: the firmware does not map the USB volume control onto it.
