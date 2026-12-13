//! E50 II firmware images (`E50II_FW*.bin`).
//!
//! The file is two XMOS xcore.ai tile images back to back, each starting
//! with the magic `88 5f e5 30` on a 256-byte boundary and carrying the
//! same header constants. The payload is encrypted and signed by Topping, so
//! nothing here can tell a genuine image from a crafted one: these checks
//! catch the wrong file (truncated, another product's layout, not firmware
//! at all), and the MD5 against Topping's catalog is what ties a file to
//! an official E50 II release. The bytes are sent to the DAC unchanged.

use std::fmt;

use md5::{Digest, Md5};
use serde::Serialize;
use thiserror::Error;

/// Tile image magic, little-endian 0x30e55f88.
pub const TILE_MAGIC: [u8; 4] = [0x88, 0x5f, 0xe5, 0x30];
/// Tile images start on this boundary.
pub const TILE_ALIGN: usize = 0x100;
/// The web app's upper limit for an image.
pub const MAX_IMAGE_BYTES: usize = 4_194_240;
/// Smallest plausible image (two headers plus segment descriptors).
pub const MIN_IMAGE_BYTES: usize = 2 * TILE_ALIGN;

/// Header words at 0x2c..0x40 of every tile in all known builds.
const HEADER_CONSTANTS: [(usize, u32); 5] = [
    (0x2c, 0x1c),
    (0x30, 0x0a),
    (0x34, 0xa0f0_c080),
    (0x38, 0x0f),
    (0x3c, 0x1027),
];

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ImageError {
    #[error("image is {0} bytes; an E50 II image is {MIN_IMAGE_BYTES} to {MAX_IMAGE_BYTES} bytes")]
    Size(usize),
    #[error("image length {0} is not a multiple of 256 bytes")]
    Alignment(usize),
    #[error("not an E50 II image: no xcore tile header at offset 0")]
    NoHeader,
    #[error("not an E50 II image: expected 2 xcore tile images, found {0}")]
    TileCount(usize),
    #[error("not an E50 II image: tile at {offset:#x} has unexpected header word at {at:#x}")]
    Header { offset: usize, at: usize },
}

/// A lowercase hex MD5 digest.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct Md5Hex(String);

impl Md5Hex {
    pub fn of(bytes: &[u8]) -> Self {
        let d = Md5::digest(bytes);
        Self(d.iter().map(|b| format!("{b:02x}")).collect())
    }

