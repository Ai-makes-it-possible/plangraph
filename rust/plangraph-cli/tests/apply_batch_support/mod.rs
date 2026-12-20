use std::path::{Path, PathBuf};
use std::process::Command;
use std::{fs, os::unix::fs::symlink};

/// Run Git against a test repository with a fixture-only commit identity.
pub fn git(cwd: &Path, args: &[&str]) -> String {
    let mut cmd = Command::new("git");
    pg_worker_core::host_command::isolate_git(&mut cmd);
    let output = cmd
        .current_dir(cwd)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Fixture")
        .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
        .env("GIT_COMMITTER_NAME", "Fixture")
        .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Clone a private main branch so a dry run can fetch without consulting the real origin.
pub fn fixed_checkout(root: &Path) -> PathBuf {
    let origin = root.join("origin");
    fs::create_dir(&origin).unwrap();
    git(&origin, &["init", "-b", "main"]);
    git(&origin, &["commit", "--allow-empty", "-m", "initial"]);
    git(root, &["clone", "origin", "checkout"]);
    let checkout = root.join("checkout");
    attach_policy(&checkout);
    checkout
}

/// Attach the actual Keeper policy and install the batch script in the test checkout.
fn attach_policy(checkout: &Path) {
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    symlink(source.join("src"), checkout.join("src")).unwrap();
    fs::create_dir(checkout.join("tools")).unwrap();
    for file in [
        "apply_batch.py",
        "apply_batch_atomic.py",
        "apply_batch_transport.py",
    ] {
        let relative = Path::new("tools").join(file);
        fs::write(
            checkout.join(&relative),
            fs::read(source.join(relative)).unwrap(),
        )
        .unwrap();
    }
}
