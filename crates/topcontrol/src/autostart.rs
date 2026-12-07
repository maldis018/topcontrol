//! Start at login. On by default (`Prefs::autostart`).
//!
//! - Linux: an XDG autostart entry, `<config dir>/autostart/dev.aldis.topcontrol.desktop`
//!   (`~/.config/autostart/...`), that runs this binary with `--hidden`.
//! - macOS: a per-user LaunchAgent, `~/Library/LaunchAgents/dev.aldis.topcontrol.plist`,
//!   that runs this binary with `--hidden` (RunAtLoad, no KeepAlive). launchd
//!   reads that folder at login, so nothing is loaded with `launchctl` now:
//!   loading it would start a second copy at once, and removing the file is
//!   enough to stop the next login from starting one. `SMAppService` would
//!   need Objective-C calls, which this crate keeps out (`unsafe_code = "deny"`).
//! - Windows: the value `Top Control` under
//!   `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, set to
//!   `"<this binary>" --hidden`.
//!
//! The entry names the binary that is running. [`sync`] runs at startup and
//! whenever the setting changes, so the first run with the default creates
//! the entry, turning it off removes it, and starting a moved copy once points
//! the entry at the new place.

use std::path::Path;

use anyhow::Result;
use tracing::info;

/// What [`sync`] did. `Written` and `Removed` carry where the entry is (a
/// file path, or the registry value on Windows), for the log.
// Written, Removed and Unchanged come from the supported platforms only.
#[cfg_attr(
    not(any(target_os = "linux", target_os = "macos", windows)),
    allow(dead_code)
)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Written(String),
    Removed(String),
    Unchanged,
    /// Left alone: the binary is a development build inside a cargo
    /// `target` directory, which would break once rebuilt or cleaned.
    SkippedDevBuild,
    /// No login item on this platform.
    #[cfg_attr(
        any(target_os = "linux", target_os = "macos", windows),
        allow(dead_code)
    )]
    Unsupported,
}

/// Make the platform's login item match `enabled` for binary `exe`.
pub fn sync(enabled: bool, exe: &Path) -> Result<Outcome> {
    if enabled && crate::devbuild::is_dev_build(exe) {
        return Ok(Outcome::SkippedDevBuild);
    }
    let out = platform::sync(enabled, exe)?;
    match &out {
        Outcome::Written(at) => info!(%at, "autostart entry written"),
        Outcome::Removed(at) => info!(%at, "autostart entry removed"),
        _ => {}
    }
    Ok(out)
}

/// Quote one argument for a desktop entry's `Exec` key (Desktop Entry
/// Specification, "The Exec key").
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn exec_quote(arg: &str) -> String {
    let plain = arg
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._-+,:@".contains(c));
    if plain {
        return arg.to_owned();
    }
    let mut s = String::from('"');
    for c in arg.chars() {
        if matches!(c, '"' | '`' | '$' | '\\') {
            s.push('\\');
        }
        s.push(c);
    }
    s.push('"');
    // `%` is a field code even inside quotes and must be doubled.
    s.replace('%', "%%")
}

/// The autostart entry for `exe`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn desktop_entry(exe: &Path) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name={name}\n\
         Comment=Unofficial control app for TOPPING DACs (starts in the tray)\n\
         Exec={exec} --hidden\n\
         Icon={id}\n\
         Terminal=false\n\
         X-GNOME-Autostart-enabled=true\n\
         X-KDE-autostart-after=panel\n",
        name = crate::APP_NAME,
        exec = exec_quote(&exe.to_string_lossy()),
        id = crate::APP_ID,
    )
}

/// The text that escapes `s` inside a plist `<string>` (XML character data,
/// safe in attribute values too).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

