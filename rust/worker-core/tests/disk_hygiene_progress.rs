//! A hygiene pass makes progress on a slow host and leaves small records.
#![cfg(target_os = "linux")]
#[path = "support/disk_hygiene.rs"]
#[allow(dead_code)]
mod support;
use pg_worker_core::{
    cargo_cache::try_exclusive_lease,
    cleanup_policy::{bound_reads, remove, Policy},
    disk_hygiene::{
        reclaim_with_final_protection, Budget, Candidate, Device, HygieneInventory, HygieneReport,
        ReclaimChecks, StatedThresholds, Thresholds,
    },
    disk_runtime::write_hygiene_report,
};
use serde_json::{json, Value};
use std::{
    cell::Cell,
    fs,
    io::{self, Write},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::PathBuf,
    time::{Duration, Instant, SystemTime},
};

/// Which of the two candidate checks runs.
#[derive(Clone, Copy, PartialEq)]
enum At {
    FirstCheck,
    Removal,
}

struct Pass {
    usable: bool,
    report: HygieneReport,
    paths: Vec<PathBuf>,
    _tmp: tempfile::TempDir,
}

/// One candidate check, given its deadline and the clock it may move: its refusal, if any.
type Check<'a> = dyn Fn(At, &str, Instant, &Cell<Instant>) -> io::Result<Option<&'static str>> + 'a;

/// Run one pass over idle directories, offered in this order, on a device below its floor.
fn pass(dirs: &[(&str, usize)], check: &Check<'_>) -> Pass {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let cutoff = SystemTime::now();
    let candidates: Vec<_> = dirs
        .iter()
        .map(|&(name, size)| {
            let path = root.join(name);
            fs::create_dir(&path).unwrap();
            fs::write(path.join("data"), vec![0u8; size]).unwrap();
            for entry in [path.join("data"), path.clone()] {
                let file = fs::File::open(entry).unwrap();
                file.set_modified(cutoff - Duration::from_secs(3600))
                    .unwrap();
            }
            Candidate::new(path, root.clone(), cutoff).unwrap()
        })
        .collect();
    let paths = candidates.iter().map(|item| item.path.clone()).collect();
    let mut report = HygieneReport::new(Duration::ZERO, false);
    let id = root.metadata().unwrap().dev();
    let mut device = Device::new(id, root.clone(), Some(150), Thresholds::default());
    device.cleanup_floor_bytes = 200;
    report.devices.insert(id, device);
    let start = Instant::now();
    let time = Cell::new(start);
    let clock = || time.get();
    let budget = Budget::new(start, &clock);
    let run = |at, item: &Candidate, end| {
        let name = item.path.file_name().unwrap().to_str().unwrap();
        // Like git, a check cannot run once its deadline has passed.
        if time.get() >= end {
            return Err(io::Error::from(io::ErrorKind::TimedOut));
        }
        check(at, name, end, &time)
    };
    let usable = reclaim_with_final_protection(
        &mut report,
        candidates,
        &budget,
        &ReclaimChecks {
            protection: &|item, end| run(At::FirstCheck, item, end),
            inventory: &|_| Ok(HygieneInventory::default()),
            space: &|_| Ok(150),
        },
        &|item, end| run(At::Removal, item, end),
        Some(&root),
    );
    Pass {
        usable,
        report,
        paths,
        _tmp: tmp,
    }
}

/// Fail the check `at` of "slow" with `kind`; a timeout first uses up its deadline.
fn failing(at: At, kind: io::ErrorKind) -> Pass {
    pass(
        &[("slow", 65536), ("next", 4096)],
        &|now, name, end, time| {
            if now != at || name != "slow" {
                return Ok(None);
            }
            if kind == io::ErrorKind::TimedOut {
                time.set(end);
            }
            Err(kind.into())
        },
    )
}

fn kept(report: &HygieneReport) -> Vec<(&PathBuf, &str)> {
    report.kept.iter().map(|r| (&r.path, r.reason)).collect()
}

#[test]
fn a_timed_out_check_keeps_only_that_candidate() {
    for at in [At::FirstCheck, At::Removal] {
        let done = failing(at, io::ErrorKind::TimedOut);
        let report = &done.report;
        assert!(done.usable, "{report:?}");
        assert_eq!(report.summary.error, None);
        let [slow, next] = [&done.paths[0], &done.paths[1]];
        assert!(slow.exists() && !next.exists(), "{report:?}");
        assert_eq!(kept(report), [(slow, "run_budget")]);
        assert!(report.budget_exhausted);
    }
}

#[test]
fn another_check_error_still_stops_the_pass() {
    for at in [At::FirstCheck, At::Removal] {
        let done = failing(at, io::ErrorKind::PermissionDenied);
        assert!(!done.usable);
        assert!(done.report.summary.error.is_some());
        assert!(done.paths.iter().all(|path| path.exists()));
        let rows = &done.report.kept;
        assert!(rows.iter().all(|r| r.reason == "probe_unavailable"));
    }
}

