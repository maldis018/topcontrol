use std::process::Command;

fn main() {
    slint_build::compile("ui/app.slint").expect("compile ui/app.slint");
    git_sha();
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
