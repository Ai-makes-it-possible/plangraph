//! Existing Linux filesystem hygiene fixtures.
use super::*;
use std::{fs, time::Duration};

#[path = "linux_pass_pressure_tests.rs"]
mod drive_pressure;

#[test]
fn cli_arguments_sweep_two_roots_even_with_an_offline_mount() {
    let fixture = tempfile::tempdir().unwrap();
    let path = |name| fixture.path().join(name);
    let repo = path("repo");
    fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        pg_worker_core::host_command::output(
            pg_worker_core::git_test_support::command(&repo)
                .args([
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=test@example.invalid",
                ])
                .args(args),
            Duration::from_secs(10),
        )
        .unwrap();
    };
    git(&["init", "-q"]);
    fs::write(repo.join(".gitignore"), "target/\nnode_modules/\n").unwrap();
    git(&["add", ".gitignore"]);
    git(&["commit", "-qm", "fixture"]);
    let mut expected = Vec::new();
    let roots = [path("first"), path("second")];
    let head = disk_hygiene::git(&repo, &["rev-parse", "HEAD"]).unwrap();
    let stamp = pg_worker_core::worktree::fast_check_stamp(&repo, head.trim()).unwrap();
    let stranded = stamp.with_file_name("check-stranded-fast");
    let siblings = [roots[0].join("lane"), roots[1].join("lane")];
    let writers = roots[0].join("writers");
    let protected = writers.join("protected-fast");
    for tree in siblings.iter().chain([&stranded, &protected]) {
        fs::create_dir_all(tree.parent().unwrap()).unwrap();
        git(&["worktree", "add", "--detach", tree.to_str().unwrap()]);
        for name in ["target", "node_modules"] {
            let cache = tree.join(name);
            fs::create_dir(&cache).unwrap();
            fs::write(cache.join("cache"), "cached").unwrap();
            if siblings.contains(tree) {
                expected.push(cache);
            }
        }
        pressure_tests::age_tree(tree, SystemTime::now() - Duration::from_secs(25 * 3600));
    }
    fs::write(&stamp, &head).unwrap();
    let pins = path("pins.json");
    fs::write(&pins, "[]").unwrap();
    let offline = path("offline");
    let args = [
        "--repo",
        repo.to_str().unwrap(),
        "--pins",
        pins.to_str().unwrap(),
        "--root",
        roots[0].to_str().unwrap(),
        "--root",
        roots[1].to_str().unwrap(),
        "--alarm-free-bytes",
        "1",
        "--cleanup-free-bytes",
        "18446744073709551615",
        "--dry-run",
    ]
    .map(str::to_owned);
    let report = execute_with(
        &args,
        crate::release::ReleasePolicy::Unrestricted,
        fixture.path(),
        fixture.path(),
        &path("units"),
        vec![offline.clone()],
        &[],
        &Budget::new(Instant::now(), &Instant::now),
        Duration::ZERO,
        |_| Ok(HygieneInventory::default()),
        pressure_tests::support::floor::full_disk,
        || Ok((vec![], vec![], None)),
        Default::default(),
    )
    .unwrap();
    assert!(report.summary.alarm);
    assert!(report.kept.iter().any(|row| row.path.starts_with(&offline)));
    for target in &expected {
        assert!(report
            .summary
            .actions
            .iter()
            .any(|message| message.contains(target.to_str().unwrap())));
        assert!(target.is_dir());
    }
    assert!(report
        .summary
        .projected
        .preview()
        .0
        .iter()
        .any(|row| row["path"] == stranded.to_str().unwrap()));
    assert!(stranded.is_dir());
    let mut args = args;
    *args.last_mut().unwrap() = "--apply".into();
    let report = execute_with(
        &args,
        crate::release::ReleasePolicy::Unrestricted,
        fixture.path(),
        fixture.path(),
        &path("units"),
        vec![],
        &[writers],
        &Budget::new(Instant::now(), &Instant::now),
        Duration::ZERO,
        |_| Ok(HygieneInventory::default()),
        pressure_tests::support::floor::full_disk,
        || Ok((vec![], vec![], None)),
        Default::default(),
    )
    .unwrap();
    assert!(!stranded.exists(), "{report:?}");
    assert!(expected.iter().all(|target| !target.exists()), "{report:?}");
    assert!(report.time_to_first_removal.is_some() && !report.first_removal_deadline_missed);
    assert_eq!(fs::read_to_string(&stamp).unwrap(), head);
    let listing = disk_hygiene::git(&repo, &["worktree", "list", "--porcelain"]).unwrap();
    assert!(!listing.contains("check-stranded-fast"), "{listing}");
    assert!(listing.contains("protected-fast"), "{listing}");
    assert!(protected.join("node_modules/cache").is_file(), "{report:?}");
}
/// A Cargo target slot with 23 bytes of metadata and two 400-byte build units.
pub(super) fn slot(path: &Path) {
    let old = SystemTime::now() - Duration::from_secs(2 * 86_400);
    fs::create_dir_all(path).unwrap();
    fs::write(path.join(".rustc_info.json"), r#"{"rustc_fingerprint":0}"#).unwrap();
    for (name, extra) in [("1111111111111111", 10_000), ("2222222222222222", 0)] {
        let unit = path.join("debug/build").join(format!("foo-{name}"));
        fs::create_dir_all(&unit).unwrap();
        fs::write(unit.join("output"), [0u8; 400]).unwrap();
        for file in [unit.join("output"), unit.clone()] {
            let at = old - Duration::from_secs(extra);
            fs::File::open(file).unwrap().set_modified(at).unwrap();
        }
    }
    fs::write(path.join("debug/.cargo-lock"), "").unwrap();
    for file in [
        ".rustc_info.json",
        "debug/.cargo-lock",
        "debug/build",
        "debug",
        "",
    ] {
        let file = path.join(file);
        fs::File::open(file).unwrap().set_modified(old).unwrap();
    }
}

#[test]
fn execute_with_trims_configured_and_fallback_review_pools() {
    let fixture = tempfile::tempdir().unwrap();
    let path = |name: &str| fixture.path().join(name);
    let repo = path("repo");
    fs::create_dir(&repo).unwrap();
    for args in [
        &["init", "-q"][..],
        &["commit", "-qm", "x", "--allow-empty"],
    ] {
        pg_worker_core::host_command::output(
            pg_worker_core::git_test_support::command(&repo)
                .args(["-c", "user.name=F", "-c", "user.email=f@example.invalid"])
                .args(args),
            Duration::from_secs(10),
        )
        .unwrap();
    }
    fs::write(path("pins.json"), "[]").unwrap();
    fs::create_dir(path("first")).unwrap();
    let home = path("home");
    let primary = path("cache/cargo-target");
    let fallback = home.join(".cache/plangraph/cargo-target");
    fs::create_dir_all(&primary).unwrap();
    fs::write(primary.join("file"), [0u8; 100]).unwrap();
    let pools: Vec<_> = [&primary, &fallback]
        .map(|target| pg_worker_core::cargo_pool::pool_root(target).unwrap())
        .into();
    for pool in &pools {
        for id in ["a", "b", "c", "d"] {
            slot(&pool.join(format!("slot-review-{id}")));
        }
        // An ordinary slot below its cap: only the review budget is this run's business.
        slot(&pool.join("slot-1"));
    }
    let mut report = None;
    for flag in ["--dry-run", "--apply"] {
        let args = [
            "--repo",
            repo.to_str().unwrap(),
            "--pins",
            path("pins.json").to_str().unwrap(),
            "--root",
            path("first").to_str().unwrap(),
            "--alarm-free-bytes",
            "1",
            "--cleanup-free-bytes",
            "2",
            "--shared-target-cap-bytes",
            "1000",
            flag,
        ]
        .map(str::to_owned);
        let scratch = vec![path("cache")];
        let shared = vec![primary.clone()];
        let result = execute_with(
            &args,
            crate::release::ReleasePolicy::Unrestricted,
            fixture.path(),
            &home,
            &path("units"),
            vec![],
            &[],
            &Budget::new(Instant::now(), &Instant::now),
            Duration::ZERO,
            |_| Ok(HygieneInventory::default()),
            |_| {
                Ok(disk_runtime::DiskSpace {
                    free: 100,
                    total: 100,
                })
            },
            || Ok((scratch, shared, None)),
            Default::default(),
        )
        .unwrap();
        let evictions = result
            .summary
            .actions
            .iter()
            .filter(|a| a.contains("pool_evict"))
            .count();
        assert_eq!(evictions, 2, "one per review pool: {result:?}");
        report = Some(result);
    }
    let report = report.unwrap();
    assert!(
        report
            .devices
            .values()
            .map(|row| row.freed_bytes)
            .sum::<u64>()
            >= 800,
        "{report:?}"
    );
    for pool in &pools {
        let left = fs::read_dir(pool)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("slot-review-"))
            .map(|e| pg_worker_core::disk_hygiene::scan(&e.path()).unwrap().0)
            .sum::<u64>();
        assert!(left <= 3000, "{left} bytes kept in {}", pool.display());
        assert!(pool.join("slot-1/debug").is_dir(), "ordinary slot kept");
        assert!(
            fs::read_dir(pool.join("slot-review-a")).is_ok(),
            "slot directories are the launch owner's"
        );
    }
}

