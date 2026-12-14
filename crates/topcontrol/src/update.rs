//! Auto-update from GitHub Releases. On by default (`Prefs::auto_update`);
//! the design is in docs/gui-design.md ("Updates").
//!
//! 1. About a minute after startup and then every 24 hours, fetch
//!    `GET https://api.github.com/repos/<REPO>/releases/latest`. Drafts and
//!    pre-releases are never returned by that endpoint.
//! 2. If its tag (`vX.Y.Z`) is newer than this build, pick this platform's
//!    asset (see [`asset_name`]) plus the release's checksum list,
//!    `SHA256SUMS`, and its two signatures, `SHA256SUMS.minisig` (Ed25519)
//!    and `SHA256SUMS.minisig2` (SLH-DSA) ([`pick_update`]).
//! 3. Download the checksum list and both signatures, and check the
//!    Ed25519 signature, then the SLH-DSA one, each with the exact trusted
//!    comment `v<version> SHA256SUMS`. (A build missing either public key
//!    stops before this and only reports the release as available: nothing
//!    is installed without both signatures.)
//! 4. Download the asset, check its SHA-256 against its one line in the
//!    signed list, then run the new binary with `--version` and check it
//!    prints exactly `topcontrol <version>`. Requiring both
//!    signatures means a flaw in one scheme or one implementation (both
//!    minisign 2.0 and slh-dsa 0.2 are new) is not enough to forge an
//!    update, and the SLH-DSA one keeps updates safe against a future
//!    quantum attack on Ed25519.
//! 5. Replace the running copy and ask the app to restart: it shuts down
//!    cleanly (volume keys restored, DAC session closed) and starts the new
//!    one (`main.rs`, `restart`). How the copy is replaced depends on the
//!    platform:
//!    - Linux: a temporary file in the same directory, renamed over the
//!      binary.
//!    - Windows: a running `.exe` can't be renamed over or deleted, but it
//!      can be renamed. So the running one becomes `<name>.old`, the new one
//!      takes its name, and the next start deletes the `.old` file.
//!    - macOS: the asset is a zip of the whole `Top Control.app`, since
//!      replacing only `Contents/MacOS/topcontrol` would break the bundle's
//!      code seal. It is unpacked with `ditto` next to the running bundle,
//!      checked with `codesign --verify --strict`, for the running bundle's
//!      Team ID (when it has one) and with `--version`, then the
//!      running bundle is renamed aside, the new one renamed in, and the old
//!      one deleted.
//!
//! Privacy: requests carry only a generic user agent and, if the user set
//! `TOPCONTROL_GITHUB_TOKEN` (for testing against a private repo), that
//! token. Nothing is sent about the machine, the DAC or the user, and
//! nothing is reported back. A 404 (no release yet, or a private repo) is
//! not an error: the next check is a day later.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tracing::{info, warn};

use crate::devbuild::{bundle_of, is_dev_build};

mod minisig2;

/// `owner/name` on GitHub.
pub const REPO: &str = "maldis018/topcontrol";
/// Sent as the User-Agent (GitHub requires one). Deliberately generic: no
/// version, OS or machine details.
const USER_AGENT: &str = "topcontrol-updater";
/// The Ed25519 release signing key: minisign, key ID `5FA5F4B3B6B801B5`
/// (the base64 line of its `.pub` file, also published in the README).
/// A release's `SHA256SUMS` carries its signature in `SHA256SUMS.minisig`.
///
/// Every install needs a valid signature from this key and from
/// [`MINISIGN2_PUBLIC_KEY`] over `SHA256SUMS`, both with the trusted comment
/// naming the release. If either were `None`, the updater would check for
/// releases but only report a newer one, never install it.
pub const MINISIGN_PUBLIC_KEY: Option<&str> =
    Some("RWS1Abi2s/SlXxj/a6ACmFacLTtn4cqWzujgVgZyvtX5Za+VaHReRQnq");
/// The SLH-DSA-SHA2-128s (post-quantum) release signing key: minisign 2.0,
/// key ID `B8001DA74845F7CB`, also published in the README. A release's
/// `SHA256SUMS` carries its signature in `SHA256SUMS.minisig2`; see
/// [`minisig2`].
pub const MINISIGN2_PUBLIC_KEY: Option<&str> =
    Some("U0zL90VIpx0AuG1yicHeXKhC8N0vsUBhj10A5i9r/mYpp1bKsnlHsVZ9");

/// Largest `.minisig` accepted. A real one is under 400 bytes.
const MAX_MINISIG_BYTES: u64 = 4 * 1024;
/// The release's checksum list, in `sha256sum` format. Only this file is
/// signed; each asset is trusted through its line in it.
const SUMS: &str = "SHA256SUMS";
/// Largest `SHA256SUMS` accepted. A real one is about one line (some 100
/// bytes) per asset.
const MAX_SUMS_BYTES: u64 = 64 * 1024;

/// Why a newer release isn't installed when a public key is missing.
const UNSIGNED_WHY: &str = "automatic install needs release signing, which isn't set up yet; \
     download it from the Releases page";

const FIRST_CHECK: Duration = Duration::from_secs(60);
const INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
const MAX_ASSET_BYTES: u64 = 200 * 1024 * 1024;

/// The release asset for this build, or `None` where no update is published
/// (the GUI ships for Linux x86_64, macOS on Apple silicon and Windows
/// x86_64). release.yml stages each of these under `dist/<name>`, and CI
/// checks that it still does.
pub fn asset_name() -> Option<&'static str> {
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("topcontrol-linux-x86_64")
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        // A zip of Top Control.app made with `ditto -c -k --keepParent`.
        Some("topcontrol-macos-aarch64.app.zip")
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        Some("topcontrol-windows-x86_64.exe")
    } else {
        None
    }
}

/// macOS: prefix of the staging directory next to the bundle. The next start
/// removes anything with this prefix there, in case an update was cut short.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const STAGING_PREFIX: &str = ".topcontrol-update-";

/// What the Settings window shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Off,
    Idle,
    Checking,
    UpToDate,
    /// No update asset is published for this platform, so nothing is checked.
    Unsupported,
    /// No release visible: none published yet, or the repo is private.
    NoRelease,
    Installing(String),
    /// Installed; the app restarts next.
    Installed(String),
    /// Newer release found but not installed: `why` says why not.
    Available {
        version: String,
        why: String,
    },
    Failed(String),
}

impl Status {
    pub fn label(&self) -> String {
        match self {
            Status::Off => "Automatic updates are off.".into(),
            Status::Idle => String::new(),
            Status::Checking => "Checking for updates…".into(),
            Status::UpToDate => "Up to date.".into(),
            Status::Unsupported => "Automatic updates aren't available on this platform.".into(),
            Status::NoRelease => "No release published yet; checking again tomorrow.".into(),
            Status::Installing(v) => format!("Installing {v}…"),
            Status::Installed(v) => format!("Installed {v}; restarting."),
            Status::Available { version, why } => {
                format!("{version} is available, but {why}.")
            }
            Status::Failed(e) => format!("Update check failed: {e}"),
        }
    }
}

pub enum Msg {
    /// The setting changed.
    Enabled(bool),
    CheckNow,
}

#[derive(Clone)]
pub struct Handle(Sender<Msg>);

impl Handle {
    pub fn send(&self, m: Msg) {
        let _ = self.0.send(m);
    }
}

#[derive(Debug, Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
struct Asset {
    name: String,
    /// API URL; with `Accept: application/octet-stream` it serves the file
    /// for public and (with a token) private repos alike.
    url: String,
    size: u64,
}

/// Start the update thread. `status` is called on every change; `restart`
/// once a new binary is in place.
pub fn spawn(
    enabled: bool,
    exe: PathBuf,
    status: impl Fn(Status) + Send + 'static,
    restart: impl Fn() + Send + 'static,
) -> Handle {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("update".into())
        .spawn(move || run(rx, enabled, &exe, &status, &restart))
        .expect("spawn update thread");
    Handle(tx)
}

