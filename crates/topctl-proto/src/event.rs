//! Typed interpretation of complete messages from the device.

use serde::Serialize;

use crate::command::id;
use crate::reassembly::Message;
use crate::settings::Settings;
use crate::types::{
    Balance, BluetoothMode, DecodeMode, Input, Output, OutputLevel, Polarity, RemoteLr, RemoteMute,
    ResidentDisplay, SampleRate, ScreenState, SystemStatus, UacMode, version_label,
};
use crate::volume::Volume;

/// One setting that changed (front panel, remote, or the echo of a write).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "field", content = "value", rename_all = "snake_case")]
pub enum Change {
    Power(bool),
    Volume(Volume),
    Mute(bool),
    Input(Input),
    Output(Output),
    AptxAdaptive(bool),
    RemoteEnabled(bool),
    UacMode(UacMode),
    ScreenBrightness(i32),
    PcmFilter(i32),
    DecodeMode(DecodeMode),
    SampleRate(SampleRate),
    BluetoothMode(BluetoothMode),
    AdatRate(i32),
    AdatChannel(i32),
    OutputLevel(OutputLevel),
    DsdFilter(i32),
    Balance(Balance),
    Polarity(Polarity),
    DimScreenTimeout(i32),
    ResidentDisplay(ResidentDisplay),
    RemoteLr(RemoteLr),
    RemoteMute(RemoteMute),
    AutoPowerTimeout(i32),
    RemoteC1Action(i32),
    RemoteC2Action(i32),
    KeyAction(i32),
    KeyDoubleAction(i32),
    BluetoothConnected(bool),
}

/// Something the device reported.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    Settings {
        settings: Box<Settings>,
    },
    Changed {
        #[serde(flatten)]
        change: Change,
    },
    Serial {
        serial: String,
    },
    Version {
        which: &'static str,
        value: u32,
        label: String,
    },
    SystemStatus {
        status: SystemStatus,
    },
    ScreenState {
        state: ScreenState,
    },
    Heartbeat,
    /// Anything not interpreted above.
    Other {
        cmd: u16,
        name: Option<&'static str>,
        words: Vec<u32>,
    },
}

/// ASCII packed four bytes per word, little-endian, NUL terminated.
pub fn words_to_ascii(words: &[u32]) -> String {
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

fn change(cmd: u16, v: i32) -> Option<Change> {
    use id::*;
    let b = || match v {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    };
    Some(match cmd {
        POWER_ON => Change::Power(b()?),
        VOLUME => Change::Volume(Volume::from_raw(i64::from(v)).ok()?),
        MUTE => Change::Mute(b()?),
        INPUT_TYPE => Change::Input(Input::from_raw(v)),
        OUTPUT_TYPE => Change::Output(Output::from_raw(v)),
        BLUETOOTH_APTX => Change::AptxAdaptive(b()?),
        REMOTE => Change::RemoteEnabled(b()?),
        UAC_MODE => Change::UacMode(UacMode::from_raw(v)),
        SCREEN_BRIGHTNESS => Change::ScreenBrightness(v),
        PCM_FILTER => Change::PcmFilter(v),
        LINE_MODE => Change::DecodeMode(DecodeMode::from_raw(v)),
        GET_SAMPLING => Change::SampleRate(SampleRate(v)),
        BLUETOOTH_MODE => Change::BluetoothMode(BluetoothMode::from_raw(v)),
        ADAT_SAMPLING => Change::AdatRate(v),
        ADAT_CHANNEL => Change::AdatChannel(v),
        DAC_VOLTAGE => Change::OutputLevel(OutputLevel::from_raw(v)),
        DSD_FILTER => Change::DsdFilter(v),
        BALANCE => Change::Balance(Balance(v)),
        POLARITY => Change::Polarity(Polarity::from_raw(v)),
        DIM_SCREEN_TIMEOUT => Change::DimScreenTimeout(v),
        RESIDENT_DISPLAY => Change::ResidentDisplay(ResidentDisplay::from_raw(v)),
        REMOTE_LR => Change::RemoteLr(RemoteLr::from_raw(v)),
        REMOTE_MUTE => Change::RemoteMute(RemoteMute::from_raw(v)),
        AUTO_POWER_TIMEOUT => Change::AutoPowerTimeout(v),
        REMOTE_C1_ACTION => Change::RemoteC1Action(v),
        REMOTE_C2_ACTION => Change::RemoteC2Action(v),
        KEY_ACTION => Change::KeyAction(v),
        KEY_DOUBLE_ACTION => Change::KeyDoubleAction(v),
        BLUETOOTH_STATE => Change::BluetoothConnected(b()?),
        _ => return None,
    })
}

impl Event {
    pub fn from_message(m: &Message) -> Event {
        let other = || Event::Other {
            cmd: m.cmd,
            name: crate::command::name(m.cmd),
            words: m.words.clone(),
        };
        if m.cmd == id::GET_SETTINGS {
            return match Settings::from_words(&m.words) {
                Ok(s) => Event::Settings {
                    settings: Box::new(s),
                },
                Err(_) => other(),
            };
        }
        if m.cmd == id::USB_SERIAL || m.cmd == id::LEGACY_USB_SERIAL {
            return Event::Serial {
                serial: words_to_ascii(&m.words),
            };
        }
        let Some(word) = m.single() else {
            return other();
        };
        let v = word as i32;
        let version = |which| Event::Version {
            which,
            value: word,
            label: version_label(word),
        };
        match m.cmd {
            id::HEARTBEAT => Event::Heartbeat,
            id::HARDWARE_VERSION => version("hardware"),
            id::SOFTWARE_VERSION => version("mcu"),
            id::SYSTEM_STATUS => Event::SystemStatus {
                status: SystemStatus::from_raw(v),
            },
            id::SCREEN_STATE => Event::ScreenState {
                state: ScreenState::from_raw(v),
            },
            cmd => match change(cmd, v) {
                Some(change) => Event::Changed { change },
                None => other(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::FrameKind;

    fn msg(cmd: u16, words: Vec<u32>) -> Message {
        Message {
            cmd,
            kind: FrameKind::WriteNack,
            words,
        }
    }

    #[test]
    fn serial_ascii() {
        let words = [0x54534554u32, 0x3030302d, 0];
        assert_eq!(words_to_ascii(&words), "TEST-000");
    }

    #[test]
    fn typed_changes() {
        assert_eq!(
            Event::from_message(&msg(id::VOLUME, vec![6])),
            Event::Changed {
                change: Change::Volume(Volume::from_raw(6).unwrap())
            }
        );
        assert_eq!(
            Event::from_message(&msg(id::BALANCE, vec![(-15i32) as u32])),
            Event::Changed {
                change: Change::Balance(Balance(-15))
            }
        );
        assert!(matches!(
            Event::from_message(&msg(id::MUTE, vec![7])),
            Event::Other { .. }
        ));
        assert_eq!(
            Event::from_message(&msg(id::HEARTBEAT, vec![1])),
            Event::Heartbeat
        );
    }

    #[test]
    fn json_shape() {
        let e = Event::from_message(&msg(id::INPUT_TYPE, vec![1]));
        assert_eq!(
            serde_json::to_string(&e).unwrap(),
            r#"{"event":"changed","field":"input","value":"optical"}"#
        );
    }
}
