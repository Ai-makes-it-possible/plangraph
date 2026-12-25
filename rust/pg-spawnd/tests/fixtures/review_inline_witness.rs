//! A fixture reviewer: it records where the spawner started it, then answers with a passing frame.
//! The test compiles it with the witness path and the frame built in.

use std::{io::Read, process::Command};

/// Whether git succeeded in this directory, and what it printed.
fn git(args: &[&str]) -> (bool, String) {
    let output = Command::new("git").args(args).output().expect("git runs");
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (output.status.success(), text)
}

fn main() {
    std::io::stdin()
        .read_to_end(&mut Vec::new())
        .expect("the prompt arrives on stdin");
    let cwd = std::env::current_dir()
        .and_then(std::fs::canonicalize)
        .expect("the working directory resolves");
    let (read, head) = git(&["rev-parse", "HEAD"]);
    let (on_branch, _) = git(&["symbolic-ref", "-q", "HEAD"]);
    let (listed, remotes) = git(&["remote"]);
    let report = format!(
        "{}\n{}\n{}\n{}\n",
        cwd.display(),
        if read { head.as_str() } else { "unreadable" },
        if on_branch { "branch" } else { "detached" },
        if listed { remotes.as_str() } else { "unreadable" },
    );
    std::fs::write(env!("WITNESS_OUT"), report).expect("the witness file is writable");
    println!("{}", env!("WITNESS_FRAME"));
}
