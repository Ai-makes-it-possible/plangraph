//! Verify the handoff and final readings of the filesystem cleanup pass.
use super::*;
use crate::pressure_tests::support;
use pg_worker_core::run::record_io;
use std::os::unix::fs::MetadataExt;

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
    let pins = fixture.path().join("pins.json");
    fs::write(&pins, "[]").unwrap();
    for case in ["native", "parked", "floor_met"] {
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
                |_| Ok(HygieneInventory::default()),
                |path| {
                    let free = match case {
                        _ if !path.starts_with(mount) || !ordinary.exists() => 3 * GIB,
                        "floor_met" if !pressure.exists() => 3 * GIB,
                        "parked" if parked_artifact.as_ref().is_some_and(|path| !path.exists()) => {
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
        let mut report = run("--apply");
        assert_eq!(ordinary.exists(), case == "floor_met", "{case}: {report:?}");
        assert!(!pressure.exists(), "{case}: {report:?}");
        assert!(
            parked_artifact.is_none_or(|path| !path.exists()),
            "{case}: {report:?}"
        );
        let device = mount.metadata().unwrap().dev();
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
