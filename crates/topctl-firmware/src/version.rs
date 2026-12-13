//! Firmware version numbers.
//!
//! The DAC reports its version as BCD (`0x0169` is V1.69, both as USB
//! `bcdDevice` and in the HID settings snapshot); Topping's API uses the
//! text form `"1.69"`. Comparison is numeric per dotted part, like the web
//! app's, so `1.7` sorts before `1.69` exactly as Topping orders them.

use std::cmp::Ordering;
use std::fmt;
use std::str::FromStr;

use serde::{Serialize, Serializer};

/// A dotted firmware version such as `1.69`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Version(Vec<u32>);

impl Version {
    /// From a BCD value as the DAC reports it: `0x0169` is `1.69`.
    pub fn from_bcd(bcd: u32) -> Self {
        Self(vec![bcd_digits(bcd >> 8), bcd_digits(bcd & 0xFF)])
    }

    /// The parts, e.g. `[1, 69]`.
    pub fn parts(&self) -> &[u32] {
        &self.0
    }
}

/// Two BCD nibbles as a number: `0x69` is 69.
fn bcd_digits(v: u32) -> u32 {
    ((v >> 4) & 0xF) * 10 + (v & 0xF)
}

impl FromStr for Version {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let t = s.trim().trim_start_matches(['v', 'V']);
        let parts = t
            .split('.')
            .map(|p| p.parse::<u32>())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| format!("{s:?} is not a firmware version like 1.69"))?;
        if parts.is_empty() || parts.len() > 4 {
            return Err(format!("{s:?} is not a firmware version like 1.69"));
        }
        Ok(Self(parts))
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        let n = self.0.len().max(other.0.len());
        for i in 0..n {
            let a = self.0.get(i).copied().unwrap_or(0);
            let b = other.0.get(i).copied().unwrap_or(0);
            match a.cmp(&b) {
                Ordering::Equal => {}
                o => return o,
            }
        }
        Ordering::Equal
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, p) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(".")?;
            }
            // Minor parts are two digits, as on the DAC's screen (1.05).
            if i > 0 && self.0.len() == 2 {
                write!(f, "{p:02}")?;
            } else {
                write!(f, "{p}")?;
            }
        }
        Ok(())
    }
}

impl Serialize for Version {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        s.parse().unwrap()
    }

    #[test]
    fn bcd_round_trip() {
        assert_eq!(Version::from_bcd(0x0169), v("1.69"));
        assert_eq!(Version::from_bcd(0x0146).to_string(), "1.46");
        assert_eq!(Version::from_bcd(0x0102).to_string(), "1.02");
    }

    #[test]
    fn ordering_is_numeric() {
        assert!(v("1.69") > v("1.66"));
        assert!(v("1.70") > v("1.69"));
        assert!(v("2.0") > v("1.99"));
        assert_eq!(v("1.69"), v("V1.69"));
        assert_eq!(v("1.5").cmp(&v("1.05")), Ordering::Equal);
    }

    #[test]
    fn rejects_junk() {
        assert!("".parse::<Version>().is_err());
        assert!("1.x".parse::<Version>().is_err());
        assert!("1.2.3.4.5".parse::<Version>().is_err());
    }
}
