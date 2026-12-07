//! Verify a minisign 2.0 SLH-DSA signature (`<file>.minisig2`).
//!
//! The format, from jedisct1/minisign 2.0.0 (`src/minisign.c` and
//! `src/minisign.h`):
//!
//! - Public key: base64 of `SL`, an 8-byte key ID, then the 32-byte
//!   SLH-DSA-SHA2-128s public key.
//! - Signature file: exactly three lines.
//!   1. `untrusted comment: ...` (not covered by the signature, ignored)
//!   2. base64 of `SL`, the signer's 8-byte key ID, then the 7856-byte
//!      signature
//!   3. `trusted comment: <comment>`
//!
//!   Unlike the Ed25519 format there is no separate "global signature" line.
//! - Signed message: the SHA-256 of the file (32 bytes) followed by the
//!   trusted comment's bytes, verified as pure FIPS 205 SLH-DSA with the
//!   context string `minisign`. So the one signature covers both the file
//!   and the trusted comment.
//!
//! Everything here is length-checked before it is decoded or sliced, so
//! malformed input is an error, never a panic.

use anyhow::{Result, anyhow, bail};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use sha2::{Digest, Sha256};
use slh_dsa::{Sha2_128s, Signature, VerifyingKey};

/// The algorithm tag minisign 2.0 puts in front of SLH-DSA keys and
/// signatures (Ed25519 ones start with `Ed`).
const ALG: &[u8; 2] = b"SL";
const KEY_ID_LEN: usize = 8;
/// SLH-DSA-SHA2-128s sizes (FIPS 205, table 2).
const PUBLIC_KEY_LEN: usize = 32;
const SIGNATURE_LEN: usize = 7856;
/// FIPS 205 context string minisign signs with.
const CONTEXT: &[u8] = b"minisign";
/// Largest `.minisig2` accepted, checked before downloading and again
/// before parsing. A real one is about 10.6 KB, nearly all of it the
/// base64 signature line; this leaves room for long comments.
pub(super) const MAX_FILE_BYTES: u64 = 16 * 1024;

/// Decode the base64 `text` that must be exactly `SL`, a key ID and
/// `body_len` bytes; return the key ID and the body.
fn decode_tagged(text: &str, body_len: usize, what: &str) -> Result<([u8; KEY_ID_LEN], Vec<u8>)> {
    let raw_len = ALG.len() + KEY_ID_LEN + body_len;
    // Padded base64 of n bytes is exactly 4 * ceil(n / 3) characters, so a
    // wrong length is refused before any decoding.
    if text.len() != raw_len.div_ceil(3) * 4 {
        bail!("{what} has the wrong length");
    }
    let raw = STANDARD
        .decode(text)
        .map_err(|_| anyhow!("{what} is not valid base64"))?;
    if raw.len() != raw_len {
        bail!("{what} has the wrong length");
    }
    if raw[..ALG.len()] != ALG[..] {
        bail!("{what} is not an SLH-DSA (minisign 2.0) one");
    }
    let mut key_id = [0u8; KEY_ID_LEN];
    key_id.copy_from_slice(&raw[ALG.len()..ALG.len() + KEY_ID_LEN]);
    Ok((key_id, raw[ALG.len() + KEY_ID_LEN..].to_vec()))
}

