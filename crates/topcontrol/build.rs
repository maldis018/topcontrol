use std::path::{Path, PathBuf};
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
/// source is not this workspace's own git checkout (a crate or source
/// tarball, even one unpacked inside some other git work tree) or git is
/// missing.
fn git_sha() {
    let manifest =
        PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let git = |args: &[&str]| {
        Command::new("git")
            .arg("-C")
            .arg(&manifest)
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
    };
    // This crate is `crates/topcontrol`, so the workspace root is two
    // levels up. A work tree whose top is anywhere else belongs to some
    // other repository, and its HEAD says nothing about this source.
    let ours = manifest
        .parent()
        .and_then(Path::parent)
        .and_then(|root| root.canonicalize().ok())
        .zip(
            git(&["rev-parse", "--show-toplevel"])
                .and_then(|top| Path::new(&top).canonicalize().ok()),
        )
        .is_some_and(|(root, top)| root == top);
    let sha = if ours {
        git(&["rev-parse", "--short=7", "HEAD"]).unwrap_or_default()
    } else {
        String::new()
    };
    println!("cargo:rustc-env=TOPCONTROL_GIT_SHA={sha}");
    println!("cargo:rerun-if-changed=ui");
    println!("cargo:rerun-if-changed=build.rs");
    if !ours {
        return;
    }
    // Rebuild when HEAD moves: HEAD itself (a checkout), the branch it
    // names (a commit) and packed-refs (a gc). Paths come from git, as a
    // worktree keeps them outside `.git`. Only paths that exist: cargo
    // treats a missing one as always changed, so every build would rerun
    // this script. A branch that lives only in packed-refs has no file of
    // its own; watch the nearest folder above it (within `refs/heads`)
    // instead, which changes when the next commit writes the branch's file.
    let path = |name: &str| git(&["rev-parse", "--path-format=absolute", "--git-path", name]);
    for name in ["HEAD", "packed-refs"] {
        if let Some(p) = path(name).filter(|p| Path::new(p).exists()) {
            println!("cargo:rerun-if-changed={p}");
        }
    }
    if let Some(branch) = git(&["symbolic-ref", "-q", "HEAD"])
        && let Some(file) = path(&branch)
        && let Some(heads) = path("refs/heads")
        && let Some(found) = Path::new(&file)
            .ancestors()
            .take_while(|p| p.starts_with(&heads))
            .find(|p| p.exists())
    {
        println!("cargo:rerun-if-changed={}", found.display());
    }
}
