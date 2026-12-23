use crate::{
    execute_with,
    pressure_tests::{age_tree, support},
    tests::slot,
};
use pg_worker_core::{
    disk_hygiene::{Budget, HygieneInventory},
    disk_runtime::DiskSpace,
};
use std::{
    cell::Cell,
    fs,
    path::Path,
    time::{Duration, Instant, SystemTime},
};

#[test]
fn round2_protections_published_after_ranking_are_seen_before_removal() {
    enum Publication {
        Pin,
        Run,
        Unit,
    }
    for publication in [Publication::Pin, Publication::Run, Publication::Unit] {
        let (tmp, repo, trees) = support::fixture();
        let pins = tmp.path().join("pins.json");
        fs::write(&pins, "[]").unwrap();
        let target = tmp.path().join("shared/aged");
        slot(&target);
        age_tree(&target, SystemTime::now() - Duration::from_secs(7 * 86_400));
        let state = tmp.path().join("state");
        let record_path = state.join("runs/fixture/record.json");
        let units = tmp.path().join("units");
        let write = |path: &Path, bytes: &[u8]| {
            pg_worker_core::run::record_io::atomic_write_private(path, bytes).unwrap()
        };
        write(&record_path, br#"{"status":"completed"}"#);
        let start = Instant::now();
        let clock = || start;
        let budget = Budget::new(start, &clock);
        let args = [
            "--repo",
            repo.to_str().unwrap(),
            "--root",
            trees.to_str().unwrap(),
            "--pins",
            pins.to_str().unwrap(),
            "--apply",
            "--alarm-free-bytes",
            "1",
            "--cleanup-free-bytes",
            "1",
        ]
        .map(str::to_owned);
        let sampled = Cell::new(false);
        let inventory = |_| {
            if sampled.replace(true) {
                match publication {
                    Publication::Pin => write(&pins, &serde_json::to_vec(&[&target]).unwrap()),
                    Publication::Run => {
                        let record = serde_json::json!({"status":"running","checkout":target});
                        write(&record_path, &serde_json::to_vec(&record).unwrap());
                    }
                    Publication::Unit => {
                        let unit = format!("[Service]\nWorkingDirectory={}\n", target.display());
                        write(&units.join("fixture.service"), unit.as_bytes());
                    }
                }
            }
            Ok(HygieneInventory::default())
        };
        let report = execute_with(
            &args,
            crate::release::ReleasePolicy::Unrestricted,
            &state,
            tmp.path(),
            &units,
            vec![],
            &[],
            &budget,
            Duration::ZERO,
            inventory,
            |_| {
                Ok(DiskSpace {
                    free: 0,
                    total: 100,
                })
            },
            || Ok((vec![], vec![target.parent().unwrap().to_path_buf()], None)),
            Default::default(),
        )
        .unwrap();
        assert!(target.join("debug").is_dir(), "{report:?}");
        let reason = match publication {
            Publication::Run => "busy",
            Publication::Pin | Publication::Unit => "pinned",
        };
        assert!(
            report
                .kept
                .iter()
                .any(|row| row.path == target && row.reason == reason),
            "{report:?}"
        );
    }
}

#[test]
fn a_slow_git_read_ends_inside_the_pass_budget_and_keeps_the_tree() {
    let tools = tempfile::tempdir().unwrap();
    let slow = |child: &mut std::process::Command| {
        let path = std::env::var_os("PATH").unwrap();
        let real = std::env::split_paths(&path)
            .map(|dir| dir.join("git"))
            .find(|git| git.is_file())
            .unwrap();
        let script = format!(
            "#!/bin/sh\ncase \"$(pwd -P) $*\" in */trees/clean*--git-common-dir*) sleep 60;; esac\n\
             exec '{}' \"$@\"\n",
            real.display()
        );
        pg_worker_core::executable_test_support::write_script(tools.path(), "git", &script);
        let dirs = std::iter::once(tools.path().to_path_buf()).chain(std::env::split_paths(&path));
        child.env("PATH", std::env::join_paths(dirs).unwrap());
    };
    if !support::isolated_test(slow) {
        return;
    }
    let (tmp, repo, trees) = support::fixture();
    let target = support::aged_rust_target(&trees.join("clean"), 8192);
    let pins = tmp.path().join("pins.json");
    fs::write(&pins, "[]").unwrap();
    let args = [
        "--repo",
        repo.to_str().unwrap(),
        "--root",
        trees.to_str().unwrap(),
        "--pins",
        pins.to_str().unwrap(),
        "--apply",
        "--alarm-free-bytes",
        "1",
        "--cleanup-free-bytes",
        "18446744073709551615",
    ]
    .map(str::to_owned);
    let began = Instant::now();
    let mut budget = Budget::new(began, &Instant::now);
    let whole = Duration::from_secs(8);
    (budget.rank_for, budget.first_for, budget.pass_for) = (whole, whole, whole);
    let _ = execute_with(
        &args,
        crate::release::ReleasePolicy::Unrestricted,
        &tmp.path().join("state"),
        tmp.path(),
        &tmp.path().join("units"),
        vec![],
        &[],
        &budget,
        Duration::ZERO,
        |_| Ok(HygieneInventory::default()),
        pg_worker_core::disk_runtime::disk_space,
        || Ok((vec![], vec![], None)),
        Default::default(),
    );
    let spent = began.elapsed();
    assert!(spent < Duration::from_secs(20), "{spent:?}");
    assert!(target.exists());
}