/// The LaunchAgent for `exe`. No KeepAlive: quitting the app keeps it
/// quit. `ProcessType` `Interactive` gives it the resource limits of an app
/// the user opened rather than launchd's default for background jobs.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn launch_agent(exe: &Path) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n\
         <dict>\n\
         \x20 <key>Label</key>\n\
         \x20 <string>{id}</string>\n\
         \x20 <key>ProgramArguments</key>\n\
         \x20 <array>\n\
         \x20   <string>{exe}</string>\n\
         \x20   <string>--hidden</string>\n\
         \x20 </array>\n\
         \x20 <key>RunAtLoad</key>\n\
         \x20 <true/>\n\
         \x20 <key>ProcessType</key>\n\
         \x20 <string>Interactive</string>\n\
         </dict>\n\
         </plist>\n",
        id = xml_escape(crate::APP_ID),
        exe = xml_escape(&exe.to_string_lossy()),
    )
}

/// The Run value for `exe`: the path in double quotes (Windows paths can't
/// contain `"`), then `--hidden`. A verbatim `\\?\` prefix, which
/// `canonicalize` adds, is dropped: the shell starts Run entries with an
/// ordinary command line.
#[cfg_attr(not(windows), allow(dead_code))]
fn run_value(exe: &Path) -> String {
    let p = exe.to_string_lossy();
    let p = match p.strip_prefix(r"\\?\") {
        Some(rest) => match rest.strip_prefix(r"UNC\") {
            Some(unc) => format!(r"\\{unc}"),
            None => rest.to_owned(),
        },
        None => p.into_owned(),
    };
    format!("\"{p}\" --hidden")
}

