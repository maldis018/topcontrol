//! Topping's firmware catalog entries, as returned by
//! `/api/public/device-firmwares/check` and `/options`.

use serde::{Deserialize, Serialize};

use crate::image::Md5Hex;
use crate::version::Version;

/// Topping's device code for the E50 II.
pub const DEVICE_CODE: &str = "e50ii";
/// Official images are named like `E50II_FW1.69.bin`.
pub const FILE_PREFIX: &str = "E50II_FW";

/// One firmware release. Unknown fields are ignored; missing optional
/// ones are `None`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    pub id: u64,
    pub firmware_name: String,
    pub device_code: String,
    #[serde(default)]
    pub target_device_type_codes: Vec<String>,
    pub version_name: String,
    #[serde(default)]
    pub release_channel: Option<String>,
    pub file_url: String,
    pub file_size: u64,
    pub file_md5: String,
    /// Release notes in Chinese (always present on Topping's side).
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub description_en: Option<String>,
    #[serde(default)]
    pub create_time: Option<String>,
    /// Topping's flag for an update that resets the DAC's settings.
    #[serde(default)]
    pub will_factory_reset: Option<bool>,
}

/// Why a catalog entry is not usable for this DAC.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReleaseError {
    #[error("release is for device {0:?}, not {DEVICE_CODE}")]
    WrongDevice(String),
    #[error("release does not list {DEVICE_CODE} as a target ({0:?})")]
    NotTargeted(Vec<String>),
    #[error("release file {0:?} is not named like an E50 II image")]
    FileName(String),
    #[error("release version {0:?} is not a version number")]
    Version(String),
    #[error("release MD5 {0:?} is not 32 hex digits")]
    Md5(String),
    #[error("release is on the {0:?} channel, not OFFICIAL")]
    Channel(String),
}

impl Release {
    /// Check that the entry is an official E50 II image and return its
    /// parsed version and MD5.
    pub fn validate(&self) -> Result<(Version, Md5Hex), ReleaseError> {
        if self.device_code != DEVICE_CODE {
            return Err(ReleaseError::WrongDevice(self.device_code.clone()));
        }
        if !self.target_device_type_codes.is_empty()
            && !self
                .target_device_type_codes
                .iter()
                .any(|c| c == DEVICE_CODE)
        {
            return Err(ReleaseError::NotTargeted(
                self.target_device_type_codes.clone(),
            ));
        }
        if !self.firmware_name.starts_with(FILE_PREFIX) || !self.firmware_name.ends_with(".bin") {
            return Err(ReleaseError::FileName(self.firmware_name.clone()));
        }
        if let Some(ch) = &self.release_channel
            && ch != "OFFICIAL"
        {
            return Err(ReleaseError::Channel(ch.clone()));
        }
        let version = self
            .version_name
            .parse::<Version>()
            .map_err(|_| ReleaseError::Version(self.version_name.clone()))?;
        let md5 = Md5Hex::parse(&self.file_md5)
            .ok_or_else(|| ReleaseError::Md5(self.file_md5.clone()))?;
        Ok((version, md5))
    }

    /// English release notes, falling back to the Chinese ones.
    pub fn notes(&self) -> Option<&str> {
        self.description_en
            .as_deref()
            .or(self.description.as_deref())
            .filter(|s| !s.trim().is_empty())
    }

    /// The release date (`2026-10-09`), if given.
    pub fn date(&self) -> Option<&str> {
        self.create_time.as_deref().and_then(|t| t.get(..10))
    }
}

/// The newest valid release in a list, if any.
pub fn latest(releases: &[Release]) -> Option<(&Release, Version)> {
    releases
        .iter()
        .filter_map(|r| r.validate().ok().map(|(v, _)| (r, v)))
        .max_by(|a, b| a.1.cmp(&b.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn fixture() -> Vec<Release> {
        let raw = include_str!("../tests/fixtures/options-e50ii.json");
        let v: serde_json::Value = serde_json::from_str(raw).unwrap();
        serde_json::from_value(v["data"].clone()).unwrap()
    }

    #[test]
    fn parses_the_live_catalog() {
        let all = fixture();
        assert_eq!(all.len(), 5);
        let (r, v) = latest(&all).unwrap();
        assert_eq!(v.to_string(), "1.73");
        assert_eq!(r.date(), Some("2026-12-10"));
        assert!(r.notes().unwrap().contains("VU level"));
        assert_eq!(r.will_factory_reset, Some(false));
        for r in &all {
            let (v, md5) = r.validate().unwrap();
            assert_eq!(
                crate::image::known_version(&md5),
                Some(v.to_string().as_str())
            );
        }
    }

    #[test]
    fn rejects_other_devices() {
        let mut r = fixture().remove(0);
        r.device_code = "dx5ii".into();
        assert!(matches!(r.validate(), Err(ReleaseError::WrongDevice(_))));
        let mut r = fixture().remove(0);
        r.target_device_type_codes = vec!["dx5ii".into()];
        assert!(matches!(r.validate(), Err(ReleaseError::NotTargeted(_))));
        let mut r = fixture().remove(0);
        r.firmware_name = "DX5II_FW1.0.bin".into();
        assert!(matches!(r.validate(), Err(ReleaseError::FileName(_))));
        let mut r = fixture().remove(0);
        r.release_channel = Some("BETA".into());
        assert!(matches!(r.validate(), Err(ReleaseError::Channel(_))));
    }
}
