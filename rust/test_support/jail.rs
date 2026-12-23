//! Whether a bubblewrap jail starts on this host, asked by every test that needs one.

/// A job that sets `RUST_ARCHIVE_ROOT` promises bubblewrap, so there a jail that does not start
/// fails the test. Elsewhere the test says why and ends.
pub fn jail_starts() -> bool {
    let probe = std::process::Command::new("/usr/bin/bwrap")
        .args(["--unshare-user", "--unshare-pid", "--unshare-ipc"])
        .args(["--unshare-net", "--die-with-parent", "--ro-bind", "/", "/"])
        .args(["--proc", "/proc", "--dev", "/dev", "--", "/usr/bin/true"])
        .output();
    let reason = match probe {
        Ok(output) if output.status.success() => return true,
        Ok(output) => String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        Err(error) => format!("/usr/bin/bwrap: {}", error.kind()),
    };
    assert!(
        std::env::var_os("RUST_ARCHIVE_ROOT").is_none(),
        "RUST_ARCHIVE_ROOT promises bubblewrap, but no jail starts: {reason}"
    );
    eprintln!("skipped, no jail starts here: {reason}");
    false
}