fn run(
    rx: Receiver<Msg>,
    mut enabled: bool,
    exe: &Path,
    status: &dyn Fn(Status),
    restart: &dyn Fn(),
) {
    if asset_name().is_none() {
        // Nothing is published for this platform: say so (Idle would show
        // the "checks GitHub Releases" text until the first check) and
        // ignore every message until the app quits.
        status(Status::Unsupported);
        while rx.recv().is_ok() {}
        return;
    }
    status(if enabled { Status::Idle } else { Status::Off });
    remove_leftovers(exe);
    let mut wait = FIRST_CHECK;
    loop {
        let check = match rx.recv_timeout(wait) {
            Ok(Msg::Enabled(on)) => {
                if on == enabled {
                    continue;
                }
                enabled = on;
                status(if on { Status::Idle } else { Status::Off });
                // Turning it on checks soon, not a day later.
                wait = FIRST_CHECK;
                continue;
            }
            Ok(Msg::CheckNow) => true,
            Err(RecvTimeoutError::Timeout) => enabled,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        wait = INTERVAL;
        if !check {
            continue;
        }
        status(Status::Checking);
        match check_and_install(exe, status) {
            Ok(true) => {
                restart();
                return;
            }
            Ok(false) => {}
            Err(e) => {
                warn!("update: {e:#}");
                status(Status::Failed(format!("{e:#}")));
            }
        }
    }
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .user_agent(USER_AGENT)
        .timeout_global(Some(Duration::from_secs(120)))
        // Never forward the token to the storage host GitHub redirects to.
        .redirect_auth_headers(ureq::config::RedirectAuthHeaders::Never)
        .build()
        .into()
}

fn token() -> Option<String> {
    std::env::var("TOPCONTROL_GITHUB_TOKEN")
        .ok()
        .filter(|t| !t.trim().is_empty())
}

fn get(
    agent: &ureq::Agent,
    url: &str,
    accept: &str,
) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
    let mut req = agent
        .get(url)
        .header("Accept", accept)
        .header("X-GitHub-Api-Version", "2022-11-28");
    if let Some(t) = token() {
        req = req.header("Authorization", &format!("Bearer {}", t.trim()));
    }
    req.call()
}

/// Download `a`, refusing more than `max` bytes (by the listed size first,
/// then while reading).
fn download(agent: &ureq::Agent, a: &Asset, max: u64) -> Result<Vec<u8>> {
    if a.size > max {
        bail!("{} is {} bytes, more than allowed", a.name, a.size);
    }
    let mut resp = get(agent, &a.url, "application/octet-stream")
        .with_context(|| format!("downloading {}", a.name))?;
    let data = resp
        .body_mut()
        .with_config()
        .limit(max)
        .read_to_vec()
        .with_context(|| format!("downloading {}", a.name))?;
    Ok(data)
}

/// Parse a tag like `v0.5.1` or `0.5.1`.
fn tag_version(tag: &str) -> Result<semver::Version> {
    semver::Version::parse(tag.trim().trim_start_matches('v'))
        .with_context(|| format!("release tag {tag:?} is not a version"))
}

/// `name`'s digest from a `SHA256SUMS` list. Each line is `sha256sum`
/// output: 64 hex digits, a space, a space or `*` (binary mode), then the
/// file name. A malformed line, or no line or more than one for `name`, is
/// an error: the list is signed, so anything unexpected in it is refused
/// rather than skipped.
fn sum_for(sums: &str, name: &str) -> Result<[u8; 32]> {
    let mut found = None;
    for line in sums.lines() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.is_empty() {
            continue;
        }
        let (hex, rest) = line
            .split_once(' ')
            .ok_or_else(|| anyhow!("{SUMS} has a malformed line"))?;
        let file = rest
            .strip_prefix(' ')
            .or_else(|| rest.strip_prefix('*'))
            .ok_or_else(|| anyhow!("{SUMS} has a malformed line"))?;
        let digest = parse_digest(hex)?;
        if file == name {
            if found.is_some() {
                bail!("{SUMS} lists {name} more than once");
            }
            found = Some(digest);
        }
    }
    found.ok_or_else(|| anyhow!("{SUMS} doesn't list {name}"))
}

/// A SHA-256 written as 64 hex digits.
fn parse_digest(hex: &str) -> Result<[u8; 32]> {
    if hex.len() != 64 {
        bail!("checksum is not a SHA-256");
    }
    // Byte slicing below needs ASCII; this also rejects a sign such as `+`,
    // which `from_str_radix` would take.
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("checksum is not hex");
    }
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).context("checksum is not hex")?;
    }
    Ok(out)
}

/// The trusted comment release.yml signs `SHA256SUMS` with
/// (`-t "${GITHUB_REF_NAME} SHA256SUMS"`, and tags are `v<version>`).
fn trusted_comment(version: &semver::Version) -> String {
    format!("v{version} {SUMS}")
}

/// Both release public keys (base64 lines of their `.pub` files).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Keys<'k> {
    ed25519: &'k str,
    slh_dsa: &'k str,
}

/// The signature files that came with a release's `SHA256SUMS`.
struct Signatures<'s> {
    /// `SHA256SUMS.minisig`, Ed25519.
    minisig: &'s str,
    /// `SHA256SUMS.minisig2`, SLH-DSA.
    minisig2: &'s str,
}

/// Check a minisign Ed25519 signature over `data` from `key`, and that its
/// trusted comment is exactly `comment`.
fn verify_ed25519(data: &[u8], minisig: &str, key: &str, comment: &str) -> Result<()> {
    let pk = minisign_verify::PublicKey::from_base64(key).context("built-in Ed25519 key")?;
    let sig = minisign_verify::Signature::decode(minisig).context("Ed25519 signature file")?;
    pk.verify(data, &sig, false)
        .map_err(|e| anyhow!("bad Ed25519 signature: {e}"))?;
    if sig.trusted_comment() != comment {
        bail!(
            "Ed25519 signature is for {:?}, not {comment:?}",
            sig.trusted_comment()
        );
    }
    Ok(())
}

/// Check the release's `SHA256SUMS` against its Ed25519 signature, then its
/// SLH-DSA signature. Both must be valid and both trusted comments must be
/// exactly `comment`. The comment is covered by each signature, so a signed
/// list from another release is refused.
fn verify_sums(sums: &[u8], sigs: &Signatures, keys: Keys, comment: &str) -> Result<()> {
    verify_ed25519(sums, sigs.minisig, keys.ed25519, comment)?;
    minisig2::verify(sums, sigs.minisig2, keys.slh_dsa, comment)
}

/// Check the downloaded asset against its line in a verified `SHA256SUMS`.
fn check_sum(data: &[u8], sums: &str, name: &str) -> Result<()> {
    let want = sum_for(sums, name)?;
    let got: [u8; 32] = Sha256::digest(data).into();
    if got != want {
        bail!("SHA-256 mismatch");
    }
    Ok(())
}

/// A newer release and this platform's files in it.
#[derive(Debug, PartialEq, Eq)]
struct Update<'a> {
    version: semver::Version,
    bin: &'a Asset,
    sum: &'a Asset,
    sig: &'a Asset,
    sig2: &'a Asset,
}

/// Whether `release` is newer than `current` and, if so, its `name` asset
/// with `SHA256SUMS` and its `.minisig` and `.minisig2`. `Ok(None)` means
/// up to date (same or older). A newer release that lacks one of the four
/// files is an error.
fn pick_update<'a>(
    release: &'a Release,
    current: &semver::Version,
    name: &str,
) -> Result<Option<Update<'a>>> {
    let version = tag_version(&release.tag_name)?;
    if version <= *current {
        return Ok(None);
    }
    let find = |n: &str| {
        release
            .assets
            .iter()
            .find(|a| a.name == n)
            .ok_or_else(|| anyhow!("v{version} has no {n}"))
    };
    let bin = find(name)?;
    let sum = find(SUMS)?;
    let sig = find(&format!("{SUMS}.minisig"))?;
    let sig2 = find(&format!("{SUMS}.minisig2"))?;
    Ok(Some(Update {
        version,
        bin,
        sum,
        sig,
        sig2,
    }))
}

