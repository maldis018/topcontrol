//! NX_SYSDEFINED media-key events and the E50 II's CoreAudio identity.
//! Pure; ffi_keys.rs and ffi_audio.rs call these.

use crate::ctl::{Decoded, Key, Press};

/// NSEventSubtype for special (media) keys inside NX_SYSDEFINED.
pub const SUBTYPE_AUX_CONTROL: i16 = 8;
const NX_KEYTYPE_SOUND_UP: u32 = 0;
const NX_KEYTYPE_SOUND_DOWN: u32 = 1;
const NX_KEYTYPE_MUTE: u32 = 7;

/// `kAudioDevicePropertyModelUID` of an E50 II, probed 2026-12-14:
/// `E50 II:152A:8750` (product, then USB vendor and product IDs).
const E50_MODEL_UID_IDS: &str = ":152A:8750";

/// `data1`: key code in bits 16..32, key state in 8..16 (0x0A down, 0x0B
/// up), repeat flag in bit 0.
pub fn decode(subtype: i16, data1: isize) -> Decoded {
    if subtype != SUBTYPE_AUX_CONTROL {
        return Decoded::Other;
    }
    let d = data1 as u32;
    let key = match d >> 16 {
        NX_KEYTYPE_SOUND_UP => Key::Up,
        NX_KEYTYPE_SOUND_DOWN => Key::Down,
        NX_KEYTYPE_MUTE => Key::Mute,
        _ => return Decoded::Other,
    };
    match (d >> 8) & 0xFF {
        0x0A => Decoded::Press(
            key,
            if d & 1 == 1 {
                Press::Repeated
            } else {
                Press::Pressed
            },
        ),
        _ => Decoded::Release,
    }
}

pub fn is_e50(model_uid: &str) -> bool {
    model_uid.to_ascii_uppercase().ends_with(E50_MODEL_UID_IDS)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d1(code: u32, state: u32, repeat: bool) -> isize {
        ((code << 16) | (state << 8) | u32::from(repeat)) as isize
    }

    #[test]
    fn volume_keys_decode() {
        assert_eq!(
            decode(8, d1(0, 0x0A, false)),
            Decoded::Press(Key::Up, Press::Pressed)
        );
        assert_eq!(
            decode(8, d1(1, 0x0A, true)),
            Decoded::Press(Key::Down, Press::Repeated)
        );
        assert_eq!(
            decode(8, d1(7, 0x0A, false)),
            Decoded::Press(Key::Mute, Press::Pressed)
        );
        assert_eq!(decode(8, d1(0, 0x0B, false)), Decoded::Release);
    }

    #[test]
    fn other_keys_and_subtypes_pass_through() {
        // NX_KEYTYPE_PLAY (16) and brightness (2) are not ours.
        assert_eq!(decode(8, d1(16, 0x0A, false)), Decoded::Other);
        assert_eq!(decode(8, d1(2, 0x0A, false)), Decoded::Other);
        assert_eq!(decode(7, d1(0, 0x0A, false)), Decoded::Other);
    }

    #[test]
    fn e50_matches_its_model_uid() {
        assert!(is_e50("E50 II:152A:8750"));
        assert!(is_e50("e50 ii:152a:8750"));
        assert!(!is_e50("BuiltInSpeakerDevice"));
        assert!(!is_e50("D90:152A:8751"));
    }
}
