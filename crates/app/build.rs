//! Embed the checked-out revision in the app and its command-line helper.
use std::{path::Path, process::Command};

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8(output.stdout).ok()?.trim().to_owned())
}

fn revision() -> Option<String> {
    // An unpacked source archive may be inside an unrelated repository.
    if !Path::new("../../.git").exists() {
        return None;
    }
    // HEAD changes on checkout, but a commit updates only the branch ref.
    // Ask Git for both paths so linked worktrees work too.
    let head = git(&["rev-parse", "--git-path", "HEAD"])?;
    println!("cargo::rerun-if-changed={head}");
    if let Some(branch) = git(&["symbolic-ref", "-q", "HEAD"]) {
        let path = git(&["rev-parse", "--git-path", &branch])?;
        println!("cargo::rerun-if-changed={path}");
    }
    git(&["rev-parse", "--verify", "--short", "HEAD"])
}

fn main() {
    let commit = revision().unwrap_or_else(|| "unknown".into());
    println!("cargo::rustc-env=KEYLET_COMMIT={commit}");
}