/// Delivery-only records do not stop a hygiene pass or lose their dedup marker.
#[test]
fn delivery_only_run_does_not_abort_hygiene() {
    let state = tempfile::tempdir().unwrap();
    let root = state.path();
    let run = root.join("runs/run-delivery-only");
    let repo = root.join("repo");
    let pins = root.join("pins.json");
    fs::create_dir_all(&run).unwrap();
    fs::create_dir(&repo).unwrap();
    fs::write(run.join("attempt.delivered"), "delivered").unwrap();
    let dangling = root.join("runs/run-dangling");
    std::os::unix::fs::symlink(root.join("gone"), &dangling).unwrap();
    fs::write(&pins, "[]").unwrap();
    assert!(pg_worker_core::git_test_support::command(&repo)
        .args(["init", "--quiet"])
        .status()
        .unwrap()
        .success());
    let args = [
        "--repo",
        repo.to_str().unwrap(),
        "--root",
        root.to_str().unwrap(),
        "--pins",
        pins.to_str().unwrap(),
        "--dry-run",
    ]
    .map(str::to_owned);
    let report = execute_with(
        &args,
        crate::release::ReleasePolicy::Unrestricted,
        root,
        root,
        &root.join("units"),
        vec![],
        &[],
        &Budget::new(Instant::now(), &Instant::now),
        Duration::ZERO,
        |_| Ok(HygieneInventory::default()),
        disk_runtime::disk_space,
        || Ok((vec![], vec![], None)),
        Default::default(),
    )
    .unwrap();
    for name in ["run-delivery-only", "run-dangling"] {
        assert!(
            report
                .summary
                .skipped
                .iter()
                .any(|line| line.contains(name)),
            "{report:?}"
        );
    }
    assert!(dangling.is_symlink());
    assert_eq!(
        fs::read_to_string(run.join("attempt.delivered")).unwrap(),
        "delivered"
    );
}