/// Why a copy that isn't in an app bundle can't update itself (macOS).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const NOT_A_BUNDLE: &str = "this copy isn't running from Top Control.app, and updates replace \
     the whole app bundle";
/// Why a copy macOS runs from a quarantine copy can't update itself.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const TRANSLOCATED: &str = "macOS is running it from a read-only quarantine copy; \
     move Top Control.app to Applications and open it from there";

/// The directory an update writes to (`None` if it has none, which the
/// install then reports), or why this install can't replace itself.
fn install_dir(exe: &Path) -> Result<Option<&Path>, &'static str> {
    if is_dev_build(exe) {
        return Err("this is a development build");
    }
    #[cfg(target_os = "macos")]
    return Ok(macos_bundle(exe)?.parent());
    #[cfg(not(target_os = "macos"))]
    Ok(exe.parent())
}

/// The bundle a macOS update replaces, or why there is none: not run from
/// a bundle, a bundle under a cargo `target/` directory (as make-app.sh
/// builds it), or a copy macOS translocated (a quarantined app opened where
/// it was downloaded runs from a random read-only mount).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn macos_bundle(exe: &Path) -> Result<&Path, &'static str> {
    let bundle = bundle_of(exe).ok_or(NOT_A_BUNDLE)?;
    if is_dev_build(exe) {
        return Err("this is a development build");
    }
    if bundle
        .components()
        .any(|c| c.as_os_str() == "AppTranslocation")
    {
        return Err(TRANSLOCATED);
    }
    Ok(bundle)
}

/// Why this install can't replace itself, if it can't.
fn not_replaceable(exe: &Path) -> Option<&'static str> {
    let dir = match install_dir(exe) {
        Ok(dir) => dir?,
        Err(why) => return Some(why),
    };
    // A probe file is the only portable writability check.
    let probe = dir.join(".topcontrol-update-probe");
    match std::fs::write(&probe, b"") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            None
        }
        Err(_) if cfg!(target_os = "macos") => Some(
            "the folder holding Top Control.app isn't writable (move the app to a folder \
             you can write to, or download the update from the Releases page)",
        ),
        Err(_) if cfg!(windows) => Some(
            "the folder holding topcontrol.exe isn't writable (download the update from \
             the Releases page)",
        ),
        Err(_) => {
            Some("the install directory isn't writable (update it with your package manager)")
        }
    }
}

/// The keys to verify an install with, or why this install can't take the
/// update: a key not built in, or a binary that can't replace itself.
fn install_keys<'k>(
    ed25519: Option<&'k str>,
    slh_dsa: Option<&'k str>,
    exe: &Path,
) -> Result<Keys<'k>, &'static str> {
    let (Some(ed25519), Some(slh_dsa)) = (ed25519, slh_dsa) else {
        return Err(UNSIGNED_WHY);
    };
    match not_replaceable(exe) {
        Some(why) => Err(why),
        None => Ok(Keys { ed25519, slh_dsa }),
    }
}

/// Returns `Ok(true)` once a new binary is in place.
fn check_and_install(exe: &Path, status: &dyn Fn(Status)) -> Result<bool> {
    let Some(name) = asset_name() else {
        status(Status::Unsupported);
        return Ok(false);
    };
    let agent = agent();
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let release: Release = match get(&agent, &url, "application/vnd.github+json") {
        Ok(mut r) => r.body_mut().read_json().context("release JSON")?,
        Err(ureq::Error::StatusCode(404)) => {
            info!("update: no release visible (none yet, or the repo is private)");
            status(Status::NoRelease);
            return Ok(false);
        }
        Err(e) => return Err(e).context("checking GitHub Releases"),
    };
    let current = semver::Version::parse(env!("CARGO_PKG_VERSION")).expect("crate version");
    let Some(up) = pick_update(&release, &current, name)? else {
        info!(%current, tag = %release.tag_name, "update: up to date");
        status(Status::UpToDate);
        return Ok(false);
    };
    let v = format!("v{}", up.version);
    let available = |why: &str| {
        info!(%v, why, "update: available but not installed");
        status(Status::Available {
            version: v.clone(),
            why: why.into(),
        });
        Ok(false)
    };
    let keys = match install_keys(MINISIGN_PUBLIC_KEY, MINISIGN2_PUBLIC_KEY, exe) {
        Ok(keys) => keys,
        Err(why) => return available(why),
    };

    status(Status::Installing(v.clone()));
    info!(%v, "update: downloading");
    let text = |a: &Asset, max: u64| -> Result<String> {
        String::from_utf8(download(&agent, a, max)?)
            .with_context(|| format!("{} is not text", a.name))
    };
    // The small signed list first, so a bad release fails before the big
    // download.
    let sums = text(up.sum, MAX_SUMS_BYTES)?;
    let minisig = text(up.sig, MAX_MINISIG_BYTES)?;
    let minisig2 = text(up.sig2, minisig2::MAX_FILE_BYTES)?;
    let sigs = Signatures {
        minisig: &minisig,
        minisig2: &minisig2,
    };
    verify_sums(sums.as_bytes(), &sigs, keys, &trusted_comment(&up.version))?;
    let data = download(&agent, up.bin, MAX_ASSET_BYTES)?;
    check_sum(&data, &sums, name)?;
    install(exe, &data, &up.version)?;
    info!(%v, path = %exe.display(), "update: installed");
    status(Status::Installed(v));
    Ok(true)
}

/// Whether `--version` output is exactly the line `topcontrol <version>`.
fn reports_version(stdout: &str, version: &semver::Version) -> bool {
    stdout.trim_end_matches(['\r', '\n']) == format!("topcontrol {version}")
}

/// Run `bin --version` and check it prints exactly `topcontrol <version>`.
///
/// On Windows the release build is a GUI-subsystem program: it gets no
/// console, but `output()` hands it pipes for stdout and stderr, and
/// `println!` writes to those. `CREATE_NO_WINDOW` keeps a console build
/// (such as a debug one) from flashing a console window.
fn check_version(bin: &Path, version: &semver::Version) -> Result<()> {
    let mut cmd = std::process::Command::new(bin);
    cmd.arg("--version");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().context("running the new binary")?;
    let text = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() || !reports_version(&text, version) {
        bail!("the new binary did not report version {version}");
    }
    Ok(())
}

/// Put the verified download in place of the running copy.
fn install(exe: &Path, data: &[u8], version: &semver::Version) -> Result<()> {
    #[cfg(target_os = "macos")]
    return install_bundle(exe, data, version);
    #[cfg(not(target_os = "macos"))]
    install_binary(exe, data, version)
}

/// `<exe>.old`: where Windows keeps the replaced, still running `.exe`
/// until the next start deletes it.
#[cfg_attr(not(windows), allow(dead_code))]
fn old_path(exe: &Path) -> PathBuf {
    let mut name = exe.file_name().unwrap_or_default().to_os_string();
    name.push(".old");
    exe.with_file_name(name)
}

/// Move `new` to `current`, keeping what was at `current` at `aside`:
/// rename `current` to `aside`, then `new` to `current`. If the second
/// rename fails, the first is undone. Both are renames within one
/// directory (or one volume), so neither copies data. Used for the running
/// `.exe` on Windows (which can be renamed but not replaced) and for the
/// app bundle on macOS (a directory, which `rename` can't replace either).
#[cfg_attr(target_os = "linux", allow(dead_code))]
fn swap_in(current: &Path, new: &Path, aside: &Path) -> Result<()> {
    // A leftover from an earlier update would block the first rename.
    if aside.is_dir() {
        let _ = std::fs::remove_dir_all(aside);
    } else {
        let _ = std::fs::remove_file(aside);
    }
    std::fs::rename(current, aside)
        .with_context(|| format!("moving {} aside", current.display()))?;
    if let Err(e) = std::fs::rename(new, current) {
        return match std::fs::rename(aside, current) {
            Ok(()) => Err(e).with_context(|| format!("moving the update to {}", current.display())),
            Err(back) => Err(anyhow!(
                "moving the update to {}: {e}; putting the old copy back from {} also failed: {back}",
                current.display(),
                aside.display()
            )),
        };
    }
    Ok(())
}

