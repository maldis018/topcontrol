//! The 16-byte Topping HID frame.
//!
//! ```text
//! offset: 0  1  2     3      4    5     6     7  8  9  10   11    12    13 14 15
//!         22 33 type  total  cur  cmdHi cmdLo d3 d2 d1 d0   crcHi crcLo 66 77 00
//! ```
//!
//! On hidraw the device sends exactly these 16 bytes (no report ID). Writes
//! are 17 bytes: report ID 0 followed by the 16-byte frame.

use serde::Serialize;

use crate::crc::crc16_modbus;

/// Length of one frame as read from hidraw.
pub const FRAME_LEN: usize = 16;
/// Length of one hidraw write: report ID 0 plus a frame.
pub const WRITE_LEN: usize = FRAME_LEN + 1;

const MAGIC_HEAD: [u8; 2] = [0x22, 0x33];
const MAGIC_TAIL: [u8; 2] = [0x66, 0x77];

/// Frame type byte (offset 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FrameKind {
    ReadNack,
    ReadAck,
    WriteNack,
    WriteAck,
    Other(u8),
}

impl FrameKind {
    pub fn from_u8(b: u8) -> Self {
        match b {
            0x10 => Self::ReadNack,
            0x11 => Self::ReadAck,
            0x20 => Self::WriteNack,
            0x21 => Self::WriteAck,
            other => Self::Other(other),
        }
    }

    pub fn to_u8(self) -> u8 {
        match self {
            Self::ReadNack => 0x10,
            Self::ReadAck => 0x11,
            Self::WriteNack => 0x20,
            Self::WriteAck => 0x21,
            Self::Other(b) => b,
        }
    }
}

impl Serialize for FrameKind {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u8(self.to_u8())
    }
}

/// A decoded frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct Frame {
    pub kind: FrameKind,
    /// Number of frames in the message (1 for single-frame messages).
    pub total: u8,
    /// Index of this frame. Multi-frame messages count from 0; single
    /// frames use 1 (the device) or 0.
    pub cur: u8,
    pub cmd: u16,
    /// Big-endian data word.
    pub data: u32,
}

/// Why a non-idle report could not be decoded.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DecodeError {
    #[error("report too short: {0} bytes")]
    TooShort(usize),
    #[error("missing 22 33 ... 66 77 frame markers")]
    BadMagic,
    #[error("CRC mismatch: frame says {stored:#06x}, computed {computed:#06x}")]
    Crc { stored: u16, computed: u16 },
}

impl Frame {
    /// Data word as a signed value (balance and other signed fields).
    pub fn data_i32(&self) -> i32 {
        self.data as i32
    }

    /// Encode to the 16-byte wire form. With `crc` false the CRC bytes are
    /// zero, which is what the web app sends and what the device accepts.
    pub fn encode(&self, crc: bool) -> [u8; FRAME_LEN] {
        let mut b = [0u8; FRAME_LEN];
        b[0..2].copy_from_slice(&MAGIC_HEAD);
        b[2] = self.kind.to_u8();
        b[3] = self.total;
        b[4] = self.cur;
        b[5..7].copy_from_slice(&self.cmd.to_be_bytes());
        b[7..11].copy_from_slice(&self.data.to_be_bytes());
        if crc {
            let c = crc16_modbus(&b[2..11]);
            b[11..13].copy_from_slice(&c.to_be_bytes());
        }
        b[13..15].copy_from_slice(&MAGIC_TAIL);
        b
    }

    /// Decode one report. Returns `Ok(None)` for the all-zero idle reports
    /// the device streams continuously. A zero CRC is accepted (the web app
    /// sends those); a non-zero CRC must match.
    pub fn decode(bytes: &[u8]) -> Result<Option<Frame>, DecodeError> {
        if is_idle(bytes) {
            return Ok(None);
        }
        if bytes.len() < 15 {
            return Err(DecodeError::TooShort(bytes.len()));
        }
        if bytes[0..2] != MAGIC_HEAD || bytes[13..15] != MAGIC_TAIL {
            return Err(DecodeError::BadMagic);
        }
        let stored = u16::from_be_bytes([bytes[11], bytes[12]]);
        if stored != 0 {
            let computed = crc16_modbus(&bytes[2..11]);
            if computed != stored {
                return Err(DecodeError::Crc { stored, computed });
            }
        }
        Ok(Some(Frame {
            kind: FrameKind::from_u8(bytes[2]),
            total: bytes[3],
            cur: bytes[4],
            cmd: u16::from_be_bytes([bytes[5], bytes[6]]),
            data: u32::from_be_bytes([bytes[7], bytes[8], bytes[9], bytes[10]]),
        }))
    }
}