#[test]
fn a_stated_floor_stands_on_a_small_filesystem_even_when_it_equals_the_built_in_one() {
    let (tmp, repo, trees) = pressure_tests::support::fixture();
    let pins = tmp.path().join("pins.json");
    fs::write(&pins, "[]").unwrap();
    let floors = |stated: &[&str]| {
        let mut args = vec!["--dry-run", "--repo", repo.to_str().unwrap()];
        args.extend(["--root", trees.to_str().unwrap()]);
        args.extend(["--pins", pins.to_str().unwrap()]);
        args.extend(stated);
        let args: Vec<_> = args.into_iter().map(str::to_owned).collect();
        let report = execute_with(
            &args,
            crate::release::ReleasePolicy::Unrestricted,
            tmp.path(),
            tmp.path(),
            &tmp.path().join("units"),
            vec![],
            &[],
            &Budget::new(Instant::now(), &Instant::now),
            Duration::ZERO,
            |_| Ok(HygieneInventory::default()),
            |_| {
                Ok(disk_runtime::DiskSpace {
                    free: 6_000_000_000,
                    total: 20_000_000_000,
                })
            },
            || Ok((vec![], vec![], None)),
            Default::default(),
        )
        .unwrap();
        let device = report.devices.values().next().unwrap();
        (device.alarm_floor_bytes, device.cleanup_floor_bytes)
    };
    assert_eq!(floors(&[]), (5_000_000_001, 4_000_000_001));
    let built_in = ["--alarm-free-bytes", "5368709120"];
    assert_eq!(floors(&built_in), (5_368_709_120, 4_000_000_001));
    let both = [&built_in[..], &["--cleanup-free-bytes", "10000000000"]].concat();
    assert_eq!(floors(&both), (5_368_709_120, 10_000_000_000));
}