/// Check that `minisig2` is a valid SLH-DSA signature over `data` from
/// `public_key` (the base64 line of a `minisign2.pub`), and that its
/// trusted comment is exactly `comment`.
pub(super) fn verify(data: &[u8], minisig2: &str, public_key: &str, comment: &str) -> Result<()> {
    if minisig2.len() as u64 > MAX_FILE_BYTES {
        bail!("SLH-DSA signature file is too large");
    }
    let mut lines = minisig2.lines();
    let (Some(untrusted), Some(sig_line), Some(trusted), None) =
        (lines.next(), lines.next(), lines.next(), lines.next())
    else {
        bail!("SLH-DSA signature file must have exactly three lines");
    };
    if !untrusted.starts_with("untrusted comment: ") {
        bail!("SLH-DSA signature file has no untrusted comment line");
    }
    let signed_comment = trusted
        .strip_prefix("trusted comment: ")
        .ok_or_else(|| anyhow!("SLH-DSA signature file has no trusted comment line"))?;

    let (key_id, pk) = decode_tagged(public_key.trim(), PUBLIC_KEY_LEN, "built-in SLH-DSA key")?;
    let (sig_key_id, sig) = decode_tagged(sig_line.trim(), SIGNATURE_LEN, "SLH-DSA signature")?;
    // A signature from another key can't verify anyway; this gives a clear
    // error and skips the (slow) verification.
    if sig_key_id != key_id {
        bail!("SLH-DSA signature is from another key");
    }
    let vk = VerifyingKey::<Sha2_128s>::try_from(pk.as_slice())
        .map_err(|_| anyhow!("built-in SLH-DSA key is invalid"))?;
    let sig = Signature::<Sha2_128s>::try_from(sig.as_slice())
        .map_err(|_| anyhow!("SLH-DSA signature is malformed"))?;

    let mut message = Vec::with_capacity(32 + signed_comment.len());
    message.extend_from_slice(&Sha256::digest(data));
    message.extend_from_slice(signed_comment.as_bytes());
    vk.try_verify_with_context(&message, CONTEXT, &sig)
        .map_err(|_| anyhow!("bad SLH-DSA signature"))?;

    // The comment is authentic now; it must also name this release.
    if signed_comment != comment {
        bail!("SLH-DSA signature is for {signed_comment:?}, not {comment:?}");
    }
    Ok(())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    // A throwaway key made with `minisign -G -W` (minisign 2.0.0) only for
    // this test; its secret key was deleted. The vector is a signature over
    // `test-vector` with `-t "v0.0.1 topcontrol-linux-x86_64"`.
    pub(in crate::update) const DATA: &[u8] = include_bytes!("testdata/test-vector");
    pub(in crate::update) const SIG: &str = include_str!("testdata/test-vector.minisig2");
    pub(in crate::update) const COMMENT: &str = "v0.0.1 topcontrol-linux-x86_64";
    const PUB_FILE: &str = include_str!("testdata/test-slh-dsa.pub");

    pub(in crate::update) fn key() -> &'static str {
        PUB_FILE.lines().nth(1).expect("public key line")
    }

    /// The signature line, re-encoded after `f` edits its raw bytes.
    fn with_raw_sig(f: impl FnOnce(&mut Vec<u8>)) -> String {
        let lines: Vec<&str> = SIG.lines().collect();
        let mut raw = STANDARD.decode(lines[1]).unwrap();
        f(&mut raw);
        format!("{}\n{}\n{}\n", lines[0], STANDARD.encode(&raw), lines[2])
    }

    #[test]
    fn valid_signature() {
        verify(DATA, SIG, key(), COMMENT).unwrap();
        // CRLF line endings are fine too.
        verify(DATA, &SIG.replace('\n', "\r\n"), key(), COMMENT).unwrap();
    }

    #[test]
    fn tampered_file() {
        let mut data = DATA.to_vec();
        data[0] ^= 1;
        let err = verify(&data, SIG, key(), COMMENT).unwrap_err();
        assert_eq!(err.to_string(), "bad SLH-DSA signature");
    }

    #[test]
    fn wrong_trusted_comment() {
        // The right signature, but not for the release being installed.
        let err = verify(DATA, SIG, key(), "v0.0.2 topcontrol-linux-x86_64").unwrap_err();
        assert!(err.to_string().contains("signature is for"), "{err}");
        // An edited trusted comment breaks the signature itself.
        let forged = SIG.replace(COMMENT, "v0.0.2 topcontrol-linux-x86_64");
        let err = verify(DATA, &forged, key(), "v0.0.2 topcontrol-linux-x86_64").unwrap_err();
        assert_eq!(err.to_string(), "bad SLH-DSA signature");
    }

    #[test]
    fn wrong_key_id() {
        let sig = with_raw_sig(|raw| raw[2] ^= 1);
        let err = verify(DATA, &sig, key(), COMMENT).unwrap_err();
        assert_eq!(err.to_string(), "SLH-DSA signature is from another key");
    }

    #[test]
    fn corrupted_signature_bytes() {
        let sig = with_raw_sig(|raw| {
            let last = raw.len() - 1;
            raw[last] ^= 1;
        });
        let err = verify(DATA, &sig, key(), COMMENT).unwrap_err();
        assert_eq!(err.to_string(), "bad SLH-DSA signature");
    }

    #[test]
    fn truncated_signature() {
        for cut in [1, 3, 4, 100] {
            let sig = with_raw_sig(|raw| raw.truncate(raw.len() - cut));
            assert!(verify(DATA, &sig, key(), COMMENT).is_err(), "cut {cut}");
        }
        // A file cut short mid-line, and one with lines missing.
        assert!(verify(DATA, &SIG[..SIG.len() / 2], key(), COMMENT).is_err());
        let two_lines: String = SIG.lines().take(2).collect::<Vec<_>>().join("\n");
        assert!(verify(DATA, &two_lines, key(), COMMENT).is_err());
        assert!(verify(DATA, "", key(), COMMENT).is_err());
    }

    #[test]
    fn malformed_input_is_an_error_not_a_panic() {
        let lines: Vec<&str> = SIG.lines().collect();
        let line2 = |l: &str| format!("{}\n{l}\n{}\n", lines[0], lines[2]);
        let same_len_junk = "!".repeat(lines[1].len());
        for sig in [
            format!("{SIG}extra line\n"),
            SIG.replacen("untrusted comment: ", "comment: ", 1),
            SIG.replacen("trusted comment: v", "trusted: v", 1),
            line2(&same_len_junk),
            line2(&"é".repeat(lines[1].len() / 2)),
            line2(""),
            "x".repeat(MAX_FILE_BYTES as usize + 1),
        ] {
            assert!(verify(DATA, &sig, key(), COMMENT).is_err());
        }
        // An Ed25519 key or signature is not an SLH-DSA one.
        let ed_key = "RWS1Abi2s/SlXxj/a6ACmFacLTtn4cqWzujgVgZyvtX5Za+VaHReRQnq";
        assert!(verify(DATA, SIG, ed_key, COMMENT).is_err());
        let wrong_tag = with_raw_sig(|raw| raw[..2].copy_from_slice(b"Ed"));
        let err = verify(DATA, &wrong_tag, key(), COMMENT).unwrap_err();
        assert!(err.to_string().contains("not an SLH-DSA"), "{err}");
    }
}
