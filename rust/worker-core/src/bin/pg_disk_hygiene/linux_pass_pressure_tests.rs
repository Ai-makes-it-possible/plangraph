//! Verify the handoff and final readings of the filesystem cleanup pass.
use super::*;
use crate::pressure_tests::support;
use pg_worker_core::run::record_io;
use std::{
    os::unix::fs::MetadataExt,
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};

const GIB: u64 = 1 << 30;

/// Park an output left by a prior pass, with a replacement at the original name.
fn park(target: &Path) -> PathBuf {
    let parking = target.parent().unwrap().join(".plangraph-pressure");
    let slot = parking.join(target.file_name().unwrap());
    record_io::create_private_dir(&parking).unwrap();
    record_io::create_private_dir(&slot).unwrap();
    let output = slot.join("output");
    fs::create_dir(&output).unwrap();
    let artifact = output.join("artifact");
    fs::write(&artifact, [0x5a; 4096]).unwrap();
    let meta = output.metadata().unwrap();
    let receipt = serde_json::json!({"identity": [meta.dev(), meta.ino()], "deleting": true});
    record_io::atomic_write_private(&slot.join("receipt.json"), receipt.to_string().as_bytes())
        .unwrap();
    artifact
}

fn configure_drive(home: &Path, repo: &Path, mount: &Path) {
    let config = home.join(".config/plangraph");
    let profiles = repo.join("configuration/hosts");
    fs::create_dir_all(&config).unwrap();
    fs::create_dir_all(&profiles).unwrap();
    fs::write(
        config.join("hosts.json"),
        serde_json::json!({"self":"fixture", "hosts":[{"id":"fixture", "repos":{"plangraph":{"root":repo}}}]}).to_string(),
    )
    .unwrap();
    fs::write(
        profiles.join("fixture.toml"),
        format!(
            "host = \"fixture\"\n[[drives]]\npath = \"{}\"\nroles = [\"cache\"]\norder = 1\nalarm_free_gb = 1\ncleanup_free_gb = 2\n",
            mount.display()
        ),
    )
    .unwrap();
}