#[test]
fn candidates_left_unchecked_by_the_ranking_deadline_are_tried_last() {
    // The "a-" names sort first by path, and the ranking deadline passes before their turn.
    let dirs = [
        ("b-checked", 4096),
        ("c-slow", 4096),
        ("a-late", 65536),
        ("a-denied", 65536),
    ];
    let done = pass(&dirs, &|at, name, end, time| {
        if at == At::FirstCheck && name == "c-slow" {
            time.set(end);
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok((at == At::Removal && name == "a-denied").then_some("busy"))
    });
    let actions = &done.report.summary.actions;
    assert_eq!(actions.len(), 2, "{:?}", done.report);
    assert!(actions[0].contains("b-checked"), "{actions:?}");
    assert!(actions[1].contains("a-late"), "{actions:?}");
    let [slow, denied] = [&done.paths[1], &done.paths[3]];
    assert!(denied.exists(), "{:?}", done.report);
    let mut rows = kept(&done.report);
    rows.sort();
    assert_eq!(rows, [(denied, "busy"), (slow, "run_budget")]);
}

#[test]
fn checks_of_75_seconds_each_still_end_in_both_removals() {
    let done = pass(&[("one", 65536), ("two", 4096)], &|_, _, end, time| {
        let answer = time.get() + Duration::from_secs(75);
        time.set(answer.min(end));
        match answer < end {
            true => Ok(None),
            false => Err(io::ErrorKind::TimedOut.into()),
        }
    });
    assert!(done.paths.iter().all(|p| !p.exists()), "{:?}", done.report);
}

/// A row of the Python admission writer's shape, padded to `len` bytes with its newline.
fn row(len: usize) -> String {
    format!("{{\"pad\":\"{}\"}}\n", "x".repeat(len - 11))
}

#[test]
fn a_full_journal_takes_its_old_name_and_loses_no_row() {
    let tmp = tempfile::tempdir().unwrap();
    let journal = tmp.path().join("disk-hygiene.ndjson");
    let old = tmp.path().join("disk-hygiene.ndjson.1");
    let write = || {
        let bytes = write_hygiene_report(tmp.path(), &json!({"ts": 1})).unwrap();
        format!("{}\n", String::from_utf8(bytes).unwrap())
    };
    fs::write(&old, "replaced\n").unwrap();
    let next = write();
    // A journal that fits exactly with the next row is not renamed.
    let full = row(50_000_000 - next.len());
    fs::write(&journal, &full).unwrap();
    write();
    assert_eq!(fs::read_to_string(&old).unwrap(), "replaced\n");
    // Another writer opened the journal before the rotation and writes after it.
    let mut other = fs::OpenOptions::new().append(true).open(&journal).unwrap();
    write();
    other.write_all(b"late\n").unwrap();
    let kept = fs::read_to_string(&old).unwrap();
    assert!(
        kept == format!("{full}{next}late\n"),
        "{} bytes",
        kept.len()
    );
    assert_eq!(fs::read_to_string(&journal).unwrap(), next);
    let mode = fs::metadata(&journal).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn a_row_cut_short_is_closed_before_the_next_and_a_held_lease_only_appends() {
    let tmp = tempfile::tempdir().unwrap();
    let journal = tmp.path().join("disk-hygiene.ndjson");
    let old = tmp.path().join("disk-hygiene.ndjson.1");
    let write = || {
        let bytes = write_hygiene_report(tmp.path(), &json!({"ts": 1})).unwrap();
        format!("{}\n", String::from_utf8(bytes).unwrap())
    };
    fs::write(&journal, "{\"cut").unwrap();
    let next = write();
    let kept = fs::read_to_string(&journal).unwrap();
    assert_eq!(kept, format!("{{\"cut\n{next}"));
    let cut = format!("{}{{\"cut", row(50_000_000));
    fs::write(&journal, &cut).unwrap();
    let state = tmp.path().join("disk-watermarks.json");
    let lease = try_exclusive_lease(&state).unwrap().unwrap();
    write();
    assert!(!old.exists());
    assert!(fs::read_to_string(&journal).unwrap() == format!("{cut}\n{next}"));
    drop(lease);
    fs::write(&journal, &cut).unwrap();
    write();
    assert!(fs::read_to_string(&old).unwrap() == format!("{cut}\n"));
    assert_eq!(fs::read_to_string(&journal).unwrap(), next);
}

/// The disk that fills up mid-row is a file size limit here, in a process of its own.
#[test]
fn a_write_that_ends_short_leaves_the_journal_as_it_was() {
    if !support::isolated_test(|_| ()) {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let journal = tmp.path().join("disk-hygiene.ndjson");
    let old = row(100_000);
    fs::write(&journal, &old).unwrap();
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: both calls take valid arguments; ignoring SIGXFSZ turns it into a short write.
    unsafe {
        libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
        assert_eq!(libc::getrlimit(libc::RLIMIT_FSIZE, &mut limit), 0);
    }
    let short = libc::rlimit {
        rlim_cur: old.len() as libc::rlim_t + 10,
        ..limit
    };
    // SAFETY: the limit lives through the call.
    assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_FSIZE, &short) }, 0);
    let written = write_hygiene_report(tmp.path(), &json!({"ts": 1, "pad": "x".repeat(100)}));
    // SAFETY: as above.
    assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_FSIZE, &limit) }, 0);
    assert!(written.is_err());
    assert_eq!(fs::read_to_string(&journal).unwrap(), old);
    let mut admission = fs::OpenOptions::new().append(true).open(&journal).unwrap();
    admission.write_all(b"{\"alarm\":true}\n").unwrap();
    let rows = fs::read_to_string(&journal).unwrap();
    assert_eq!(rows, format!("{old}{{\"alarm\":true}}\n"));
}