/// True for an idle report (all zero bytes). Cheap: checks the first byte
/// before scanning, since every real frame starts with 0x22.
pub fn is_idle(bytes: &[u8]) -> bool {
    bytes.first().is_none_or(|&b| b == 0) && bytes.iter().all(|&b| b == 0)
}

/// Lower-case hex, no separators, for logs and captures.
pub fn to_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

/// Parse a hex string (as written by `e50probe.sh` captures).
pub fn from_hex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn kind_strategy() -> impl Strategy<Value = FrameKind> {
        any::<u8>().prop_map(FrameKind::from_u8)
    }

    proptest! {
        #[test]
        fn round_trip(kind in kind_strategy(), total: u8, cur: u8, cmd: u16, data: u32, crc: bool) {
            let f = Frame { kind, total, cur, cmd, data };
            let bytes = f.encode(crc);
            prop_assert_eq!(Frame::decode(&bytes).unwrap(), Some(f));
        }

        #[test]
        fn corrupted_crc_rejected(cmd: u16, data: u32, flip in 0usize..9, bit in 0u8..8) {
            let f = Frame { kind: FrameKind::WriteNack, total: 1, cur: 1, cmd, data };
            let mut bytes = f.encode(true);
            // A frame whose CRC happens to be zero goes out with no check
            // (zero means "no CRC" on the wire), so nothing can catch a flip
            // in it: see zero_crc_frame_carries_no_check.
            prop_assume!(bytes[11..13] != [0, 0]);
            bytes[2 + flip] ^= 1 << bit;
            // Flipping a covered byte must not decode silently to a frame
            // carrying a different value.
            prop_assert!(Frame::decode(&bytes).is_err());
        }
    }

    /// About one frame in 65536 has a CRC of zero, which the wire format
    /// reads as "no CRC" (what the web app sends). Such a frame can't be
    /// checked, so a corrupted copy decodes: a limit of the protocol, not a
    /// decoder bug. Found by corrupted_crc_rejected on CI.
    #[test]
    fn zero_crc_frame_carries_no_check() {
        let f = Frame {
            kind: FrameKind::WriteNack,
            total: 1,
            cur: 1,
            cmd: 21170,
            data: 528_269_213,
        };
        let mut bytes = f.encode(true);
        assert_eq!(bytes[11..13], [0, 0], "this frame's CRC is zero");
        bytes[2] ^= 1;
        assert!(Frame::decode(&bytes).unwrap().is_some());
    }

    #[test]
    fn idle_is_none() {
        assert_eq!(Frame::decode(&[0u8; 16]), Ok(None));
    }

    #[test]
    fn decodes_device_frame() {
        let raw = from_hex("2233200c0071324d4d595950dd667700").unwrap();
        let f = Frame::decode(&raw).unwrap().unwrap();
        assert_eq!(f.kind, FrameKind::WriteNack);
        assert_eq!((f.total, f.cur, f.cmd), (12, 0, 0x7132));
        assert_eq!(f.data.to_be_bytes(), *b"MMYY");
    }

    #[test]
    fn encode_matches_probe_tx() {
        // From e50probe settings-v169.tx (CRC left zero), minus report ID.
        let f = Frame {
            kind: FrameKind::ReadNack,
            total: 1,
            cur: 1,
            cmd: 0x710c,
            data: 0,
        };
        assert_eq!(to_hex(&f.encode(false)), "2233100101710c000000000000667700");
    }

    #[test]
    fn bad_magic() {
        let mut raw = Frame {
            kind: FrameKind::ReadNack,
            total: 1,
            cur: 1,
            cmd: 1,
            data: 1,
        }
        .encode(false);
        raw[13] = 0;
        assert_eq!(Frame::decode(&raw), Err(DecodeError::BadMagic));
        assert_eq!(Frame::decode(&[0x22, 0x33]), Err(DecodeError::TooShort(2)));
    }
}