/// Exercise both cleanup stages against a native mount with disk space tied to the files.
#[test]
fn drive_pressure_handoff_and_final_samples_follow_cleanup() {
    if !support::isolated_test(|_| {}) {
        return;
    }
    let Some((mount, mounted)) = support::mounted_hygiene_fixture() else {
        return;
    };
    let home = PathBuf::from(env::var_os("HOME").unwrap());
    let (fixture, repo, _) = support::fixture();
    configure_drive(&home, &repo, mount);
    let pins = fixture.path().join("pins.json");
    fs::write(&pins, "[]").unwrap();
    for case in [
        "native",
        "parked",
        "floor_met",
        "pressure_refused",
        "owner_unreadable",
    ] {
        let root = tempfile::tempdir_in(mounted.path()).unwrap();
        let tree = root.path().join("checkout");
        support::git(
            &repo,
            &["worktree", "add", "--detach", tree.to_str().unwrap()],
        );
        let ordinary = support::aged_rust_target(&tree, 4096);
        let pressure = root.path().join("pressure-target");
        let (shared, parked_artifact) = match case {
            "parked" => (vec![ordinary.clone()], Some(park(&ordinary))),
            "pressure_refused" | "owner_unreadable" => (vec![ordinary.clone()], None),
            "floor_met" => {
                fs::create_dir(&pressure).unwrap();
                fs::write(pressure.join("artifact"), [0x5a; 16384]).unwrap();
                (vec![pressure.clone(), ordinary.clone()], None)
            }
            _ => (vec![], None),
        };
        let state = fixture.path().join(case);
        fs::create_dir(&state).unwrap();
        let run = |mode: &str| {
            let sampled_ordinary = ordinary.clone();
            let sampled_pressure = pressure.clone();
            let sampled_parked = parked_artifact.clone();
            execute_with(
                &[
                    mode,
                    "--repo",
                    repo.to_str().unwrap(),
                    "--pins",
                    pins.to_str().unwrap(),
                    "--root",
                    root.path().to_str().unwrap(),
                    "--alarm-free-bytes",
                    "1",
                    "--cleanup-free-bytes",
                    &(2 * GIB).to_string(),
                ]
                .map(str::to_owned),
                crate::release::ReleasePolicy::Unrestricted,
                &state,
                &home,
                &home.join("units"),
                vec![],
                &[],
                &Budget::new(Instant::now(), &Instant::now),
                Duration::ZERO,
                |_| {
                    if matches!(case, "pressure_refused" | "owner_unreadable") {
                        let (complete, name) = if case == "owner_unreadable" {
                            (false, "cargo")
                        } else {
                            (true, "ssh-agent")
                        };
                        let inventory = serde_json::json!({
                            "version": 1, "cwds": [b"/"], "open_paths": [], "cargo_targets": [],
                            "own_processes_complete": complete, "unreadable_processes": {"17": name},
                        });
                        HygieneInventory::decode(inventory.to_string().as_bytes())
                    } else {
                        Ok(HygieneInventory::default())
                    }
                },
                move |path| {
                    let free = match case {
                        _ if !path.starts_with(mount) || !sampled_ordinary.exists() => 3 * GIB,
                        "floor_met" if !sampled_pressure.exists() => 3 * GIB,
                        "parked" if sampled_parked.as_ref().is_some_and(|path| !path.exists()) => {
                            3 * GIB / 4
                        }
                        _ => GIB / 2,
                    };
                    Ok(disk_runtime::DiskSpace {
                        free,
                        total: 4 * GIB,
                    })
                },
                || Ok((vec![], shared.clone(), None)),
                Default::default(),
            )
            .unwrap()
        };
        if let Some(artifact) = &parked_artifact {
            let preview = run("--dry-run");
            let kept = &preview.summary.projected;
            assert!(kept.covers(artifact), "{preview:?}");
            assert!(kept.under(&ordinary) > 0, "{preview:?}");
            assert!(artifact.is_file() && ordinary.is_dir(), "{preview:?}");
        }
        if case == "floor_met" {
            let preview = run("--dry-run");
            let action = format!("would-remove {} ", ordinary.display());
            assert!(preview.summary.projected.covers(&ordinary), "{preview:?}");
            assert_eq!(
                preview
                    .summary
                    .actions
                    .iter()
                    .filter(|row| row.starts_with(&action))
                    .count(),
                1,
                "{preview:?}"
            );
        }
        let mut report = run("--apply");
        if matches!(case, "pressure_refused" | "owner_unreadable") {
            assert!(
                report
                    .summary
                    .skipped
                    .iter()
                    .any(|row| { row.contains("pressure cleanup: process_inventory_unreadable") }),
                "{report:?}"
            );
            assert_eq!(
                ordinary.join("debug/output").exists(),
                case == "owner_unreadable",
                "{report:?}"
            );
        }
        assert_eq!(
            ordinary.exists(),
            matches!(case, "floor_met" | "owner_unreadable"),
            "{case}: {report:?}"
        );
        assert!(!pressure.exists(), "{case}: {report:?}");
        assert!(
            parked_artifact.is_none_or(|path| !path.exists()),
            "{case}: {report:?}"
        );
        let device = mount.metadata().unwrap().dev();
        if case == "owner_unreadable" {
            assert_eq!(report.devices[&device].end_free_bytes, Some(GIB / 2));
            assert_eq!(report.outer_drives[0].end_free_bytes, Some(GIB / 2));
            continue;
        }
        assert_eq!(
            report.devices[&device].end_free_bytes,
            Some(3 * GIB),
            "{case}"
        );
        let [outer] = report.outer_drives.as_slice() else {
            panic!("{case}: {report:?}");
        };
        assert_eq!(outer.end_free_bytes, Some(3 * GIB), "{case}");
        assert_eq!(outer.start_free_bytes, Some(GIB / 2), "{case}");
        let (receipt, alerts) = report.persist(&state, || panic!("unexpected pressure alert"));
        assert!(receipt.is_ok(), "{case}: {receipt:?}");
        assert!(alerts.is_ok(), "{case}: {alerts:?}");
        assert!(!report.summary.alarm, "{case}: {report:?}");
    }
}

