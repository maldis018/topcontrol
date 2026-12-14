//! Volume virtual keys from the WH_KEYBOARD_LL hook, and the E50 II's
//! endpoint identity. Pure; ffi_keys.rs and ffi_audio.rs call these.

use crate::ctl::{Decoded, Key, Press};

pub const VK_VOLUME_MUTE: u32 = 0xAD;
pub const VK_VOLUME_DOWN: u32 = 0xAE;
pub const VK_VOLUME_UP: u32 = 0xAF;

/// USB IDs as Windows writes them in device instance paths.
const E50_IDS: &str = "VID_152A&PID_8750";

/// A low-level hook sees each auto-repeat as another key-down without a
/// repeat flag, so this tracks which volume keys are held.
#[derive(Debug, Default)]
pub struct Decoder {
    down: [bool; 3],
}

impl Decoder {
    pub const fn new() -> Self {
        Self { down: [false; 3] }
    }

    pub fn decode(&mut self, vk: u32, key_down: bool) -> Decoded {
        let (key, i) = match vk {
            VK_VOLUME_UP => (Key::Up, 0),
            VK_VOLUME_DOWN => (Key::Down, 1),
            VK_VOLUME_MUTE => (Key::Mute, 2),
            _ => return Decoded::Other,
        };
        if !key_down {
            self.down[i] = false;
            return Decoded::Release;
        }
        let press = if std::mem::replace(&mut self.down[i], true) {
            Press::Repeated
        } else {
            Press::Pressed
        };
        Decoded::Press(key, press)
    }

    /// Forget held keys (when the keys are given back mid-press).
    pub fn reset(&mut self) {
        self.down = [false; 3];
    }
}

/// Whether an endpoint property string names the E50 II's USB device.
pub fn is_e50_endpoint(prop: &str) -> bool {
    prop.to_ascii_uppercase().contains(E50_IDS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_down_presses_then_repeats_until_up() {
        let mut d = Decoder::new();
        assert_eq!(
            d.decode(VK_VOLUME_UP, true),
            Decoded::Press(Key::Up, Press::Pressed)
        );
        assert_eq!(
            d.decode(VK_VOLUME_UP, true),
            Decoded::Press(Key::Up, Press::Repeated)
        );
        assert_eq!(d.decode(VK_VOLUME_UP, false), Decoded::Release);
        assert_eq!(
            d.decode(VK_VOLUME_UP, true),
            Decoded::Press(Key::Up, Press::Pressed)
        );
    }

    #[test]
    fn keys_are_tracked_separately() {
        let mut d = Decoder::new();
        assert_eq!(
            d.decode(VK_VOLUME_DOWN, true),
            Decoded::Press(Key::Down, Press::Pressed)
        );
        assert_eq!(
            d.decode(VK_VOLUME_MUTE, true),
            Decoded::Press(Key::Mute, Press::Pressed)
        );
        assert_eq!(
            d.decode(VK_VOLUME_DOWN, true),
            Decoded::Press(Key::Down, Press::Repeated)
        );
    }

    #[test]
    fn other_keys_pass_through_and_reset_clears() {
        let mut d = Decoder::new();
        assert_eq!(d.decode(0x41, true), Decoded::Other); // 'A'
        assert_eq!(d.decode(0xB3, true), Decoded::Other); // VK_MEDIA_PLAY_PAUSE
        d.decode(VK_VOLUME_UP, true);
        d.reset();
        assert_eq!(
            d.decode(VK_VOLUME_UP, true),
            Decoded::Press(Key::Up, Press::Pressed)
        );
    }

    #[test]
    fn e50_matches_its_usb_ids() {
        assert!(is_e50_endpoint(
            r"{1}.USB\VID_152A&PID_8750&MI_00\7&1A2B3C4D&0&0000"
        ));
        assert!(is_e50_endpoint(r"usb\vid_152a&pid_8750"));
        assert!(!is_e50_endpoint(r"{1}.HDAUDIO\FUNC_01&VEN_10EC"));
        assert!(!is_e50_endpoint(r"USB\VID_152A&PID_8751"));
    }
}