    /// Parse 32 hex digits (any case).
    pub fn parse(s: &str) -> Option<Self> {
        let t = s.trim();
        (t.len() == 32 && t.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| Self(t.to_ascii_lowercase()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Md5Hex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A firmware file that passed the structural checks. The only way to get
/// bytes to the DFU download is through one of these.
#[derive(Clone)]
pub struct Image {
    bytes: Vec<u8>,
    md5: Md5Hex,
    tiles: Vec<usize>,
}

impl fmt::Debug for Image {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Image")
            .field("len", &self.bytes.len())
            .field("md5", &self.md5)
            .field("tiles", &self.tiles)
            .finish()
    }
}

impl Image {
    pub fn parse(bytes: Vec<u8>) -> Result<Self, ImageError> {
        let len = bytes.len();
        if !(MIN_IMAGE_BYTES..=MAX_IMAGE_BYTES).contains(&len) {
            return Err(ImageError::Size(len));
        }
        if !len.is_multiple_of(TILE_ALIGN) {
            return Err(ImageError::Alignment(len));
        }
        if bytes[..4] != TILE_MAGIC {
            return Err(ImageError::NoHeader);
        }
        let tiles: Vec<usize> = (0..len)
            .step_by(TILE_ALIGN)
            .filter(|&o| bytes[o..o + 4] == TILE_MAGIC && header_ok(&bytes, o).is_ok())
            .collect();
        if tiles.len() != 2 {
            // Report a header mismatch at offset 0 more precisely.
            header_ok(&bytes, 0)?;
            return Err(ImageError::TileCount(tiles.len()));
        }
        let md5 = Md5Hex::of(&bytes);
        Ok(Self { bytes, md5, tiles })
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    pub fn md5(&self) -> &Md5Hex {
        &self.md5
    }

    /// Offsets of the two tile images.
    pub fn tiles(&self) -> &[usize] {
        &self.tiles
    }
}

fn header_ok(bytes: &[u8], offset: usize) -> Result<(), ImageError> {
    for (at, want) in HEADER_CONSTANTS {
        let p = offset + at;
        let got = bytes
            .get(p..p + 4)
            .map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]));
        if got != Some(want) {
            return Err(ImageError::Header { offset, at });
        }
    }
    Ok(())
}

/// Official E50 II images known to this build, by MD5, from Topping's
/// catalog (`/device-firmwares/options?deviceCode=e50ii`, 2026-12-13).
/// Used to recognize a `--file` image when the catalog cannot be reached.
pub const KNOWN_IMAGES: &[(&str, &str)] = &[
    ("d39ea935db265e99e3fab1c07d98a5d4", "1.73"),
    ("8b85c001b8a0e95aa4b9a8ae5e1ee9e5", "1.69"),
    ("a5fd101d742e5d8fcdc013e94c6f6b31", "1.66"),
    ("c0078fa76e2611a7b6707fdfa1cc039b", "1.60"),
    ("d4336bc0400d2ffb14dd01b171fe497f", "1.56"),
];

/// The version of a known official image, by MD5.
pub fn known_version(md5: &Md5Hex) -> Option<&'static str> {
    KNOWN_IMAGES
        .iter()
        .find(|(m, _)| *m == md5.as_str())
        .map(|(_, v)| *v)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A synthetic image with the real layout: two tiles with valid
    /// headers, filler elsewhere.
    pub(crate) fn synthetic(len: usize, tile1: usize) -> Vec<u8> {
        let mut b: Vec<u8> = (0..len).map(|i| (i * 7 + 3) as u8).collect();
        for o in [0, tile1] {
            b[o..o + 4].copy_from_slice(&TILE_MAGIC);
            for (at, v) in HEADER_CONSTANTS {
                b[o + at..o + at + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        b
    }

    #[test]
    fn accepts_two_tiles() {
        let img = Image::parse(synthetic(0x3000, 0x1200)).unwrap();
        assert_eq!(img.tiles(), &[0, 0x1200]);
        assert_eq!(img.len(), 0x3000);
    }

    #[test]
    fn rejects_wrong_files() {
        assert_eq!(Image::parse(vec![0; 10]).err(), Some(ImageError::Size(10)));
        assert_eq!(
            Image::parse(vec![0; 0x300 + 1]).err(),
            Some(ImageError::Alignment(0x301))
        );
        assert_eq!(
            Image::parse(vec![0; 0x300]).err(),
            Some(ImageError::NoHeader)
        );
        // One tile only.
        let mut one = synthetic(0x3000, 0x1200);
        one[0x1200] = 0;
        assert_eq!(Image::parse(one).err(), Some(ImageError::TileCount(1)));
        // Bad header constant in tile 0.
        let mut bad = synthetic(0x3000, 0x1200);
        bad[0x3c] = 0;
        assert_eq!(
            Image::parse(bad).err(),
            Some(ImageError::Header {
                offset: 0,
                at: 0x3c
            })
        );
        assert!(Image::parse(vec![0; MAX_IMAGE_BYTES + 256]).is_err());
    }

    #[test]
    fn md5_hex() {
        assert_eq!(Md5Hex::of(b"").as_str(), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(
            Md5Hex::parse("8B85C001B8A0E95AA4B9A8AE5E1EE9E5").map(|m| m.0),
            Some("8b85c001b8a0e95aa4b9a8ae5e1ee9e5".into())
        );
        assert!(Md5Hex::parse("xyz").is_none());
        let m = Md5Hex::parse("8b85c001b8a0e95aa4b9a8ae5e1ee9e5").unwrap();
        assert_eq!(known_version(&m), Some("1.69"));
    }

    /// The real images, when the reverse-engineering repo is checked out
    /// next to this one. Skipped otherwise.
    #[test]
    fn real_images_if_present() {
        let Some(home) = std::env::var_os("HOME") else {
            return;
        };
        let dir = std::env::var_os("TOPCTL_FIRMWARE_IMAGES").map_or_else(
            || std::path::Path::new(&home).join("dev/re-topping-e50-ii-firmware/fw"),
            std::path::PathBuf::from,
        );
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "bin") {
                let img = Image::parse(std::fs::read(&p).unwrap()).unwrap();
                assert!(known_version(img.md5()).is_some(), "{}", p.display());
                assert_eq!(img.tiles()[0], 0);
            }
        }
    }
}
