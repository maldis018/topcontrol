//! Volume: raw 0..=149 on the wire, shown in dB on the panel.
//!
//! The mapping is the one in Topping's web app: 0.5 dB steps down to
//! -50 dB (raw 100), then 1 dB steps to -99 dB (raw 149). Confirmed on the
//! panel for both slopes (raw 25 shows -12.5 dB, raw 113 shows -63.0 dB); see
//! docs/protocol-findings.md. Keep every raw/dB conversion in this file.

use std::fmt;

use serde::Serialize;

/// Raw volume step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Volume(u8);

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum VolumeError {
    #[error("raw volume {0} out of range 0..=149")]
    RawOutOfRange(i64),
    #[error("volume {0} dB out of range (0 to -99 dB)")]
    DbOutOfRange(f64),
}

impl Volume {
    pub const MAX_RAW: u8 = 149;
    /// Loudest setting.
    pub const ZERO_DB: Volume = Volume(0);

    pub fn from_raw(raw: i64) -> Result<Self, VolumeError> {
        u8::try_from(raw)
            .ok()
            .filter(|&r| r <= Self::MAX_RAW)
            .map(Volume)
            .ok_or(VolumeError::RawOutOfRange(raw))
    }

    pub fn raw(self) -> u8 {
        self.0
    }

    /// Attenuation in dB (0 or negative).
    pub fn db(self) -> f64 {
        let r = f64::from(self.0);
        if self.0 <= 100 { -r / 2.0 } else { -(r - 50.0) }
    }

    /// Nearest raw step for a dB value in 0..=-99.
    pub fn from_db(db: f64) -> Result<Self, VolumeError> {
        if !db.is_finite() || db > 0.0 || db < -99.0 {
            return Err(VolumeError::DbOutOfRange(db));
        }
        let raw = if db >= -50.0 {
            (-2.0 * db).round()
        } else {
            (-db + 50.0).round()
        };
        Ok(Volume(raw.clamp(0.0, f64::from(Self::MAX_RAW)) as u8))
    }
}

impl fmt::Display for Volume {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:.1} dB", self.db())
    }
}

impl Serialize for Volume {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut st = s.serialize_struct("Volume", 2)?;
        st.serialize_field("raw", &self.0)?;
        st.serialize_field("db", &self.db())?;
        st.end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_app_formula() {
        assert_eq!(Volume(0).db(), 0.0);
        assert_eq!(Volume(3).db(), -1.5);
        assert_eq!(Volume(100).db(), -50.0);
        assert_eq!(Volume(101).db(), -51.0);
        assert_eq!(Volume(113).db(), -63.0); // panel reading
        assert_eq!(Volume(149).db(), -99.0);
    }

    #[test]
    fn inverse() {
        for raw in 0..=Volume::MAX_RAW {
            let v = Volume(raw);
            assert_eq!(Volume::from_db(v.db()).unwrap(), v, "raw {raw}");
        }
        assert_eq!(Volume::from_db(-0.3).unwrap(), Volume(1));
        assert!(Volume::from_db(0.5).is_err());
        assert!(Volume::from_db(-99.5).is_err());
        assert!(Volume::from_db(f64::NAN).is_err());
        assert!(Volume::from_raw(150).is_err());
        assert!(Volume::from_raw(-1).is_err());
    }
}
