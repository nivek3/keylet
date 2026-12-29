//! Embed the checked-out revision in the app and its command-line helper.
use std::path::Path;
use vergen_gitcl::{Emitter, Gitcl};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let git = Gitcl::builder().sha(true).build();
    let mut emitter = Emitter::default();
    if emitter.fail_on_error().add_instructions(&git).is_err() {
        println!("cargo::rustc-env=VERGEN_GIT_SHA=unknown");
        return Ok(());
    }

    // In a linked worktree vergen only watches HEAD. Its reflog changes on each commit.
    if let [head] = emitter.cargo_rerun_if_changed().as_slice() {
        let log = Path::new(head).with_file_name("logs/HEAD");
        if log.is_file() {
            println!("cargo::rerun-if-changed={}", log.display());
        }
    }
    emitter.emit()?;
    Ok(())
}