/// Run a pass with a configured drive on a real mount and an injected sampler.
fn drive_receipt_pass(
    pass_for: Duration,
    sample: impl Fn(bool, Instant) -> io::Result<u64> + Send + Sync + 'static,
    verify: impl FnOnce(HygieneReport, &Path, &Path),
) {
    if !support::isolated_test(|_| {}) {
        return;
    }
    let Some((mount, mounted)) = support::mounted_hygiene_fixture() else {
        return;
    };
    let home = PathBuf::from(env::var_os("HOME").unwrap());
    let (fixture, repo, _) = support::fixture();
    configure_drive(&home, &repo, mount);
    let pins = fixture.path().join("pins.json");
    fs::write(&pins, "[]").unwrap();
    let tree = mounted.path().join("checkout");
    support::git(
        &repo,
        &["worktree", "add", "--detach", tree.to_str().unwrap()],
    );
    support::aged_rust_target(&tree, 4096);
    let mut budget = Budget::new(Instant::now(), &Instant::now);
    budget.pass_for = pass_for;
    budget.first_for = pass_for;
    let end = budget.start + pass_for;
    let report = execute_with(
        &[
            "--apply",
            "--repo",
            repo.to_str().unwrap(),
            "--pins",
            pins.to_str().unwrap(),
            "--root",
            mounted.path().to_str().unwrap(),
            "--alarm-free-bytes",
            "1",
            "--cleanup-free-bytes",
            &(2 * GIB).to_string(),
        ]
        .map(str::to_owned),
        crate::release::ReleasePolicy::Unrestricted,
        fixture.path(),
        &home,
        &home.join("units"),
        vec![],
        &[],
        &budget,
        Duration::ZERO,
        |_| Ok(HygieneInventory::default()),
        move |path| {
            Ok(disk_runtime::DiskSpace {
                free: sample(path == mount, end)?,
                total: 4 * GIB,
            })
        },
        || Ok((vec![], vec![], None)),
        Default::default(),
    )
    .unwrap();
    verify(report, fixture.path(), mount);
}

#[test]
fn drive_receipt_refreshes_after_the_initial_sample_fails() {
    let sampled = AtomicBool::new(false);
    drive_receipt_pass(
        Duration::from_secs(30),
        move |outer, _| match outer {
            true if !sampled.swap(true, Relaxed) => {
                Err(io::Error::other("initial outer probe failed"))
            }
            true => Ok(GIB / 2),
            false => Ok(3 * GIB),
        },
        |mut report, state, mount| {
            let [row] = report.outer_drives.as_slice() else {
                panic!("missing recovered drive: {report:?}");
            };
            assert_eq!(row.mount, mount);
            assert_eq!(row.start_free_bytes, None);
            assert_eq!(row.end_free_bytes, Some(GIB / 2));
            let (receipt, queued) = report.persist(state, || Ok("fixture".into()));
            receipt.unwrap();
            queued.unwrap();
            assert_eq!(
                fs::read_dir(state.join("watchdog/outbox")).unwrap().count(),
                1
            );
        },
    );
}

/// Expire the cleanup deadline inside the first configured outer-drive probe.
#[test]
fn drive_receipt_samples_after_the_cleanup_budget_expires() {
    let outer_seen = AtomicBool::new(false);
    drive_receipt_pass(
        Duration::from_secs(2),
        move |outer, end| {
            if outer && !outer_seen.swap(true, Relaxed) {
                std::thread::sleep(end.saturating_duration_since(Instant::now()));
            }
            Ok(GIB)
        },
        |mut report, state, mount| {
            assert!(report.partial(), "{report:?}");
            assert!(report
                .summary
                .skipped
                .contains(&format!("{}: run_budget", mount.display())));
            let (receipt, queued) = report.persist(state, || Ok("fixture".into()));
            receipt.unwrap();
            queued.unwrap();
            assert!(report.summary.error.is_none(), "{report:?}");
            assert_eq!(report.outer_drives[0].start_free_bytes, None);
            assert_eq!(report.outer_drives[0].end_free_bytes, Some(GIB));
        },
    );
}
