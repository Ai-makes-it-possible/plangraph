//! Check allocation accounting in the production hygiene pass.
use super::*;
use pg_worker_core::{disk_hygiene::HygieneInventory, git_test_support::command};
use serde_json::json;
use std::{
    fs,
    os::unix::fs::{symlink, MetadataExt},
};

const SLOT_CAP: usize = 128 * 1024;

/// An ordinary multi-slot pool is healthy, and live private targets count toward its budget.
#[test]
fn allocated_disk_counts_live_private_and_shared_targets_once() {
    let (report, [shared, slot, lane, review]) =
        allocation_pass(SLOT_CAP / 2, SLOT_CAP / 2, 2 * SLOT_CAP, SLOT_CAP / 4, &[]);
    let row = allocation_event(&report);
    let expected = [&lane, &review, &shared, &slot]
        .into_iter()
        .flat_map(|path| {
            ["", ".rustc_info.json", "debug", "debug/artifact"].map(|part| path.join(part))
        })
        .map(|path| path.metadata().unwrap().blocks() * 512)
        .sum::<u64>();
    assert_eq!(row["known_bytes"], expected, "{row}");
    assert_eq!(row["cap_bytes"], 2 * SLOT_CAP, "{row}");
    assert_eq!(row["targets"].as_array().unwrap().len(), 4, "{row}");
    assert!(row["targets"]
        .as_array()
        .unwrap()
        .iter()
        .any(|target| { target["path"] == lane.to_str().unwrap() && target["over_cap"] == true }));
    assert!(lane.is_dir() && review.is_dir() && shared.is_dir());
}

/// Remove the per-slot check and this pass stops alarming despite an oversized lane target.
#[test]
fn one_oversized_cargo_target_breaches_within_the_device_budget() {
    let (report, _) = allocation_pass(0, 0, SLOT_CAP + 16 * 1024, 0, &[]);
    let row = allocation_event(&report);
    assert!(
        row["known_bytes"].as_u64().unwrap() <= row["cap_bytes"].as_u64().unwrap(),
        "{row}"
    );
    assert!(row["targets"]
        .as_array()
        .unwrap()
        .iter()
        .any(|target| target["over_cap"] == true));
}

/// Remove the aggregate check and this pass stops alarming when every target fits its own cap.
#[test]
fn individually_small_targets_can_breach_the_combined_device_budget() {
    let (report, _) = allocation_pass(
        SLOT_CAP / 3,
        SLOT_CAP / 3,
        3 * SLOT_CAP / 4,
        3 * SLOT_CAP / 4,
        &[],
    );
    let row = allocation_event(&report);
    assert!(
        row["known_bytes"].as_u64().unwrap() > row["cap_bytes"].as_u64().unwrap(),
        "{row}"
    );
    assert!(
        row["targets"]
            .as_array()
            .unwrap()
            .iter()
            .all(|target| target["over_cap"] == false),
        "{row}"
    );
}

/// Separately capped nested targets are excluded from their enclosing target's allocation.
#[test]
fn idle_nested_cargo_targets_have_their_own_allocations_and_caps() {
    let small = 3 * SLOT_CAP / 4;
    let (healthy, _) = allocation_pass(small, 0, 0, 0, &[("shared-target/nested", small)]);
    assert!(!healthy
        .report
        .summary
        .actions
        .iter()
        .any(|action| action.starts_with("cargo allocation cap ")));
    let (oversized, _) = allocation_pass(0, 0, 0, 0, &[("shared-target/nested", SLOT_CAP + 4096)]);
    let row = allocation_event(&oversized);
    assert_eq!(row["cap_bytes"], 3 * SLOT_CAP, "{row}");
    let offender = row["targets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|target| target["over_cap"] == true)
        .unwrap();
    assert!(
        offender["path"]
            .as_str()
            .unwrap()
            .ends_with("/shared-target/nested"),
        "{row}"
    );
}

/// Each pool contributes one fixed review allowance on the device, regardless of its slot count.
#[test]
fn fallback_review_slots_use_one_review_allowance() {
    let (report, _) = allocation_pass(
        0,
        0,
        SLOT_CAP + 4096,
        0,
        &[
            ("shared-target-pool/slot-review-first", 4096),
            ("shared-target-pool/slot-review-second", 4096),
            (".cache/plangraph/cargo-target-pool/slot-review-first", 4096),
            (
                ".cache/plangraph/cargo-target-pool/slot-review-second",
                4096,
            ),
        ],
    );
    let row = allocation_event(&report);
    assert_eq!(
        row["cap_bytes"],
        (2 + 2 * pg_worker_core::cargo_pool::DEFAULT_POOL_SLOTS) * SLOT_CAP,
        "{row}"
    );
    assert_eq!(row["targets"].as_array().unwrap().len(), 8, "{row}");
}

struct AllocationPass {
    report: pg_worker_core::disk_hygiene::HygieneReport,
    _temp: tempfile::TempDir,
}

/// Read the emitted cap event from a real hygiene pass.
fn allocation_event(pass: &AllocationPass) -> serde_json::Value {
    let event = pass
        .report
        .summary
        .actions
        .iter()
        .find_map(|action| action.strip_prefix("cargo allocation cap "))
        .expect("the active targets contributed their disk allocation to the cap");
    serde_json::from_str(event).unwrap()
}

/// Create a shared pool and a live inventory on the same device.
fn allocation_pass(
    primary_bytes: usize,
    slot_bytes: usize,
    lane_bytes: usize,
    review_bytes: usize,
    extra: &[(&str, usize)],
) -> (AllocationPass, [PathBuf; 4]) {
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
    let shared = target("shared-target", primary_bytes);
    let slot = target("shared-target-pool/slot-1", slot_bytes);
    let lane = target("lane-target", lane_bytes);
    let review = target("review-target", review_bytes);
    let extras: Vec<_> = extra
        .iter()
        .map(|(name, bytes)| target(name, *bytes))
        .collect();
    let alias = root.join("shared-alias");
    symlink(&shared, &alias).unwrap();
    let inventory = || {
        let targets: Vec<_> = [&lane, &review, &alias]
            .into_iter()
            .chain(
                extras
                    .iter()
                    .filter(|path| path.starts_with(root.join(".cache"))),
            )
            .map(|path| path.as_os_str().as_encoded_bytes())
            .collect();
        HygieneInventory::decode(
            &serde_json::to_vec(&json!({
                "version": 1, "cwds": [], "open_paths": [],
                "cargo_targets": targets,
                "building": true
            }))
            .unwrap(),
        )
    };
    let cap = SLOT_CAP.to_string();
    let args = [
        "--repo",
        repo.to_str().unwrap(),
        "--root",
        root.to_str().unwrap(),
        "--pins",
        pins.to_str().unwrap(),
        "--shared-target-cap-bytes",
        &cap,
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
    if extra.is_empty() {
        assert!(!pass(false)
            .summary
            .actions
            .iter()
            .any(|action| action.starts_with("cargo allocation cap ")));
    }
    let report = pass(true);
    (
        AllocationPass { report, _temp: tmp },
        [shared, slot, lane, review],
    )
}
