//! Synthetic frames for tests: what an E50 II on firmware V1.69 sends when
//! a client connects, built from known field values rather than captured
//! from a device. The serial number is made up.
//!
//! The values follow the layout in [`crate::settings`] and the frame format
//! in [`crate::frame`]; the decoder tests in `tests/golden.rs` and the
//! session tests in `topctl-device` use them.

use crate::command::id;
use crate::frame::{FRAME_LEN, Frame, FrameKind};
use crate::settings::SETTINGS_FRAMES;

/// A made-up USB serial in the E50 II's format (7 groups of 5).
pub const SERIAL: &str = "TEST0-00000-AAAAA-BBBBB-CCCCC-DDDDD-EEEEE";

/// Words in a serial message (0x7132): 48 bytes, NUL padded.
pub const SERIAL_WORDS: usize = 12;

/// Words in one PEQ preset push (0x1106).
pub const PEQ_PRESET_WORDS: usize = 78;

/// Word indexes into the settings snapshot (byte offset / 4).
pub mod word {
    pub const POWERED: usize = 0;
    pub const DEVICE_NAME: usize = 1;
    pub const VOLUME: usize = 9;
    pub const MUTED: usize = 10;
    pub const INPUT: usize = 11;
    pub const OUTPUT: usize = 12;
    pub const SCREEN_BRIGHTNESS: usize = 20;
    pub const PCM_FILTER: usize = 23;
    pub const DECODE_MODE: usize = 25;
    pub const AUTO_POWER_TIMEOUT: usize = 26;
    pub const SAMPLE_RATE: usize = 27;
    pub const XMOS_VERSION: usize = 30;
    pub const MCU_VERSION: usize = 31;
    pub const BLUETOOTH_VERSION: usize = 32;
    pub const BALANCE: usize = 33;
    pub const KEY_DOUBLE_ACTION: usize = 40;
    pub const REMOTE_C1_ACTION: usize = 41;
    pub const REMOTE_C2_ACTION: usize = 42;
    pub const MASKS: usize = 43;
}

/// Pack ASCII into little-endian words, NUL padded to `n` words.
pub fn ascii_words(s: &str, n: usize) -> Vec<u32> {
    let mut bytes = s.as_bytes().to_vec();
    bytes.resize(n * 4, 0);
    let (words, _) = bytes.as_chunks::<4>();
    words.iter().map(|c| u32::from_le_bytes(*c)).collect()
}

/// A powered-on E50 II at 0 dB, unmuted, on USB at 48 kHz, both outputs,
/// preamp mode, auto power-off after 1 minute, PCM filter F-3, brightness
/// level 2, firmware V1.69 (XMOS 1.69/1.69, Bluetooth 1.02).
pub fn settings_words() -> [u32; SETTINGS_FRAMES] {
    let mut w = [0u32; SETTINGS_FRAMES];
    w[word::POWERED] = 1;
    for (i, v) in ascii_words("E50 II", 8).into_iter().enumerate() {
        w[word::DEVICE_NAME + i] = v;
    }
    w[word::VOLUME] = 0;
    w[word::MUTED] = 0;
    w[word::INPUT] = 0; // USB
    w[word::OUTPUT] = 2; // both
    w[word::SCREEN_BRIGHTNESS] = 1;
    w[word::PCM_FILTER] = 2;
    w[word::DECODE_MODE] = 0; // preamp
    w[word::AUTO_POWER_TIMEOUT] = 1;
    w[word::SAMPLE_RATE] = 2; // 48 kHz
    w[word::XMOS_VERSION] = 0x0169_0169;
    w[word::MCU_VERSION] = 0x169;
    w[word::BLUETOOTH_VERSION] = 0x102;
    w[word::BALANCE] = 0;
    w[word::KEY_DOUBLE_ACTION] = 16;
    w[word::REMOTE_C1_ACTION] = 5;
    w[word::REMOTE_C2_ACTION] = 6;
    // Option masks: input, brightness, PCM filter, DSD filter, PEQ, output.
    for (i, m) in [15, 7, 63, 3, 15, 7].into_iter().enumerate() {
        w[word::MASKS + i] = m;
    }
    w
}

/// One message as the device sends it: a single frame (`total` 1, `cur` 1)
/// for one word, otherwise one frame per word counting `cur` from 0. CRCs
/// are filled in.
pub fn message(kind: FrameKind, cmd: u16, words: &[u32]) -> Vec<[u8; FRAME_LEN]> {
    let total = u8::try_from(words.len()).expect("at most 255 frames");
    if total == 1 {
        return vec![
            Frame {
                kind,
                total: 1,
                cur: 1,
                cmd,
                data: words[0],
            }
            .encode(true),
        ];
    }
    words
        .iter()
        .enumerate()
        .map(|(i, &data)| {
            Frame {
                kind,
                total,
                cur: u8::try_from(i).expect("fits"),
                cmd,
                data,
            }
            .encode(true)
        })
        .collect()
}

/// A push from the device (frame type 0x20), one word.
pub fn push(cmd: u16, data: u32) -> [u8; FRAME_LEN] {
    message(FrameKind::WriteNack, cmd, &[data])[0]
}

/// The serial message for [`SERIAL`].
pub fn serial_frames() -> Vec<[u8; FRAME_LEN]> {
    message(
        FrameKind::WriteNack,
        id::USB_SERIAL,
        &ascii_words(SERIAL, SERIAL_WORDS),
    )
}

/// The settings snapshot reply for `words`.
pub fn settings_frames(words: &[u32; SETTINGS_FRAMES]) -> Vec<[u8; FRAME_LEN]> {
    message(FrameKind::WriteNack, id::GET_SETTINGS, words)
}

/// What a client sees after the handshake: version and status pushes, the
/// serial twice, three PEQ presets, a settings snapshot and a heartbeat,
/// with idle (all-zero) reports in between as on the wire.
pub fn connect_sequence(settings: &[u32; SETTINGS_FRAMES]) -> Vec<[u8; FRAME_LEN]> {
    let idle = [0u8; FRAME_LEN];
    let mut out = vec![idle; 4];
    out.push(push(id::CONNECT_STATE, 1));
    out.push(push(id::HARDWARE_VERSION, 0x130));
    out.push(push(id::SOFTWARE_VERSION, 0x169));
    out.push(idle);
    out.extend(serial_frames());
    out.push(push(id::MCU_EQ_ENABLE_STATE, 0xc0));
    out.push(push(id::MCU_EQ_CURRENT_CONFIG, 0));
    for preset in 0..3u32 {
        let mut words = vec![0u32; PEQ_PRESET_WORDS];
        words[0] = preset;
        out.extend(message(FrameKind::WriteNack, id::PEQ_PRESETS, &words));
        out.push(idle);
    }
    out.extend(serial_frames());
    out.push(push(id::HEARTBEAT, 1));
    out.extend(settings_frames(settings));
    out.push(push(id::SYSTEM_STATUS, 0));
    out.push(push(id::SCREEN_STATE, 0));
    out.push(push(id::HEARTBEAT, 1));
    out.extend([idle; 4]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::words_to_ascii;

    #[test]
    fn ascii_round_trip() {
        let w = ascii_words(SERIAL, SERIAL_WORDS);
        assert_eq!(w.len(), SERIAL_WORDS);
        assert_eq!(words_to_ascii(&w), SERIAL);
    }

    #[test]
    fn frames_decode() {
        for b in connect_sequence(&settings_words()) {
            Frame::decode(&b).expect("valid frame");
        }
    }
}