/// Put a `git` first on the child's PATH that takes `seconds` to name a common directory.
fn slow_git(child: &mut std::process::Command, tools: &std::path::Path, seconds: u32) {
    let path = std::env::var_os("PATH").unwrap();
    let real = std::env::split_paths(&path)
        .map(|dir| dir.join("git"))
        .find(|git| git.is_file())
        .unwrap();
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in *--git-common-dir*) sleep {seconds};; esac\n\
         exec '{}' \"$@\"\n",
        real.display()
    );
    pg_worker_core::executable_test_support::write_script(tools, "git", &script);
    let dirs = std::iter::once(tools.to_path_buf()).chain(std::env::split_paths(&path));
    child.env("PATH", std::env::join_paths(dirs).unwrap());
}

#[test]
fn a_slow_repository_read_has_the_shared_limit_ends_with_the_pass_and_keeps_the_tree() {
    let tools = tempfile::tempdir().unwrap();
    if !support::isolated_test(|child| slow_git(child, tools.path(), 4)) {
        return;
    }
    let (tmp, repo, trees) = support::fixture();
    let policy = Policy::load().unwrap();
    // Four seconds is a slow host, not a fault.
    assert!(!policy.protects_repo(&repo).unwrap());
    let target = trees.join("clean/target");
    let reads = bound_reads(Instant::now() + Duration::from_secs(1));
    let began = Instant::now();
    let removal = remove(&target, Some(&repo), Some(tmp.path()), "fixture", || {
        fs::remove_dir_all(&target)
    });
    assert_eq!(removal.unwrap_err().kind(), io::ErrorKind::TimedOut);
    assert!(began.elapsed() < Duration::from_secs(3));
    assert!(target.exists());
    drop(reads);
    assert!(!policy.protects_repo(&repo).unwrap());
}

#[test]
fn the_printed_line_counts_and_names_the_report_without_path_lists() {
    let (tmp, repo, root) = support::fixture();
    support::aged_rust_target(&root.join("clean"), 8192);
    let pins = tmp.path().join("pins.json");
    fs::write(&pins, "[]").unwrap();
    let state = tmp.path().join("state");
    let mut command = support::hygiene_command(env!("CARGO_BIN_EXE_pg-disk-hygiene"), tmp.path());
    command.args(["--dry-run", "--repo"]).arg(&repo);
    command.arg("--root").arg(&root).arg("--pins").arg(pins);
    command.arg("--tmp-root").arg(tmp.path().join("scratch"));
    command.arg("--state").arg(&state);
    let output = support::capture(&mut command);
    let printed = String::from_utf8(output.stdout).unwrap();
    assert_eq!(printed.lines().count(), 1, "{printed}");
    let line: Value = serde_json::from_str(&printed).unwrap();
    let path = state.join("disk-hygiene.json");
    assert_eq!(line["report"], path.to_str().unwrap());
    let report: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for key in ["actions", "skipped", "kept"] {
        assert_eq!(line[key], report[key].as_array().unwrap().len(), "{key}");
    }
    for key in [
        "started_at",
        "dry_run",
        "freed_bytes",
        "would_free_bytes",
        "error",
    ] {
        assert_eq!(line[key], report[key], "{key}");
    }
    assert_eq!(line.as_object().unwrap().len(), 9, "{printed}");
    let target = root.join("clean/rust/target");
    assert!(report.to_string().contains(target.to_str().unwrap()));
    assert!(!printed.contains(root.to_str().unwrap()), "{printed}");
}

/// A 7.6 GB tmpfs with 17 percent used is healthy; a floor stated by the operator stands.
#[test]
fn a_small_mount_caps_the_built_in_floors_at_a_tenth_of_its_size() {
    let total = 7_600_000_000;
    let small = StatedThresholds::default().for_filesystem(total);
    assert_eq!(small.alarm_free_bytes, total / 4 + 1);
    assert_eq!(small.cleanup_free_bytes, total / 5 + 1);
    assert!(total * 83 / 100 >= small.alarm_free_bytes.max(small.cleanup_free_bytes));
    let stated = Thresholds {
        alarm_free_bytes: 3_000_000_000,
        cleanup_free_bytes: u64::MAX,
    };
    let kept = StatedThresholds::from(stated).for_filesystem(total);
    assert_eq!(kept.alarm_free_bytes, stated.alarm_free_bytes);
    assert_eq!(kept.cleanup_free_bytes, stated.cleanup_free_bytes);
}
