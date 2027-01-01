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

fn identified(cache: &Path) {
    fs::write(
        cache.join(".rustc_info.json"),
        br#"{"rustc_fingerprint":1}"#,
    )
    .unwrap();
}

fn trim_checked(
    cache: &Path,
    identified: bool,
    before: &mut dyn FnMut(&Path),
    report: &mut Report,
) -> io::Result<()> {
    stale::trim_unused_with(
        cache,
        &Guards::default(),
        0,
        true,
        true,
        identified,
        before,
        report,
    )
}

fn held_lease(tmp: &Path) -> fs::File {
    let lease = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(tmp.join("cargo-target.plangraph-lock"))
        .unwrap();
    assert_eq!(flock(&lease, libc::LOCK_SH), 0);
    lease
}

/// A build that touches an entry after the scan keeps it.
#[test]
fn an_entry_touched_after_the_scan_is_kept() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("cargo-target");
    let entry = unit(&cache, "debug/incremental/crate-old", 10);
    let mut report = Report::default();
    trim_checked(
        &cache,
        false,
        &mut |path| fs::write(path.join("object"), [1u8; 64]).unwrap(),
        &mut report,
    )
    .unwrap();
    assert!(entry.exists(), "{report:?}");
}

/// A process that takes an entry after the scan keeps it.
#[test]
fn an_entry_a_process_takes_after_the_scan_is_kept() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("cargo-target");
    let entry = unit(&cache, "debug/incremental/crate-old", 10);
    let mut child = None;
    let mut report = Report::default();
    trim_checked(
        &cache,
        false,
        &mut |path| {
            child = Some(
                std::process::Command::new("sleep")
                    .arg("60")
                    .current_dir(path)
                    .spawn()
                    .unwrap(),
            )
        },
        &mut report,
    )
    .unwrap();
    let mut child = child.unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(entry.exists(), "{report:?}");
}

/// Under a lease another build holds, a policy binary has no lock to prove it free: it stays.
#[test]
fn under_a_held_lease_old_policy_binaries_stay() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("cargo-target");
    let old = unit(&cache, "policy-bin/aaaa", 12);
    let newer = unit(&cache, "policy-bin/bbbb", 9);
    let _lease = held_lease(tmp.path());
    let mut report = Report::default();
    trim(&cache, false, &mut report);
    assert!(old.exists() && newer.exists(), "{report:?}");
}

/// Under a held lease an entry with no lock file is unproven and says so; a lock below the
/// second level counts.
#[test]
fn under_a_held_lease_the_lock_proof_reaches_deep_and_absence_is_reported() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("cargo-target");
    let none = unit(&cache, "debug/incremental/crate-nolock", 10);
    let deep = unit(&cache, "debug/incremental/crate-deep", 10);
    fs::create_dir_all(deep.join("a/b")).unwrap();
    fs::write(deep.join("a/b/s-3.lock"), b"").unwrap();
    age(&deep, 10);
    let _lease = held_lease(tmp.path());
    let mut report = Report::default();
    trim(&cache, false, &mut report);
    assert!(none.exists(), "no lock, no proof");
    assert!(
        report
            .skipped
            .iter()
            .any(|line| line.contains("crate-nolock") && line.contains("no session lock")),
        "{:?}",
        report.skipped
    );
    assert!(!deep.exists(), "{:?}", report.skipped);
}

/// A folder that cannot be scanned ends the pass with a note, not with an error that hides
/// the trim already done.
#[test]
fn a_scan_error_is_noted_and_does_not_fail_the_trim() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("cargo-target");
    unit(&cache, "debug/incremental/crate-old", 10);
    let sealed = unit(&cache, "release/incremental/crate-sealed", 10);
    let parent = cache.join("release/incremental");
    let original = fs::metadata(&parent).unwrap().permissions();
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o000)).unwrap();
    let mut report = Report::default();
    let result = trim_checked(&cache, false, &mut |_| {}, &mut report);
    fs::set_permissions(&parent, original).unwrap();
    assert!(result.is_ok(), "{result:?}");
    assert!(report.alarm, "{report:?}");
    assert!(sealed.exists());
}

/// A target the ordinary pass refuses as unidentified loses nothing here either.
#[test]
fn an_unidentified_target_is_refused_when_identification_is_required() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("cargo-target");
    let entry = unit(&cache, "debug/incremental/crate-old", 10);
    let mut report = Report::default();
    trim_checked(&cache, true, &mut |_| {}, &mut report).unwrap();
    assert!(entry.exists());
    assert!(
        report
            .skipped
            .iter()
            .any(|line| line.contains("not an identified Cargo target")),
        "{:?}",
        report.skipped
    );
    identified(&cache);
    trim_checked(&cache, true, &mut |_| {}, &mut report).unwrap();
    assert!(!entry.exists(), "{:?}", report.skipped);
}

/// Of 18 CLI test builds, the newest three, the one a process runs and none used within two
/// hours go; the rest are removed.
#[test]
fn old_cli_test_builds_go_and_the_newest_and_the_running_one_stay() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("cargo-target");
    let builds: Vec<PathBuf> = (0..18)
        .map(|n| {
            unit(
                &cache,
                &format!("cli-tests/c{n:02}"),
                [1, 3, 5][n.min(2)] + n as u64 * 2,
            )
        })
        .collect();
    let running = builds.last().unwrap();
    let mut child = std::process::Command::new("sleep")
        .arg("60")
        .current_dir(running)
        .spawn()
        .unwrap();
    let mut report = Report::default();
    trim(&cache, true, &mut report);
    child.kill().unwrap();
    child.wait().unwrap();
    for (n, build) in builds.iter().enumerate() {
        let stays = n < 3 || n == 17;
        assert_eq!(build.exists(), stays, "c{n:02} {:?}", report.skipped);
    }
    assert_eq!(report.freed_bytes, 14 * 64);
}