/// Linux and Windows: write `data` to a temporary file next to `exe`, check
/// that it runs and reports `version`, then put it in place. Linux renames
/// it over `exe` (the running process keeps its unlinked image until it
/// restarts); Windows moves the running `exe` aside to `<exe>.old` first
/// ([`swap_in`]). On any error the temporary file is removed, including
/// after a partial write.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn install_binary(exe: &Path, data: &[u8], version: &semver::Version) -> Result<()> {
    let dir = exe.parent().context("binary has no directory")?;
    // Windows only runs it with an .exe extension.
    let ext = if cfg!(windows) { ".exe" } else { "" };
    let tmp = dir.join(format!(".topcontrol-{version}.new{ext}"));
    let result = (|| {
        std::fs::write(&tmp, data).with_context(|| format!("writing {}", tmp.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
        }
        check_version(&tmp, version)?;
        if cfg!(windows) {
            swap_in(exe, &tmp, &old_path(exe))
        } else {
            std::fs::rename(&tmp, exe).with_context(|| format!("replacing {}", exe.display()))
        }
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// macOS: unpack the verified zip of `Top Control.app` into a staging
/// directory next to the running bundle, check its code signature and
/// version, swap it in for the running bundle ([`swap_in`]) and delete the
/// old one. The staging directory is removed whatever happens (and at the
/// next start, if this is cut short).
///
/// `ditto` unpacks it, not a zip crate: it is what packed the zip in
/// release.yml, it keeps the bundle's symlinks, modes and extended
/// attributes that the code seal relies on, and it adds no dependency. The
/// zip's checksum and both signatures are checked before `ditto` sees it.
#[cfg(target_os = "macos")]
fn install_bundle(exe: &Path, zip: &[u8], version: &semver::Version) -> Result<()> {
    let bundle = macos_bundle(exe).map_err(|why| anyhow!("{why}"))?;
    let parent = bundle.parent().context("app bundle has no folder")?;
    let staging = parent.join(format!("{STAGING_PREFIX}{version}"));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir(&staging).with_context(|| format!("creating {}", staging.display()))?;
    let result = (|| {
        let archive = staging.join("update.zip");
        std::fs::write(&archive, zip).with_context(|| format!("writing {}", archive.display()))?;
        let unpacked = staging.join("new");
        run_tool(
            std::process::Command::new("/usr/bin/ditto")
                .args(["-x", "-k"])
                .arg(&archive)
                .arg(&unpacked),
        )
        .context("unpacking the update")?;
        let new = only_app_in(&unpacked)?;
        run_tool(
            std::process::Command::new("/usr/bin/codesign")
                .args(["--verify", "--strict"])
                .arg(&new),
        )
        .context("checking the update's code signature")?;
        same_developer(team_id(bundle)?.as_deref(), team_id(&new)?.as_deref())?;
        check_version(&new.join("Contents/MacOS/topcontrol"), version)?;
        swap_in(bundle, &new, &staging.join("old.app"))
    })();
    finish_staging(bundle, &staging, result)
}

/// The Team ID a bundle is signed with (`codesign -dv` prints it on
/// stderr), or `None` for an ad-hoc signature.
#[cfg(target_os = "macos")]
fn team_id(bundle: &Path) -> Result<Option<String>> {
    let out = std::process::Command::new("/usr/bin/codesign")
        .args(["-d", "--verbose=2"])
        .arg(bundle)
        .output()
        .context("running codesign")?;
    if !out.status.success() {
        bail!(
            "reading the code signature of {}: {}",
            bundle.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(parse_team_id(&String::from_utf8_lossy(&out.stderr)))
}

/// `TeamIdentifier=<id>` from `codesign -dv` output; `not set` (ad hoc) and
/// a missing line are `None`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn parse_team_id(codesign_output: &str) -> Option<String> {
    let id = codesign_output
        .lines()
        .find_map(|l| l.trim().strip_prefix("TeamIdentifier="))?
        .trim();
    (!id.is_empty() && id != "not set").then(|| id.to_owned())
}

/// A Developer ID signed app only accepts an update signed by the same
/// team, on top of the minisign checks. An ad-hoc signed copy (a local
/// build) has no team to compare with and accepts either.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn same_developer(current: Option<&str>, update: Option<&str>) -> Result<()> {
    match (current, update) {
        (None, _) => Ok(()),
        (Some(have), Some(got)) if have == got => Ok(()),
        (Some(have), Some(got)) => {
            bail!("the update is signed by team {got}, not by this app's developer ({have})")
        }
        (Some(have), None) => {
            bail!("the update isn't signed with a Developer ID (this app's developer is {have})")
        }
    }
}

/// After a bundle update: delete the staging directory (the old bundle
/// after a swap, or the unpacked one after an error), unless the swap and
/// its rollback both failed. Then `bundle` is gone and the only copy of the
/// app is `staging/old.app`, so the directory is kept and the error says
/// where the app is.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn finish_staging(bundle: &Path, staging: &Path, result: Result<()>) -> Result<()> {
    let aside = staging.join("old.app");
    if result.is_err() && !bundle.exists() && aside.exists() {
        return result.with_context(|| {
            format!(
                "Top Control.app is now at {}; move it back to {}",
                aside.display(),
                bundle.display()
            )
        });
    }
    if let Err(e) = std::fs::remove_dir_all(staging) {
        warn!("update: couldn't remove {}: {e}", staging.display());
    }
    result
}

/// Run a helper tool, turning a non-zero exit into an error with its stderr.
#[cfg(target_os = "macos")]
fn run_tool(cmd: &mut std::process::Command) -> Result<()> {
    let out = cmd.output().context("running it")?;
    if !out.status.success() {
        bail!(
            "{} ({})",
            String::from_utf8_lossy(&out.stderr).trim(),
            out.status
        );
    }
    Ok(())
}

/// The one `.app` directory that unpacking the release zip produced.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn only_app_in(dir: &Path) -> Result<PathBuf> {
    let mut entries = std::fs::read_dir(dir)
        .with_context(|| format!("reading {}", dir.display()))?
        .map(|e| e.map(|e| e.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    match entries.as_slice() {
        [one] if one.is_dir() && one.extension().is_some_and(|e| e == "app") => {
            Ok(entries.remove(0))
        }
        _ => bail!("the update zip doesn't hold exactly one app bundle"),
    }
}

/// Clean up after an earlier update, at startup: on Windows the replaced
/// `<exe>.old` (the copy that started this one may still be exiting, so
/// this retries for a while), on macOS a staging directory left next to the
/// bundle by an update that was cut short. Nothing on Linux.
fn remove_leftovers(exe: &Path) {
    #[cfg(windows)]
    remove_old_exe(&old_path(exe), 40, Duration::from_millis(500));
    #[cfg(target_os = "macos")]
    if let Some(parent) = bundle_of(exe).and_then(Path::parent) {
        remove_staging(parent);
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = exe;
}

/// Delete `old`, trying up to `tries` times `pause` apart while it is still
/// in use. Returns whether it is gone.
#[cfg_attr(not(windows), allow(dead_code))]
fn remove_old_exe(old: &Path, tries: u32, pause: Duration) -> bool {
    for i in 0..tries {
        match std::fs::remove_file(old) {
            Ok(()) => {
                info!(path = %old.display(), "update: removed the replaced binary");
                return true;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return true,
            Err(e) if i + 1 == tries => {
                warn!("update: couldn't remove {}: {e}", old.display());
            }
            Err(_) => std::thread::sleep(pause),
        }
    }
    false
}

/// Remove every staging directory (and probe file) an update left in
/// `parent`, the folder holding the app bundle.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn remove_staging(parent: &Path) {
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry
            .file_name()
            .to_string_lossy()
            .starts_with(STAGING_PREFIX)
        {
            continue;
        }
        let path = entry.path();
        let gone = if entry.file_type().is_ok_and(|t| t.is_dir()) {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        match gone {
            Ok(()) => info!(path = %path.display(), "update: removed a leftover"),
            Err(e) => warn!("update: couldn't remove {}: {e}", path.display()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags() {
        assert_eq!(
            tag_version("v0.5.1").unwrap(),
            semver::Version::new(0, 5, 1)
        );
        assert_eq!(tag_version("1.0.0").unwrap(), semver::Version::new(1, 0, 0));
        assert!(tag_version("latest").is_err());
    }

    const HELLO: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";

    #[test]
    fn digests() {
        let want = parse_digest(HELLO).unwrap();
        assert_eq!(want, <[u8; 32]>::from(Sha256::digest(b"hello")));
        assert!(parse_digest("abc").is_err());
        assert!(parse_digest("").is_err());
        // A sign that from_str_radix would accept.
        assert!(parse_digest(&format!("+{}", &HELLO[1..])).is_err());
    }

    #[test]
    fn digest_with_multibyte_characters_is_an_error_not_a_panic() {
        // 62 ASCII bytes plus a 2-byte character: 64 bytes, but byte 63 is
        // not a char boundary, so slicing it would panic.
        let text = format!("{}é", "0".repeat(62));
        assert_eq!(text.len(), 64);
        assert!(parse_digest(&text).is_err());
        let text = format!("é{}", "0".repeat(62));
        assert!(parse_digest(&text).is_err());
    }

    #[test]
    fn sums_list_lookup() {
        let other = "0".repeat(64);
        let want = parse_digest(HELLO).unwrap();
        // sha256sum's text mode (two spaces) and binary mode (` *`), with
        // or without CRLF and a trailing newline.
        let sums = format!(
            "{other}  topctl-linux-x86_64\n{HELLO}  topcontrol-linux-x86_64\n{other} *topcontrol-windows-x86_64.exe\n"
        );
        assert_eq!(sum_for(&sums, "topcontrol-linux-x86_64").unwrap(), want);
        assert_eq!(
            sum_for(
                &format!("{HELLO} *topcontrol-linux-x86_64"),
                "topcontrol-linux-x86_64"
            )
            .unwrap(),
            want
        );
        assert_eq!(sum_for(&format!("{HELLO}  a\r\n\r\n"), "a").unwrap(), want);
        // The name must match exactly, not as a prefix or suffix.
        let err = sum_for(&sums, "topcontrol-linux").unwrap_err();
        assert_eq!(err.to_string(), "SHA256SUMS doesn't list topcontrol-linux");
        assert!(sum_for(&sums, "linux-x86_64").is_err());
        assert!(sum_for("", "a").is_err());
        // Two lines for the asset are refused, even when they agree.
        let twice = format!("{HELLO}  a\n{HELLO}  a\n");
        let err = sum_for(&twice, "a").unwrap_err();
        assert_eq!(err.to_string(), "SHA256SUMS lists a more than once");
        // Any malformed line is refused, even one for another file.
        for bad in [
            format!("{HELLO} a"),
            format!("{HELLO}a"),
            HELLO.to_string(),
            format!("{}  a", &HELLO[1..]),
            format!("{HELLO}  a\nnot a checksum line\n"),
        ] {
            assert!(sum_for(&bad, "a").is_err(), "{bad:?}");
        }
    }

    #[test]
    fn asset_must_match_its_line() {
        let sums = format!("{HELLO}  topcontrol-linux-x86_64\n");
        check_sum(b"hello", &sums, "topcontrol-linux-x86_64").unwrap();
        let err = check_sum(b"hellp", &sums, "topcontrol-linux-x86_64").unwrap_err();
        assert_eq!(err.to_string(), "SHA-256 mismatch");
        // A good file under a name the list doesn't have.
        assert!(check_sum(b"hello", &sums, "topcontrol-windows-x86_64.exe").is_err());
    }

    // Test vectors: a throwaway Ed25519 key and a throwaway SLH-DSA key,
    // made with minisign 2.0.0 (`-G -E -W` and `-G -W`) only for these
    // tests, whose secret keys were deleted. Both signed the same file with
    // `-t "v0.0.1 topcontrol-linux-x86_64"`; the tests below use it in place
    // of a SHA256SUMS list, since what is signed doesn't matter to them.
    use minisig2::tests::{COMMENT, DATA, SIG as MINISIG2};
    const MINISIG: &str = include_str!("update/testdata/test-vector.minisig");
    const ED_PUB_FILE: &str = include_str!("update/testdata/test-ed25519.pub");

    fn test_keys() -> Keys<'static> {
        Keys {
            ed25519: ED_PUB_FILE.lines().nth(1).unwrap(),
            slh_dsa: minisig2::tests::key(),
        }
    }

    fn sigs<'s>(minisig: &'s str, minisig2: &'s str) -> Signatures<'s> {
        Signatures { minisig, minisig2 }
    }

    #[test]
    fn built_in_keys_parse() {
        let ed = MINISIGN_PUBLIC_KEY.expect("Ed25519 release key built in");
        minisign_verify::PublicKey::from_base64(ed).expect("valid minisign public key");
        let slh = MINISIGN2_PUBLIC_KEY.expect("SLH-DSA release key built in");
        // Decoding checks the length and the `SL` tag; the key ID is the
        // next 8 bytes, little-endian when printed.
        let raw = {
            use base64::Engine as _;
            base64::engine::general_purpose::STANDARD
                .decode(slh)
                .unwrap()
        };
        assert_eq!(raw.len(), 42);
        assert_eq!(&raw[..2], b"SL");
        let id: String = raw[2..10]
            .iter()
            .rev()
            .map(|b| format!("{b:02X}"))
            .collect();
        assert_eq!(id, "B8001DA74845F7CB");
        slh_dsa::VerifyingKey::<slh_dsa::Sha2_128s>::try_from(&raw[10..]).expect("valid key");
        // Not the test keys.
        assert_ne!(ed, test_keys().ed25519);
        assert_ne!(slh, test_keys().slh_dsa);
    }

    #[test]
    fn no_install_without_both_keys() {
        // Without either key the updater only reports, whatever the binary.
        let exe = Path::new("/nonexistent/bin/topcontrol");
        let k = test_keys();
        assert_eq!(install_keys(None, None, exe), Err(UNSIGNED_WHY));
        assert_eq!(install_keys(Some(k.ed25519), None, exe), Err(UNSIGNED_WHY));
        assert_eq!(install_keys(None, Some(k.slh_dsa), exe), Err(UNSIGNED_WHY));
        // A dev build can't replace itself even with both keys.
        let dev = Path::new("/src/t/target/debug/topcontrol");
        assert_eq!(
            install_keys(Some(k.ed25519), Some(k.slh_dsa), dev),
            Err("this is a development build")
        );
        let label = Status::Available {
            version: "v9.0.0".into(),
            why: UNSIGNED_WHY.into(),
        }
        .label();
        assert!(label.contains("release signing"), "{label}");
        assert!(label.contains("Releases page"), "{label}");
    }

    #[test]
    fn both_keys_and_a_writable_dir_allow_an_install() {
        let dir = std::env::temp_dir().join(format!("topcontrol-keys-{}", std::process::id()));
        // macOS replaces the bundle, so its folder is the one that must be
        // writable; elsewhere it is the binary's own directory.
        let exe = if cfg!(target_os = "macos") {
            dir.join("Top Control.app/Contents/MacOS/topcontrol")
        } else {
            dir.join("topcontrol")
        };
        std::fs::create_dir_all(&dir).unwrap();
        let k = test_keys();
        let r = install_keys(Some(k.ed25519), Some(k.slh_dsa), &exe);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(r, Ok(k));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_needs_a_bundle_to_update() {
        let k = test_keys();
        let bare = Path::new("/usr/local/bin/topcontrol");
        assert_eq!(
            install_keys(Some(k.ed25519), Some(k.slh_dsa), bare),
            Err(NOT_A_BUNDLE)
        );
    }

    #[test]
    fn asset_names_per_platform() {
        let want = if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            Some("topcontrol-linux-x86_64")
        } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            Some("topcontrol-macos-aarch64.app.zip")
        } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
            Some("topcontrol-windows-x86_64.exe")
        } else {
            None
        };
        assert_eq!(asset_name(), want);
    }

    #[test]
    fn macos_bundle_says_why_not() {
        let ok = Path::new("/Applications/Top Control.app/Contents/MacOS/topcontrol");
        assert_eq!(
            macos_bundle(ok),
            Ok(Path::new("/Applications/Top Control.app"))
        );
        assert_eq!(
            macos_bundle(Path::new("/opt/topcontrol/topcontrol")),
            Err(NOT_A_BUNDLE)
        );
        // Where make-app.sh builds it.
        let built = Path::new("/src/t/target/release/Top Control.app/Contents/MacOS/topcontrol");
        assert_eq!(macos_bundle(built), Err("this is a development build"));
        let moved = Path::new(
            "/private/var/folders/xy/abc/T/AppTranslocation/1234-5678/d/Top Control.app/Contents/MacOS/topcontrol",
        );
        assert_eq!(macos_bundle(moved), Err(TRANSLOCATED));
        assert!(
            Status::Available {
                version: "v9.0.0".into(),
                why: NOT_A_BUNDLE.into()
            }
            .label()
            .contains("Top Control.app")
        );
    }

    /// A fresh, empty directory for one test.
    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("topcontrol-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A directory shaped like an app bundle, its files holding `marker`.
    fn fake_bundle(at: &Path, marker: &str) {
        std::fs::create_dir_all(at.join("Contents/MacOS")).unwrap();
        std::fs::write(at.join("Contents/MacOS/topcontrol"), marker).unwrap();
        std::fs::write(at.join("Contents/Info.plist"), marker).unwrap();
    }

    fn marker(bundle: &Path) -> String {
        std::fs::read_to_string(bundle.join("Contents/MacOS/topcontrol")).unwrap()
    }

    fn names_in(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn bundle_swap_replaces_the_bundle_and_cleanup_deletes_the_old_one() {
        let d = scratch("swap");
        let current = d.join("Top Control.app");
        let staging = d.join(format!("{STAGING_PREFIX}9.9.9"));
        let new = staging.join("new/Top Control.app");
        let aside = staging.join("old.app");
        fake_bundle(&current, "old");
        fake_bundle(&new, "new");
        std::fs::write(d.join("Other.app"), "not ours").unwrap();
        swap_in(&current, &new, &aside).unwrap();
        assert_eq!(marker(&current), "new");
        assert_eq!(marker(&aside), "old");
        assert!(!new.exists());
        // What the next start (or the end of install_bundle) removes.
        std::fs::write(d.join(".topcontrol-update-probe"), "").unwrap();
        remove_staging(&d);
        assert_eq!(names_in(&d), ["Other.app", "Top Control.app"]);
        assert_eq!(marker(&current), "new");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn failed_bundle_swap_puts_the_old_bundle_back() {
        let d = scratch("swap-fail");
        let current = d.join("Top Control.app");
        let aside = d.join(format!("{STAGING_PREFIX}9.9.9/old.app"));
        std::fs::create_dir_all(aside.parent().unwrap()).unwrap();
        fake_bundle(&current, "old");
        // The new bundle is missing, so the second rename fails.
        let missing = d.join("nowhere/Top Control.app");
        let err = swap_in(&current, &missing, &aside).unwrap_err();
        assert!(format!("{err:#}").contains("moving the update"), "{err:#}");
        assert_eq!(marker(&current), "old");
        assert!(!aside.exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn staging_is_kept_when_the_swap_and_its_rollback_both_failed() {
        let d = scratch("staging-keep");
        let bundle = d.join("Top Control.app");
        let staging = d.join(format!("{STAGING_PREFIX}9.9.9"));
        // What a failed rollback leaves: no bundle, the old one aside.
        fake_bundle(&staging.join("old.app"), "old");
        let err =
            finish_staging(&bundle, &staging, Err(anyhow!("both renames failed"))).unwrap_err();
        let msg = format!("{err:#}");
        assert!(
            msg.contains("old.app") && msg.contains("move it back"),
            "{msg}"
        );
        assert_eq!(marker(&staging.join("old.app")), "old");
        // A failure that left the bundle in place cleans up as before.
        fake_bundle(&bundle, "old");
        assert!(finish_staging(&bundle, &staging, Err(anyhow!("codesign"))).is_err());
        assert!(!staging.exists());
        // So does a successful swap.
        fake_bundle(&staging.join("old.app"), "older");
        finish_staging(&bundle, &staging, Ok(())).unwrap();
        assert!(!staging.exists());
        assert_eq!(marker(&bundle), "old");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn swap_replaces_a_stale_leftover() {
        let d = scratch("swap-stale");
        let exe = d.join("topcontrol.exe");
        let old = old_path(&exe);
        assert_eq!(old, d.join("topcontrol.exe.old"));
        std::fs::write(&exe, "running").unwrap();
        std::fs::write(&old, "from an earlier update").unwrap();
        let new = d.join(".topcontrol-9.9.9.new.exe");
        std::fs::write(&new, "new").unwrap();
        swap_in(&exe, &new, &old).unwrap();
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "running");
        // The next start deletes it; a missing one counts as removed.
        assert!(remove_old_exe(&old, 1, Duration::ZERO));
        assert!(!old.exists());
        assert!(remove_old_exe(&old, 1, Duration::ZERO));
        assert_eq!(names_in(&d), ["topcontrol.exe"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Windows semantics the update relies on: a running `.exe` can't be
    /// deleted, but it can be renamed, and the `.old` file goes once that
    /// process exits.
    #[cfg(windows)]
    #[test]
    fn running_exe_is_moved_aside_and_removed_after_it_exits() {
        let d = scratch("win-running");
        let exe = d.join("topcontrol.exe");
        let root = std::env::var_os("SystemRoot")
            .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
        std::fs::copy(root.join(r"System32\PING.EXE"), &exe).unwrap();
        let mut child = std::process::Command::new(&exe)
            .args(["-n", "60", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        assert!(std::fs::remove_file(&exe).is_err(), "deleted a running exe");
        let new = d.join(".topcontrol-9.9.9.new.exe");
        std::fs::write(&new, "new").unwrap();
        let old = old_path(&exe);
        swap_in(&exe, &new, &old).unwrap();
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "new");
        assert!(
            !remove_old_exe(&old, 2, Duration::from_millis(50)),
            "still running"
        );
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(remove_old_exe(&old, 40, Duration::from_millis(100)));
        assert_eq!(names_in(&d), ["topcontrol.exe"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// install_binary on Windows, end to end: the download (a real `.exe`
    /// that prints `topcontrol 9.9.9`, built with rustc) is checked with
    /// `--version`, the running copy is moved aside to `.old`, and no temp
    /// file is left.
    #[cfg(windows)]
    #[test]
    fn windows_install_moves_the_running_exe_aside() {
        let d = scratch("win-install");
        let src = d.join("fake.rs");
        std::fs::write(&src, r#"fn main() { println!("topcontrol 9.9.9"); }"#).unwrap();
        let built = d.join("fake.exe");
        let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
        let ok = std::process::Command::new(rustc)
            .arg(&src)
            .arg("-o")
            .arg(&built)
            .status()
            .unwrap();
        assert!(ok.success(), "rustc failed");
        let data = std::fs::read(&built).unwrap();
        std::fs::remove_dir_all(&d).unwrap();
        std::fs::create_dir_all(&d).unwrap();

        let exe = d.join("topcontrol.exe");
        let root = std::env::var_os("SystemRoot")
            .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
        std::fs::copy(root.join(r"System32\PING.EXE"), &exe).unwrap();
        let mut child = std::process::Command::new(&exe)
            .args(["-n", "60", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let version = semver::Version::new(9, 9, 9);
        // A download that reports the wrong version is refused and removed.
        let wrong = semver::Version::new(9, 9, 8);
        assert!(install_binary(&exe, &data, &wrong).is_err());
        assert_eq!(names_in(&d), ["topcontrol.exe"]);
        install_binary(&exe, &data, &version).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), data);
        assert!(old_path(&exe).exists());
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(remove_old_exe(
            &old_path(&exe),
            40,
            Duration::from_millis(100)
        ));
        assert_eq!(names_in(&d), ["topcontrol.exe"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A real (ad-hoc signed) app bundle whose binary prints
    /// `topcontrol <version>`, like make-app.sh builds.
    #[cfg(target_os = "macos")]
    fn signed_app(at: &Path, version: &str) {
        use std::io::Write as _;
        use std::process::{Command, Stdio};
        std::fs::create_dir_all(at.join("Contents/MacOS")).unwrap();
        std::fs::write(
            at.join("Contents/Info.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>topcontrol</string>
<key>CFBundleIdentifier</key><string>dev.aldis.topcontrol.updatetest</string>
<key>CFBundlePackageType</key><string>APPL</string>
</dict></plist>
"#,
        )
        .unwrap();
        let mut cc = Command::new("cc")
            .args(["-x", "c", "-o"])
            .arg(at.join("Contents/MacOS/topcontrol"))
            .arg("-")
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let src = format!(
            "#include <stdio.h>\nint main(void) {{ puts(\"topcontrol {version}\"); return 0; }}\n"
        );
        cc.stdin.take().unwrap().write_all(src.as_bytes()).unwrap();
        assert!(cc.wait().unwrap().success());
        let ok = Command::new("codesign")
            .args(["--force", "--sign", "-", "--timestamp=none"])
            .arg(at)
            .status()
            .unwrap();
        assert!(ok.success());
    }

    #[cfg(target_os = "macos")]
    fn zip_of(app: &Path, zip: &Path) -> Vec<u8> {
        let ok = std::process::Command::new("ditto")
            .args(["-c", "-k", "--keepParent"])
            .arg(app)
            .arg(zip)
            .status()
            .unwrap();
        assert!(ok.success());
        std::fs::read(zip).unwrap()
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn bundle_update_swaps_in_only_a_signed_bundle_of_that_version() {
        let d = scratch("mac-install");
        let apps = d.join("Applications");
        let current = apps.join("Top Control.app");
        signed_app(&current, "0.0.1");
        let exe = current.join("Contents/MacOS/topcontrol");
        let v = semver::Version::new(9, 9, 9);
        let good = d.join("build/Top Control.app");
        signed_app(&good, "9.9.9");
        let zip = zip_of(&good, &d.join("good.zip"));

        // The wrong version is refused and changes nothing.
        let err = install_bundle(&exe, &zip, &semver::Version::new(9, 9, 8)).unwrap_err();
        assert!(
            err.to_string().contains("did not report version"),
            "{err:#}"
        );
        check_version(&exe, &semver::Version::new(0, 0, 1)).unwrap();
        assert_eq!(names_in(&apps), ["Top Control.app"]);

        // A bundle changed after signing fails codesign.
        let bad = d.join("bad/Top Control.app");
        signed_app(&bad, "9.9.9");
        let plist = bad.join("Contents/Info.plist");
        let text = std::fs::read_to_string(&plist).unwrap();
        std::fs::write(&plist, text.replace("updatetest", "updatetesx")).unwrap();
        let bad_zip = zip_of(&bad, &d.join("bad.zip"));
        let err = install_bundle(&exe, &bad_zip, &v).unwrap_err();
        assert!(format!("{err:#}").contains("code signature"), "{err:#}");
        check_version(&exe, &semver::Version::new(0, 0, 1)).unwrap();
        assert_eq!(names_in(&apps), ["Top Control.app"]);

        // Something that isn't a zip.
        assert!(install_bundle(&exe, b"not a zip", &v).is_err());
        assert_eq!(names_in(&apps), ["Top Control.app"]);

        install_bundle(&exe, &zip, &v).unwrap();
        check_version(&exe, &v).unwrap();
        let ok = std::process::Command::new("codesign")
            .args(["--verify", "--strict"])
            .arg(&current)
            .status()
            .unwrap();
        assert!(ok.success());
        assert_eq!(
            names_in(&apps),
            ["Top Control.app"],
            "staging or old bundle left behind"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn team_id_from_codesign_output() {
        let signed = "Executable=/Applications/Top Control.app/Contents/MacOS/topcontrol\n\
            Identifier=dev.aldis.topcontrol\n\
            Authority=Developer ID Application: Max Aldis (63N2FKR9M9)\n\
            TeamIdentifier=63N2FKR9M9\n";
        assert_eq!(parse_team_id(signed).as_deref(), Some("63N2FKR9M9"));
        assert_eq!(
            parse_team_id("Signature=adhoc\nTeamIdentifier=not set\n"),
            None
        );
        assert_eq!(parse_team_id("Signature=adhoc\n"), None);
    }

    #[test]
    fn updates_must_come_from_the_same_developer() {
        same_developer(None, None).unwrap();
        same_developer(None, Some("63N2FKR9M9")).unwrap();
        same_developer(Some("63N2FKR9M9"), Some("63N2FKR9M9")).unwrap();
        let err = same_developer(Some("63N2FKR9M9"), Some("AAAAAAAAAA")).unwrap_err();
        assert!(err.to_string().contains("AAAAAAAAAA"), "{err}");
        // A signed app never downgrades to an ad-hoc signed update.
        assert!(same_developer(Some("63N2FKR9M9"), None).is_err());
    }

    #[test]
    fn both_signatures_valid() {
        verify_sums(DATA, &sigs(MINISIG, MINISIG2), test_keys(), COMMENT).unwrap();
    }

    #[test]
    fn tampered_list_is_refused() {
        let mut data = DATA.to_vec();
        data[0] ^= 1;
        let s = sigs(MINISIG, MINISIG2);
        let err = verify_sums(&data, &s, test_keys(), COMMENT).unwrap_err();
        assert!(err.to_string().contains("bad Ed25519 signature"), "{err}");
        // With a valid Ed25519 signature out of the way, SLH-DSA refuses it
        // too.
        let err = minisig2::verify(&data, MINISIG2, test_keys().slh_dsa, COMMENT).unwrap_err();
        assert_eq!(err.to_string(), "bad SLH-DSA signature");
    }

    #[test]
    fn each_signature_is_required_on_its_own() {
        let keys = test_keys();
        // A broken SLH-DSA signature fails even with a good Ed25519 one...
        let bad2 = MINISIG2.replace(COMMENT, "v0.0.2 topcontrol-linux-x86_64");
        let err = verify_sums(DATA, &sigs(MINISIG, &bad2), keys, COMMENT).unwrap_err();
        assert_eq!(err.to_string(), "bad SLH-DSA signature");
        // ...and a broken Ed25519 one fails even with a good SLH-DSA one.
        let bad1 = MINISIG.replace(COMMENT, "v0.0.2 topcontrol-linux-x86_64");
        let err = verify_sums(DATA, &sigs(&bad1, MINISIG2), keys, COMMENT).unwrap_err();
        assert!(err.to_string().contains("Ed25519"), "{err}");
        // A missing signature (an empty file) is refused for either.
        assert!(verify_sums(DATA, &sigs("", MINISIG2), keys, COMMENT).is_err());
        assert!(verify_sums(DATA, &sigs(MINISIG, ""), keys, COMMENT).is_err());
        // The signatures swapped round are refused.
        assert!(verify_sums(DATA, &sigs(MINISIG2, MINISIG), keys, COMMENT).is_err());
        // Keys swapped round are refused.
        let swapped = Keys {
            ed25519: keys.slh_dsa,
            slh_dsa: keys.ed25519,
        };
        assert!(verify_sums(DATA, &sigs(MINISIG, MINISIG2), swapped, COMMENT).is_err());
    }

    #[test]
    fn signatures_must_name_this_release_and_the_list() {
        let want = trusted_comment(&semver::Version::new(0, 6, 0));
        assert_eq!(want, "v0.6.0 SHA256SUMS");
        // Valid signatures whose trusted comment is something else, as a
        // signed asset or a list from another release would be.
        let s = sigs(MINISIG, MINISIG2);
        let err = verify_sums(DATA, &s, test_keys(), &want).unwrap_err();
        assert!(err.to_string().contains("signature is for"), "{err}");
    }

    #[test]
    fn wrong_key_id_is_refused() {
        // Real signatures, checked against keys they weren't made with.
        let s = sigs(MINISIG, MINISIG2);
        let mut keys = test_keys();
        keys.slh_dsa = MINISIGN2_PUBLIC_KEY.unwrap();
        let err = verify_sums(DATA, &s, keys, COMMENT).unwrap_err();
        assert_eq!(err.to_string(), "SLH-DSA signature is from another key");
        let mut keys = test_keys();
        keys.ed25519 = MINISIGN_PUBLIC_KEY.unwrap();
        assert!(verify_sums(DATA, &s, keys, COMMENT).is_err());
    }

    #[test]
    fn truncated_slh_dsa_signature_is_refused() {
        let cut = &MINISIG2[..MINISIG2.len() - 200];
        let cut = format!("{cut}\ntrusted comment: {COMMENT}\n");
        let err = verify_sums(DATA, &sigs(MINISIG, &cut), test_keys(), COMMENT).unwrap_err();
        assert!(err.to_string().contains("wrong length"), "{err}");
    }

    #[test]
    fn version_output_must_match_exactly() {
        let v = semver::Version::new(0, 5, 1);
        assert!(reports_version("topcontrol 0.5.1\n", &v));
        assert!(reports_version("topcontrol 0.5.1", &v));
        assert!(reports_version("topcontrol 0.5.1\r\n", &v));
        assert!(!reports_version("topctl 0.5.1\n", &v));
        assert!(!reports_version("topcontrol 10.5.10\n", &v));
        assert!(!reports_version("topcontrol 0.5.1-rc1\n", &v));
        assert!(!reports_version("topcontrol 0.5.1\nextra\n", &v));
        assert!(!reports_version("", &v));
    }

    fn asset(name: &str) -> Asset {
        Asset {
            name: name.into(),
            url: format!("https://api.github.com/assets/{name}"),
            size: 1,
        }
    }

    fn release(tag: &str, names: &[&str]) -> Release {
        Release {
            tag_name: tag.into(),
            assets: names.iter().map(|n| asset(n)).collect(),
        }
    }

    const NAME: &str = "topcontrol-linux-x86_64";
    const FULL: &[&str] = &[
        "topctl-linux-x86_64",
        NAME,
        "topcontrol-windows-x86_64.exe",
        "SHA256SUMS",
        "SHA256SUMS.minisig",
        "SHA256SUMS.minisig2",
    ];

    #[test]
    fn pick_update_newer_release() {
        let cur = semver::Version::new(0, 5, 0);
        let r = release("v0.5.1", FULL);
        let up = pick_update(&r, &cur, NAME).unwrap().expect("newer");
        assert_eq!(up.version, semver::Version::new(0, 5, 1));
        assert_eq!(up.bin.name, NAME);
        assert_eq!(up.sum.name, "SHA256SUMS");
        assert_eq!(up.sig.name, "SHA256SUMS.minisig");
        assert_eq!(up.sig2.name, "SHA256SUMS.minisig2");
    }

    #[test]
    fn pick_update_same_or_older_is_up_to_date() {
        let cur = semver::Version::new(0, 5, 0);
        assert_eq!(
            pick_update(&release("v0.5.0", FULL), &cur, NAME).unwrap(),
            None
        );
        assert_eq!(
            pick_update(&release("v0.4.9", FULL), &cur, NAME).unwrap(),
            None
        );
        // Same or older is up to date even when assets are missing.
        assert_eq!(
            pick_update(&release("v0.5.0", &[]), &cur, NAME).unwrap(),
            None
        );
        // A pre-release of the current version sorts before it.
        assert_eq!(
            pick_update(&release("v0.5.0-rc.1", FULL), &cur, NAME).unwrap(),
            None
        );
    }

    #[test]
    fn pick_update_missing_assets_are_errors() {
        let cur = semver::Version::new(0, 5, 0);
        for missing in [
            NAME,
            "SHA256SUMS",
            "SHA256SUMS.minisig",
            "SHA256SUMS.minisig2",
        ] {
            let names: Vec<&str> = FULL.iter().copied().filter(|n| *n != missing).collect();
            let err = pick_update(&release("v0.6.0", &names), &cur, NAME).unwrap_err();
            assert_eq!(format!("{err}"), format!("v0.6.0 has no {missing}"));
        }
        // The old per-asset files don't stand in for the signed list.
        let old = [
            NAME,
            "topcontrol-linux-x86_64.sha256",
            "topcontrol-linux-x86_64.minisig",
            "topcontrol-linux-x86_64.minisig2",
        ];
        let err = pick_update(&release("v0.6.0", &old), &cur, NAME).unwrap_err();
        assert_eq!(format!("{err}"), "v0.6.0 has no SHA256SUMS");
        // A bad tag is an error too.
        assert!(pick_update(&release("latest", FULL), &cur, NAME).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn install_replaces_only_a_binary_that_reports_the_version() {
        let dir = std::env::temp_dir().join(format!("topcontrol-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("topcontrol");
        std::fs::write(&exe, "old").unwrap();
        let v = semver::Version::new(9, 9, 9);
        let wrong = b"#!/bin/sh\necho topcontrol 9.9.8\n";
        assert!(install_binary(&exe, wrong, &v).is_err());
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "old");
        // A substring match is not enough.
        let similar = b"#!/bin/sh\necho topctl 9.9.9\n";
        assert!(install_binary(&exe, similar, &v).is_err());
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "old");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let right = b"#!/bin/sh\necho topcontrol 9.9.9\n";
        install_binary(&exe, right, &v).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), right);
        let leftovers = std::fs::read_dir(&dir).unwrap().count();
        assert_eq!(leftovers, 1, "temporary file left behind");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Talks to GitHub: `cargo test -p topcontrol live_check -- --ignored`.
    /// While the repo is private (or has no release) this must be a quiet
    /// "no release", not an error.
    #[test]
    #[ignore]
    fn live_check() {
        let seen = std::sync::Mutex::new(Vec::new());
        let r = check_and_install(Path::new("/nonexistent/target/debug/topcontrol"), &|s| {
            seen.lock().unwrap().push(s)
        });
        let seen = seen.into_inner().unwrap();
        eprintln!("{r:?} {seen:?}");
        assert!(!r.unwrap(), "nothing installed");
    }

    #[test]
    fn status_labels() {
        assert_eq!(Status::UpToDate.label(), "Up to date.");
        assert!(
            Status::Available {
                version: "v9.0.0".into(),
                why: "x".into()
            }
            .label()
            .contains("v9.0.0")
        );
        assert_eq!(
            Status::Unsupported.label(),
            "Automatic updates aren't available on this platform."
        );
    }
}
