//! Check allocation accounting in the production hygiene pass.
use super::*;
use pg_worker_core::{disk_hygiene::HygieneInventory, git_test_support::command};
use serde_json::json;
use std::{
    fs,
    os::unix::fs::{symlink, MetadataExt},
};

/// An ordinary multi-slot pool is healthy, and live private targets count toward its budget.
#[test]
fn allocated_disk_counts_live_private_and_shared_targets_once() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let repo = root.join("repo");
    let state = root.join("state");
    let pins = root.join("pins.json");
    fs::create_dir(&repo).unwrap();
    fs::create_dir(&state).unwrap();
    fs::write(&pins, "[]").unwrap();
    assert!(command(&repo)
        .args(["init", "-q"])
        .status()
        .unwrap()
        .success());

    let target = |name, bytes| {
        let path = root.join(name);
        fs::create_dir_all(path.join("debug")).unwrap();
        fs::write(path.join(".rustc_info.json"), "{}").unwrap();
        fs::write(path.join("debug/artifact"), vec![0u8; bytes]).unwrap();
        path
    };
    let shared = target("shared-target", 16384);
    let slot = target("shared-target-pool/slot-1", 16384);
    let lane = target("lane-target", 65536);
    let review = target("review-target", 8192);
    let alias = root.join("shared-alias");
    symlink(&shared, &alias).unwrap();
    let inventory = || {
        let targets = [&lane, &review, &alias].map(|path| path.as_os_str().as_encoded_bytes());
        HygieneInventory::decode(
            &serde_json::to_vec(&json!({
                "version": 1, "cwds": [], "open_paths": [],
                "cargo_targets": targets,
                "building": true
            }))
            .unwrap(),
        )
    };
    let args = [
        "--repo",
        repo.to_str().unwrap(),
        "--root",
        root.to_str().unwrap(),
        "--pins",
        pins.to_str().unwrap(),
        "--shared-target-cap-bytes",
        "32768",
        "--dry-run",
    ]
    .map(str::to_owned);
    let pass = |include_private| {
        execute_with(
            &args,
            release::ReleasePolicy::Unrestricted,
            &state,
            &root,
            &root.join("units"),
            vec![],
            &[],
            &Budget::new(Instant::now(), &Instant::now),
            Duration::ZERO,
            |_| {
                if include_private {
                    inventory()
                } else {
                    HygieneInventory::decode(
            br#"{"version":1,"cwds":[],"open_paths":[],"cargo_targets":[],"building":true}"#,
        )
                }
            },
            |_| {
                Ok(disk_runtime::DiskSpace {
                    free: 100 << 30,
                    total: 200 << 30,
                })
            },
            || Ok((vec![], vec![shared.clone(), alias.clone()], None)),
            Default::default(),
        )
        .unwrap()
    };
    assert!(!pass(false)
        .summary
        .actions
        .iter()
        .any(|action| action.starts_with("cargo allocation cap ")));
    let report = pass(true);

    let event = report
        .summary
        .actions
        .iter()
        .find_map(|action| action.strip_prefix("cargo allocation cap "))
        .expect("the active lane contributed its disk allocation to the cap");
    let row: serde_json::Value = serde_json::from_str(event).unwrap();
    let expected = [&lane, &review, &shared, &slot]
        .into_iter()
        .flat_map(|path| {
            ["", ".rustc_info.json", "debug", "debug/artifact"].map(|part| path.join(part))
        })
        .map(|path| path.metadata().unwrap().blocks() * 512)
        .sum::<u64>();
    assert_eq!(row["known_bytes"], expected, "{row}");
    assert_eq!(row["cap_bytes"], 65536, "{row}");
    assert_eq!(row["targets"].as_array().unwrap().len(), 4, "{row}");
    assert!(row["targets"]
        .as_array()
        .unwrap()
        .iter()
        .any(|target| { target["path"] == lane.to_str().unwrap() && target["over_cap"] == true }));
    assert!(lane.is_dir() && review.is_dir() && shared.is_dir());
}