/// Login entries that are a file (Linux and macOS).
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod files {
    use super::*;
    use anyhow::Context;

    /// Write `content` to `path` (atomically, only if it differs), or remove
    /// `path` when `content` is `None`.
    pub fn write_or_remove(path: &Path, content: Option<String>) -> Result<Outcome> {
        let at = path.display().to_string();
        match content {
            Some(text) => {
                if std::fs::read_to_string(path).is_ok_and(|old| old == text) {
                    return Ok(Outcome::Unchanged);
                }
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir)
                        .with_context(|| format!("creating {}", dir.display()))?;
                }
                let mut name = path.file_name().unwrap_or_default().to_os_string();
                name.push(".tmp");
                let tmp = path.with_file_name(name);
                std::fs::write(&tmp, text).with_context(|| format!("writing {}", tmp.display()))?;
                // launchd ignores an agent that is group or world writable,
                // which a umask of 002 would make it.
                #[cfg(target_os = "macos")]
                {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644))
                        .with_context(|| format!("setting the mode of {}", tmp.display()))?;
                }
                std::fs::rename(&tmp, path).with_context(|| format!("writing {at}"))?;
                Ok(Outcome::Written(at))
            }
            None => match std::fs::remove_file(path) {
                Ok(()) => Ok(Outcome::Removed(at)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Outcome::Unchanged),
                Err(e) => Err(e).with_context(|| format!("removing {at}")),
            },
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use anyhow::Context;
    use std::path::PathBuf;

    pub fn entry_path() -> Option<PathBuf> {
        dirs::config_dir().map(|d| {
            d.join("autostart")
                .join(format!("{}.desktop", crate::APP_ID))
        })
    }

    pub fn sync(enabled: bool, exe: &Path) -> Result<Outcome> {
        let path = entry_path().context("no config directory")?;
        files::write_or_remove(&path, enabled.then(|| desktop_entry(exe)))
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use anyhow::{Context, bail};
    use std::path::PathBuf;

    pub fn entry_path() -> Option<PathBuf> {
        dirs::home_dir().map(|h| {
            h.join("Library")
                .join("LaunchAgents")
                .join(format!("{}.plist", crate::APP_ID))
        })
    }

    pub fn sync(enabled: bool, exe: &Path) -> Result<Outcome> {
        let path = entry_path().context("no home directory")?;
        if enabled && is_translocated(exe) {
            bail!(
                "macOS is running this copy from a temporary place. Move Top Control \
                 to Applications and open it from there."
            );
        }
        files::write_or_remove(&path, enabled.then(|| launch_agent(exe)))
    }

    /// True when Gatekeeper runs a quarantined app from a randomized
    /// read-only copy (App Translocation); that path is gone after a restart.
    pub fn is_translocated(exe: &Path) -> bool {
        exe.components()
            .any(|c| c.as_os_str() == "AppTranslocation")
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use anyhow::Context;

    /// Under `HKEY_CURRENT_USER`.
    pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

    /// `HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND)`: no such value.
    const NOT_FOUND: i32 = 0x8007_0002_u32 as i32;

    pub fn sync(enabled: bool, exe: &Path) -> Result<Outcome> {
        set_or_remove(RUN_KEY, crate::APP_NAME, enabled.then(|| run_value(exe)))
    }

    /// Set the string value `name` under `HKCU\<key>` to `value` (only if it
    /// differs), or remove it when `value` is `None`.
    pub fn set_or_remove(key: &str, name: &str, value: Option<String>) -> Result<Outcome> {
        let at = format!(r"HKCU\{key}\{name}");
        let k = windows_registry::CURRENT_USER
            .create(key)
            .with_context(|| format!(r"opening HKCU\{key}"))?;
        match value {
            Some(v) => {
                if k.get_string(name).is_ok_and(|old| old == v) {
                    return Ok(Outcome::Unchanged);
                }
                k.set_string(name, &v)
                    .with_context(|| format!("writing {at}"))?;
                Ok(Outcome::Written(at))
            }
            None => match k.remove_value(name) {
                Ok(()) => Ok(Outcome::Removed(at)),
                Err(e) if e.code().0 == NOT_FOUND => Ok(Outcome::Unchanged),
                Err(e) => Err(e).with_context(|| format!("removing {at}")),
            },
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod platform {
    use super::*;

    pub fn sync(_enabled: bool, _exe: &Path) -> Result<Outcome> {
        Ok(Outcome::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dev_build_never_writes_a_login_item() {
        // Returns before touching the platform, so this writes nothing.
        for exe in [
            "/src/t/target/debug/topcontrol",
            "/src/t/target/release/Top Control.app/Contents/MacOS/topcontrol",
        ] {
            assert_eq!(
                sync(true, Path::new(exe)).unwrap(),
                Outcome::SkippedDevBuild,
                "{exe}"
            );
        }
    }

    #[test]
    fn exec_quoting() {
        assert_eq!(exec_quote("/opt/bin/topcontrol"), "/opt/bin/topcontrol");
        assert_eq!(
            exec_quote("/opt/my apps/top$control"),
            r#""/opt/my apps/top\$control""#
        );
        assert_eq!(exec_quote("/opt/100%/x"), r#""/opt/100%%/x""#);
    }

    #[test]
    fn entry_runs_hidden() {
        let e = desktop_entry(Path::new("/opt/bin/topcontrol"));
        assert!(e.contains("\nExec=/opt/bin/topcontrol --hidden\n"));
        assert!(e.starts_with("[Desktop Entry]\n"));
    }

    #[test]
    fn xml_escaping() {
        assert_eq!(
            xml_escape("/Applications/Top Control.app"),
            "/Applications/Top Control.app"
        );
        assert_eq!(
            xml_escape(r#"/a&b/<c>/"d"/'e'"#),
            "/a&amp;b/&lt;c&gt;/&quot;d&quot;/&apos;e&apos;"
        );
    }

    #[test]
    fn launch_agent_runs_hidden() {
        let a = launch_agent(Path::new(
            "/Applications/Top Control.app/Contents/MacOS/topcontrol",
        ));
        assert!(a.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist "));
        assert!(a.contains("<key>Label</key>\n  <string>dev.aldis.topcontrol</string>\n"));
        assert!(a.contains(
            "<array>\n    <string>/Applications/Top Control.app/Contents/MacOS/topcontrol</string>\n    \
             <string>--hidden</string>\n  </array>\n"
        ));
        assert!(a.contains("<key>RunAtLoad</key>\n  <true/>\n"));
        assert!(!a.contains("KeepAlive"));
        assert!(a.ends_with("</dict>\n</plist>\n"));
    }

    #[test]
    fn launch_agent_escapes_the_path() {
        let a = launch_agent(Path::new(
            "/Users/me/A & B <x>/Top Control.app/Contents/MacOS/topcontrol",
        ));
        assert!(a.contains(
            "<string>/Users/me/A &amp; B &lt;x&gt;/Top Control.app/Contents/MacOS/topcontrol</string>"
        ));
    }

    #[test]
    fn run_value_quotes_the_path() {
        assert_eq!(
            run_value(Path::new(r"C:\Program Files\Top Control\topcontrol.exe")),
            r#""C:\Program Files\Top Control\topcontrol.exe" --hidden"#
        );
        assert_eq!(
            run_value(Path::new(
                r"\\?\C:\Users\Me\AppData\Local\Top Control\topcontrol.exe"
            )),
            r#""C:\Users\Me\AppData\Local\Top Control\topcontrol.exe" --hidden"#
        );
        assert_eq!(
            run_value(Path::new(r"\\?\UNC\server\share\topcontrol.exe")),
            r#""\\server\share\topcontrol.exe" --hidden"#
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn write_then_remove() {
        let dir = std::env::temp_dir().join(format!("topcontrol-autostart-{}", std::process::id()));
        let path = dir.join("autostart").join("x.desktop");
        let at = path.display().to_string();
        let w = files::write_or_remove(&path, Some("a".into())).unwrap();
        assert_eq!(w, Outcome::Written(at.clone()));
        assert!(!dir.join("autostart").join("x.desktop.tmp").exists());
        assert_eq!(
            files::write_or_remove(&path, Some("a".into())).unwrap(),
            Outcome::Unchanged
        );
        assert_eq!(
            files::write_or_remove(&path, Some("b".into())).unwrap(),
            Outcome::Written(at.clone())
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "b");
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o644);
        }
        assert_eq!(
            files::write_or_remove(&path, None).unwrap(),
            Outcome::Removed(at)
        );
        assert_eq!(
            files::write_or_remove(&path, None).unwrap(),
            Outcome::Unchanged
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_entry_path_and_translocation() {
        let p = platform::entry_path().unwrap();
        assert!(p.ends_with("Library/LaunchAgents/dev.aldis.topcontrol.plist"));
        assert!(platform::is_translocated(Path::new(
            "/private/var/folders/xy/T/AppTranslocation/1234-ABCD/d/Top Control.app/Contents/MacOS/topcontrol"
        )));
        assert!(!platform::is_translocated(Path::new(
            "/Applications/Top Control.app/Contents/MacOS/topcontrol"
        )));
    }

    /// Uses a throwaway key under `HKCU\Software`, never the real Run key.
    #[cfg(windows)]
    #[test]
    fn registry_set_then_remove() {
        let key = format!(r"Software\dev.aldis.topcontrol-test-{}", std::process::id());
        let at = format!(r"HKCU\{key}\Top Control");
        let v = run_value(Path::new(r"C:\Program Files\Top Control\topcontrol.exe"));
        let set = |v: Option<String>| platform::set_or_remove(&key, "Top Control", v).unwrap();
        assert_eq!(set(Some(v.clone())), Outcome::Written(at.clone()));
        assert_eq!(set(Some(v.clone())), Outcome::Unchanged);
        assert_eq!(
            windows_registry::CURRENT_USER
                .open(&key)
                .unwrap()
                .get_string("Top Control")
                .unwrap(),
            v
        );
        assert_eq!(set(Some("other".into())), Outcome::Written(at.clone()));
        assert_eq!(set(None), Outcome::Removed(at));
        assert_eq!(set(None), Outcome::Unchanged);
        windows_registry::CURRENT_USER.remove_tree(&key).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn windows_run_key() {
        assert_eq!(
            platform::RUN_KEY,
            r"Software\Microsoft\Windows\CurrentVersion\Run"
        );
    }
}
