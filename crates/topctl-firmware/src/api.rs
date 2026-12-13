//! Topping's public firmware API, as used by the TOPPING Home web app.
//!
//! Read-only GETs, no login, no cookies. Requests carry only the device
//! code (`e50ii`) and the current version; never a serial number or any
//! other detail of the user. The web app also POSTs an "upgrade receipt"
//! after flashing; this client never does.

use std::time::Duration;

use serde::Deserialize;
use thiserror::Error;

use crate::catalog::{DEVICE_CODE, Release, ReleaseError};
use crate::image::{Image, ImageError, MAX_IMAGE_BYTES, Md5Hex};
use crate::version::Version;

/// The web app's API root (its `/api/public` proxy).
pub const DEFAULT_BASE: &str = "https://home.toppingaudio.com/api/public";
/// Overrides [`DEFAULT_BASE`], for testing against a local server.
pub const BASE_ENV: &str = "TOPCTL_FIRMWARE_API";

#[derive(Debug, Error)]
pub enum ApiError {
    #[error("HTTP request to {url} failed: {source}")]
    Http {
        url: String,
        #[source]
        source: Box<ureq::Error>,
    },
    #[error("{url} answered HTTP {status}")]
    Status { url: String, status: u16 },
    #[error("unexpected answer from {url}: {detail}")]
    Format { url: String, detail: String },
    #[error("refusing to download from {0}: not an https URL on toppingaudio.com")]
    UntrustedUrl(String),
    #[error("catalog entry is not usable: {0}")]
    Release(#[from] ReleaseError),
    #[error("downloaded {got} bytes but the catalog says {want}")]
    Size { got: u64, want: u64 },
    #[error("downloaded file has MD5 {got}, the catalog says {want}")]
    Md5 { got: Md5Hex, want: Md5Hex },
    #[error("downloaded file is not a valid E50 II image: {0}")]
    Image(#[from] ImageError),
}

/// The JSON envelope around every answer.
#[derive(Debug, Deserialize)]
struct Envelope {
    #[serde(default)]
    success: bool,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    data: serde_json::Value,
}

pub struct Client {
    base: String,
    agent: ureq::Agent,
}

impl Client {
    /// A client for [`DEFAULT_BASE`] (or `$TOPCTL_FIRMWARE_API`). `user_agent`
    /// should be a generic product token such as `topctl/0.1.0`.
    pub fn new(user_agent: &str) -> Self {
        let base = std::env::var(BASE_ENV).unwrap_or_else(|_| DEFAULT_BASE.to_owned());
        Self::with_base(&base, user_agent)
    }

    pub fn with_base(base: &str, user_agent: &str) -> Self {
        let agent = ureq::Agent::config_builder()
            .user_agent(user_agent)
            .timeout_global(Some(Duration::from_secs(60)))
            .http_status_as_error(false)
            .build()
            .into();
        Self {
            base: base.trim_end_matches('/').to_owned(),
            agent,
        }
    }

    fn get_envelope(&self, path: &str) -> Result<Envelope, ApiError> {
        let url = format!("{}{path}", self.base);
        let mut resp = self.agent.get(&url).call().map_err(|e| ApiError::Http {
            url: url.clone(),
            source: Box::new(e),
        })?;
        let status = resp.status().as_u16();
        let body = resp
            .body_mut()
            .read_to_string()
            .map_err(|e| ApiError::Http {
                url: url.clone(),
                source: Box::new(e),
            })?;
        let env: Envelope = serde_json::from_str(&body).map_err(|e| {
            if status >= 400 {
                ApiError::Status {
                    url: url.clone(),
                    status,
                }
            } else {
                ApiError::Format {
                    url: url.clone(),
                    detail: e.to_string(),
                }
            }
        })?;
        // A 404 with NO_UPDATE_AVAILABLE is an answer, not a failure.
        if status >= 400 && env.code.as_deref() != Some("NO_UPDATE_AVAILABLE") {
            return Err(ApiError::Status { url, status });
        }
        Ok(env)
    }

    /// Ask whether a newer release than `current` exists, the way the web
    /// app does. `Ok(None)` means Topping reports no update.
    pub fn check(&self, current: &Version) -> Result<Option<Release>, ApiError> {
        let path = format!(
            "/device-firmwares/check?deviceCode={DEVICE_CODE}&currentVersion={}",
            query_value(&current.to_string())
        );
        let env = self.get_envelope(&path)?;
        if env.code.as_deref() == Some("NO_UPDATE_AVAILABLE") || env.data.is_null() {
            return Ok(None);
        }
        if !env.success {
            return Err(ApiError::Format {
                url: format!("{}{path}", self.base),
                detail: format!("success=false, code {:?}", env.code),
            });
        }
        serde_json::from_value(env.data)
            .map(Some)
            .map_err(|e| ApiError::Format {
                url: format!("{}{path}", self.base),
                detail: e.to_string(),
            })
    }

    /// Every release Topping offers for the E50 II.
    pub fn releases(&self) -> Result<Vec<Release>, ApiError> {
        let path = format!("/device-firmwares/options?deviceCode={DEVICE_CODE}");
        let env = self.get_envelope(&path)?;
        serde_json::from_value(env.data).map_err(|e| ApiError::Format {
            url: format!("{}{path}", self.base),
            detail: e.to_string(),
        })
    }

    /// Download a release and verify size, MD5 and image structure.
    pub fn download(&self, release: &Release) -> Result<Image, ApiError> {
        let (_, want_md5) = release.validate()?;
        if !trusted_download_url(&release.file_url) {
            return Err(ApiError::UntrustedUrl(release.file_url.clone()));
        }
        if release.file_size > MAX_IMAGE_BYTES as u64 {
            return Err(ApiError::Image(ImageError::Size(
                release.file_size as usize,
            )));
        }
        let url = &release.file_url;
        let mut resp = self.agent.get(url).call().map_err(|e| ApiError::Http {
            url: url.clone(),
            source: Box::new(e),
        })?;
        let status = resp.status().as_u16();
        if status != 200 {
            return Err(ApiError::Status {
                url: url.clone(),
                status,
            });
        }
        let bytes = resp
            .body_mut()
            .with_config()
            .limit(MAX_IMAGE_BYTES as u64 + 1)
            .read_to_vec()
            .map_err(|e| ApiError::Http {
                url: url.clone(),
                source: Box::new(e),
            })?;
        verify_download(release, &want_md5, bytes)
    }
}

/// Check downloaded bytes against the catalog entry.
pub(crate) fn verify_download(
    release: &Release,
    want_md5: &Md5Hex,
    bytes: Vec<u8>,
) -> Result<Image, ApiError> {
    if bytes.len() as u64 != release.file_size {
        return Err(ApiError::Size {
            got: bytes.len() as u64,
            want: release.file_size,
        });
    }
    let got = Md5Hex::of(&bytes);
    if &got != want_md5 {
        return Err(ApiError::Md5 {
            got,
            want: want_md5.clone(),
        });
    }
    Ok(Image::parse(bytes)?)
}

/// `https://<host>.toppingaudio.com/...` with no credentials or port.
pub fn trusted_download_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host.contains(['@', ':']) {
        return false;
    }
    host == "toppingaudio.com" || host.ends_with(".toppingaudio.com")
}

/// Percent-encode a query value (versions are plain, but be safe).
fn query_value(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_urls() {
        assert!(trusted_download_url(
            "https://home-download.toppingaudio.com/topping-control/prod/device-firmware/final/x/E50II_FW1.69.bin"
        ));
        assert!(!trusted_download_url(
            "http://home-download.toppingaudio.com/a"
        ));
        assert!(!trusted_download_url(
            "https://toppingaudio.com.evil.example/a"
        ));
        assert!(!trusted_download_url(
            "https://user@home.toppingaudio.com/a"
        ));
        assert!(!trusted_download_url(
            "https://home.toppingaudio.com:8443/a"
        ));
        assert!(!trusted_download_url("https://eviltoppingaudio.com/a"));
    }

    #[test]
    fn envelope_no_update() {
        let raw = include_str!("../tests/fixtures/check-no-update.json");
        let env: Envelope = serde_json::from_str(raw).unwrap();
        assert_eq!(env.code.as_deref(), Some("NO_UPDATE_AVAILABLE"));
        assert!(env.data.is_null());
    }

    #[test]
    fn envelope_update_offered() {
        let raw = include_str!("../tests/fixtures/check-update-1.73.json");
        let env: Envelope = serde_json::from_str(raw).unwrap();
        let r: Release = serde_json::from_value(env.data).unwrap();
        let (v, md5) = r.validate().unwrap();
        assert_eq!(v.to_string(), "1.73");
        assert_eq!(crate::image::known_version(&md5), Some("1.73"));
        assert!(trusted_download_url(&r.file_url));
    }

    #[test]
    fn verify_checks_size_and_md5() {
        let bytes = crate::image::tests::synthetic(0x3000, 0x1200);
        let md5 = Md5Hex::of(&bytes);
        let mut r: Release = {
            let raw = include_str!("../tests/fixtures/options-e50ii.json");
            let v: serde_json::Value = serde_json::from_str(raw).unwrap();
            serde_json::from_value(v["data"][0].clone()).unwrap()
        };
        r.file_size = bytes.len() as u64;
        assert!(verify_download(&r, &md5, bytes.clone()).is_ok());
        let other = Md5Hex::of(b"x");
        assert!(matches!(
            verify_download(&r, &other, bytes.clone()),
            Err(ApiError::Md5 { .. })
        ));
        r.file_size += 1;
        assert!(matches!(
            verify_download(&r, &md5, bytes),
            Err(ApiError::Size { .. })
        ));
    }

    #[test]
    fn query_encoding() {
        assert_eq!(query_value("1.69"), "1.69");
        assert_eq!(query_value("1 69&x"), "1%2069%26x");
    }
}
