//! Where this binary runs from: whether it is a cargo build output (which
//! neither autostart nor the updater may point at or replace) and which app
//! bundle it is in (macOS).

use std::path::Path;

/// True when `exe` is a cargo build output: directly in
/// `target/<debug|release>/` or `target/<triple>/<debug|release>/`, or in
/// `examples/` under one of those. A `<triple>` has at least one `-`
/// (`x86_64-unknown-linux-gnu`), so `/srv/target/x/release/topcontrol` is not
/// a dev build. A binary inside an app bundle counts by where the bundle is,
/// so `target/release/Top Control.app/Contents/MacOS/topcontrol` (where
/// `make-app.sh` builds it) is a dev build too. A false positive would
/// silently turn off both autostart and updates, so nothing looser counts.
pub fn is_dev_build(exe: &Path) -> bool {
    let exe = bundle_of(exe).unwrap_or(exe);
    let parts: Vec<String> = exe
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    // The directories between `target` and the binary (or bundle) itself.
    let Some((_file, dirs)) = parts.split_last() else {
        return false;
    };
    let profile = |p: &str| p == "debug" || p == "release";
    let triple = |p: &str| p.contains('-');
    (0..dirs.len()).any(|i| {
        if dirs[i] != "target" {
            return false;
        }
        let rest: Vec<&str> = dirs[i + 1..].iter().map(String::as_str).collect();
        match rest.as_slice() {
            [p] | [p, "examples"] => profile(p),
            [t, p] | [t, p, "examples"] => triple(t) && profile(p),
            _ => false,
        }
    })
}

/// The app bundle `exe` runs from (`<bundle>.app/Contents/MacOS/<exe>`).
pub fn bundle_of(exe: &Path) -> Option<&Path> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    let is_app = bundle.extension().is_some_and(|e| e == "app");
    (macos.file_name()? == "MacOS" && contents.file_name()? == "Contents" && is_app)
        .then_some(bundle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_builds_are_recognized() {
        for p in [
            "/src/topcontrol/target/debug/topcontrol",
            "/src/t/target/x86_64-unknown-linux-gnu/release/topcontrol",
            "/src/t/target/release/examples/topcontrol",
            "/src/t/target/aarch64-apple-darwin/debug/examples/topcontrol",
            "target/debug/topcontrol",
            // make-app.sh's bundle, by where the bundle is.
            "/src/t/target/release/Top Control.app/Contents/MacOS/topcontrol",
            "/src/t/target/aarch64-apple-darwin/debug/Top Control.app/Contents/MacOS/topcontrol",
        ] {
            assert!(is_dev_build(Path::new(p)), "{p}");
        }
    }

    #[test]
    fn installed_binaries_are_not_dev_builds() {
        for p in [
            "/opt/apps/bin/topcontrol",
            "/opt/release/bin/topcontrol",
            "/opt/release/bin",
            // Not a target triple.
            "/srv/target/x/release/topcontrol",
            // Deeper than a cargo profile directory.
            "/srv/target/release/bin/topcontrol",
            "/home/u/target/debug/deps/x/topcontrol",
            // `target` and a profile name, but not adjacent.
            "/target/apps/debug/x/topcontrol",
            "/srv/release/target/topcontrol",
            "/usr/bin/topcontrol",
            "/Applications/Top Control.app/Contents/MacOS/topcontrol",
            // A bundle copied somewhere deeper under target/ is not where
            // make-app.sh leaves it.
            "/src/t/target/release/out/Top Control.app/Contents/MacOS/topcontrol",
            "topcontrol",
            "",
        ] {
            assert!(!is_dev_build(Path::new(p)), "{p}");
        }
    }

    #[test]
    fn bundle_of_finds_the_app_bundle() {
        let exe = Path::new("/Applications/Top Control.app/Contents/MacOS/topcontrol");
        assert_eq!(
            bundle_of(exe),
            Some(Path::new("/Applications/Top Control.app"))
        );
        // A renamed bundle is still the bundle.
        let exe = Path::new("/Users/me/Apps/TC.app/Contents/MacOS/topcontrol");
        assert_eq!(bundle_of(exe), Some(Path::new("/Users/me/Apps/TC.app")));
        for exe in [
            "/usr/local/bin/topcontrol",
            "/Applications/Top Control/Contents/MacOS/topcontrol",
            "/Applications/Top Control.app/Contents/topcontrol",
            "/Applications/Top Control.app/MacOS/topcontrol",
            "/Applications/Top Control.app/Contents/Resources/topcontrol",
            "Contents/MacOS/topcontrol",
            "topcontrol",
            "/",
        ] {
            assert_eq!(bundle_of(Path::new(exe)), None, "{exe}");
        }
    }
}
