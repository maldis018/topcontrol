use std::process::Command;

use embed_manifest::manifest::AssemblyIdentity;
use embed_manifest::{embed_manifest, empty_manifest};

fn main() {
    slint_build::compile("ui/app.slint").expect("compile ui/app.slint");
    git_sha();
    // Windows: a manifest with only the Common Controls 6 dependency, which
    // TaskDialog needs for the jump-limit alert's own button labels
    // (alert.rs). Everything else stays as it was without a manifest
    // (winit still sets DPI awareness at run time).
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let manifest =
            empty_manifest()
                .name("dev.aldis.topcontrol")
                .dependency(AssemblyIdentity::new(
                    "Microsoft.Windows.Common-Controls",
                    [6, 0, 0, 0],
                    0x6595_b641_44cc_f1df,
                ));
        embed_manifest(manifest).expect("embed the Windows manifest");
    }
}

/// Sets `TOPCONTROL_GIT_SHA` to the commit being built, in the 7-character
/// short form, for the version the settings window shows. Empty when the
/// source is not a git checkout (a crate tarball) or git is missing.
fn git_sha() {
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
    };
    let sha = git(&["rev-parse", "--short=7", "HEAD"]).unwrap_or_default();
    println!("cargo:rustc-env=TOPCONTROL_GIT_SHA={sha}");
    // Rebuild when HEAD moves: HEAD itself (a checkout), the branch it
    // names (a commit) and packed-refs (a gc). Paths come from git, as a
    // worktree keeps them outside `.git`.
    let mut watch = vec!["HEAD".to_owned(), "packed-refs".to_owned()];
    if let Some(branch) = git(&["symbolic-ref", "-q", "HEAD"]) {
        watch.push(branch);
    }
    for name in watch {
        if let Some(path) = git(&["rev-parse", "--path-format=absolute", "--git-path", &name]) {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    println!("cargo:rerun-if-changed=ui");
    println!("cargo:rerun-if-changed=build.rs");
}
