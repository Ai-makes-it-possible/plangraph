//! The shared cache gives up what no build can use while builds keep running.
use super::*;
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

fn age(path: &Path, hours: u64) {
    let when = SystemTime::now() - Duration::from_secs(hours * 3600);
    for entry in walk(path) {
        fs::File::open(&entry).unwrap().set_modified(when).unwrap();
    }
}

fn walk(path: &Path) -> Vec<PathBuf> {
    let mut all = vec![path.to_path_buf()];
    if path.is_dir() {
        for entry in fs::read_dir(path).unwrap() {
            all.extend(walk(&entry.unwrap().path()));
        }
    }
    all
}

fn unit(cache: &Path, rel: &str, hours: u64) -> PathBuf {
    let dir = cache.join(rel);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("object"), [0u8; 64]).unwrap();
    age(&dir, hours);
    dir
}

fn trim(cache: &Path, building: bool, report: &mut Report) {
    shared_cache_capped(cache, &Guards::default(), building, 0, true, true, report).unwrap();
}

fn flock(file: &fs::File, mode: i32) -> i32 {
    // SAFETY: the file owns the descriptor.
    unsafe { libc::flock(file.as_raw_fd(), mode | libc::LOCK_NB) }
}

/// A running build holds the whole cache busy; what it has not touched for hours still goes.
#[test]
fn a_running_build_does_not_keep_hours_old_cache_state() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("cargo-target");
    let old = unit(&cache, "debug/incremental/crate-old", 10);
    let recent = unit(&cache, "debug/incremental/crate-recent", 2);
    let bin_old = unit(&cache, "policy-bin/aaaa", 12);
    let bin_newer = unit(&cache, "policy-bin/bbbb", 9);
    let mut report = Report::default();
    trim(&cache, true, &mut report);
    assert!(!old.exists(), "{:?}", report.skipped);
    assert!(!bin_old.exists());
    assert!(recent.exists(), "two hours is a build's own state");
    assert!(bin_newer.exists(), "the newest policy binary stays");
    assert_eq!(report.freed_bytes, 128);
    assert!(report.actions.iter().all(|line| line.contains(" bytes=")));
}

/// A process that has the old state as its working directory or a file keeps it.
#[test]
fn a_process_reference_keeps_old_cache_state() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("cargo-target");
    let used = unit(&cache, "debug/incremental/crate-used", 10);
    let free = unit(&cache, "debug/incremental/crate-free", 10);
    let mut child = std::process::Command::new("sleep")
        .arg("60")
        .current_dir(&used)
        .spawn()
        .unwrap();
    let mut report = Report::default();
    trim(&cache, true, &mut report);
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(used.exists());
    assert!(!free.exists(), "{:?}", report.skipped);
}

/// Under a build's cache lease only state whose own compiler lock is free goes.
#[test]
fn under_a_held_lease_only_state_with_a_free_compiler_lock_goes() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("cargo-target");
    let free = unit(&cache, "debug/incremental/crate-free", 10);
    fs::write(free.join("s-1.lock"), b"").unwrap();
    let locked = unit(&cache, "debug/incremental/crate-locked", 10);
    fs::write(locked.join("s-2.lock"), b"").unwrap();
    let unproven = unit(&cache, "debug/incremental/crate-unproven", 10);
    age(&free, 10);
    age(&locked, 10);
    let session = fs::File::open(locked.join("s-2.lock")).unwrap();
    assert_eq!(flock(&session, libc::LOCK_EX), 0);
    let lease = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(tmp.path().join("cargo-target.plangraph-lock"))
        .unwrap();
    for mode in [libc::LOCK_SH, libc::LOCK_EX] {
        assert_eq!(flock(&lease, mode), 0);
        let mut report = Report::default();
        trim(&cache, false, &mut report);
        assert!(locked.exists() && unproven.exists());
        if free.exists() {
            panic!(
                "a free session lock under a held lease is no use: {:?}",
                report.skipped
            );
        }
        // Put the removed one back for the next lease mode.
        fs::create_dir_all(&free).unwrap();
        fs::write(free.join("object"), [0u8; 64]).unwrap();
        fs::write(free.join("s-1.lock"), b"").unwrap();
        age(&free, 10);
        assert_eq!(flock(&lease, libc::LOCK_UN), 0);
    }
}

/// A real `cargo build` keeps running in the shared folder while the trim takes the old state
/// beside it: the build ends green and the fresh state stays. Run on a build host:
/// `cargo test -p pg-worker-core --lib -- --ignored a_real_build_survives`.
#[test]
#[ignore = "runs a real cargo build for several seconds"]
fn a_real_build_survives_the_trim_of_old_state_beside_it() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let project = root.join("proof");
    fs::create_dir_all(project.join("src")).unwrap();
    fs::write(
        project.join("Cargo.toml"),
        "[package]\nname = \"proof\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(project.join("src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(
        project.join("build.rs"),
        "fn main() { std::thread::sleep(std::time::Duration::from_secs(10)); }\n",
    )
    .unwrap();
    let target = root.join("cargo-target");
    let old_session = unit(&target, "debug/incremental/crate-old", 10);
    let fresh_session = unit(&target, "debug/incremental/crate-fresh", 0);
    let old_bin = unit(&target, "policy-bin/aaaa", 12);
    let new_bin = unit(&target, "policy-bin/bbbb", 1);
    let mut build = std::process::Command::new("cargo")
        .args(["build", "--offline", "--manifest-path"])
        .arg(project.join("Cargo.toml"))
        .env("CARGO_TARGET_DIR", &target)
        .env("CARGO_INCREMENTAL", "1")
        .env_remove("RUSTC_WRAPPER")
        .env_remove("CARGO_BUILD_RUSTC_WRAPPER")
        .spawn()
        .unwrap();
    // The build script runs for ten seconds: wait until it has started.
    let started = std::time::Instant::now();
    while !target.join("debug/build").is_dir() {
        assert!(started.elapsed() < Duration::from_secs(120), "no build");
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_secs(2));
    assert!(build.try_wait().unwrap().is_none(), "the build ended early");
    let mut report = Report::default();
    shared_cache_capped(
        &target,
        &Guards::default(),
        true,
        0,
        true,
        true,
        &mut report,
    )
    .unwrap();
    assert!(build.try_wait().unwrap().is_none(), "the build ended early");
    assert!(build.wait().unwrap().success(), "{report:?}");
    assert!(!old_session.exists() && !old_bin.exists(), "{report:?}");
    assert!(fresh_session.exists() && new_bin.exists(), "{report:?}");
    assert!(target.join("debug/proof").is_file());
    assert!(report.freed_bytes >= 128, "{report:?}");
}
