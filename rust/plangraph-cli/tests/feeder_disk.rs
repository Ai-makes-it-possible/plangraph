//! The drive question of a tick: asked before every start, on the chooser the native writer and
//! batch use.
use pg_worker_core::{cargo_build_target::MountProbe, disk_runtime::DiskSpace};
use plangraph_cli::feeder::*;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};
mod feeder_support;
use feeder_support::{facts, item, policy, ready};

/// The one computer of these fixtures.
const HOST: &str = "fixture";

const GB: u64 = 1_000_000_000;

/// Mounted drives of 1000 GB each: one whose name ends in `-small` has 65 GB free, any other 500 GB.
struct Mounts(Vec<PathBuf>);

impl MountProbe for Mounts {
    fn mount_points(&self) -> io::Result<Vec<PathBuf>> {
        Ok(self.0.clone())
    }
    fn identity(&self, path: &Path) -> io::Result<(u64, u64)> {
        let index = self.0.iter().position(|own| own == path);
        Ok((index.map_or(0, |index| index as u64 + 1), 1))
    }
    fn writable(&self, _: &Path, _: bool) -> bool {
        true
    }
    fn sample(&self, path: &Path) -> io::Result<DiskSpace> {
        Ok(room(path))
    }
}

/// The free and total size of a fixture drive.
fn room(path: &Path) -> DiskSpace {
    let small = path.to_string_lossy().ends_with("-small");
    DiskSpace {
        free: if small { 65 * GB } else { 500 * GB },
        total: 1000 * GB,
    }
}

/// A launcher whose drive question is the feeder's own, on fixture drives.
struct Disks {
    env: BTreeMap<String, String>,
    mounts: Mounts,
    /// Whether the tick's work cutoff has passed.
    late: bool,
    /// What every live start returns.
    receipt: Value,
}

impl Launch for Disks {
    fn claim(&mut self, _: &str) -> Result<u64, ClaimError> {
        Ok(1)
    }
    fn start(&mut self, _: &Value, _: &str, _: &BTreeMap<String, u64>) -> Result<Value, String> {
        Ok(self.receipt.clone())
    }
    fn release(&mut self, _: &str, _: u64) -> Result<(), String> {
        unreachable!("no start of these fixtures fails")
    }
    fn time_left(&self) -> bool {
        !self.late
    }
    fn may_start(&mut self, runs: &[Run], policy: &Policy) -> Result<(), NoStart> {
        assert!(!self.late, "no drive is asked past the work cutoff");
        let sample = |mount: &Path| {
            if mount.ends_with("gone") {
                return Err(io::ErrorKind::NotFound.into());
            }
            Ok(room(mount))
        };
        may_start(&self.env, HOST, runs, policy, sample, &self.mounts)
    }
}

/// A tick of two items on two work drives that each have 65 GB free of 1000: a live one whose
/// starts return `receipt`, else a trial one.
fn two_item_tick(late: bool, receipt: Option<Value>) -> Value {
    let drives = ["/fixture/first-small", "/fixture/second-small"];
    tick_on(&drives, late, receipt)
}

/// [`two_item_tick`] on the work `drives`.
fn tick_on(drives: &[&str], late: bool, receipt: Option<Value>) -> Value {
    let list = std::env::join_paths(drives).unwrap();
    let env = BTreeMap::from([(
        "PLANGRAPH_WORKTREE_MOUNTS".to_owned(),
        list.into_string().unwrap(),
    )]);
    let mut launch = Disks {
        env,
        mounts: Mounts(vec![]),
        late,
        receipt: receipt.clone().unwrap_or_default(),
    };
    let mut facts = facts(HOST);
    facts.free_ram_bytes = 64 * GB;
    let mut policy = policy(1);
    policy.max_writers.insert(HOST.into(), 3);
    let checkout = pg_worker_core::git_test_support::main_checkout();
    let items = vec![
        item("ALPHA", 9, &["src/a.rs"]),
        item("BETA", 8, &["src/b.rs"]),
    ];
    tick(
        &ready(items),
        &[],
        &facts,
        &policy,
        "rules",
        checkout.path().to_str().unwrap(),
        "/reviews",
        receipt.is_none(),
        &mut launch,
    )
}

/// 65 GB free of 1000 take one start; the second, beside that unbuilt writer, asks 80 GB. A
/// simulated start names no drive yet, so it counts on each.
#[test]
fn a_tick_asks_the_drive_again_before_its_second_start() {
    let result = two_item_tick(false, None);
    assert_eq!(result["slots"], 1, "{result}");
    assert_eq!(result["would_start"].as_array().unwrap().len(), 1);
    let stopped = result["stopped"].as_str().unwrap();
    for part in [
        "disk_low:",
        "first-small",
        "second-small",
        "65 GB free",
        "80 GB asked",
    ] {
        assert!(stopped.contains(part), "{stopped}");
    }
    assert_eq!(result["refusals"], json!([stopped]));
    assert_eq!(result["first_refused"]["reason"], stopped, "{result}");
}

/// A receipt that names the checkout of its writer leaves the other drive to the next start.
#[test]
fn a_live_start_counts_on_the_drive_its_receipt_names() {
    let cwd =
        pg_worker_core::work_disks::worktree_root(Path::new("/fixture/second-small")).join("run");
    let named = two_item_tick(false, Some(json!({"status":"running","cwd":cwd})));
    assert_eq!(named["slots"], 2, "{named}");
    let unnamed = two_item_tick(false, Some(json!({"status":"running"})));
    assert_eq!(unnamed["slots"], 1, "{unnamed}");
}

#[test]
fn a_tick_past_its_work_cutoff_asks_no_drive() {
    let result = two_item_tick(true, None);
    assert_eq!(result["reason"], "tick_budget", "{result}");
}

/// The first drive of an ordered list is full for one more start: the feeder names the second.
#[test]
fn the_feeder_names_the_second_drive_when_the_first_has_too_little_room() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let drives = [root.join("first-small"), root.join("b-large")];
    for drive in &drives {
        std::fs::create_dir(drive).unwrap();
    }
    let list = std::env::join_paths(&drives).unwrap();
    let list = list.to_str().unwrap();
    let env: BTreeMap<String, String> = [
        ("PLANGRAPH_WORKTREE_MOUNTS", list),
        ("PLANGRAPH_BUILD_MOUNTS", list),
        ("PLANGRAPH_WORKTREE_DRIVE_POLICY", "ordered:8:8"),
        ("PLANGRAPH_BUILD_DRIVE_POLICY", "ordered:8:8"),
    ]
    .map(|(key, value)| (key.to_owned(), value.to_owned()))
    .into();
    let probe = Mounts(drives.to_vec());
    let unbuilt: Run = serde_json::from_value(json!({"host":HOST,"role":"implement",
        "status":"running","cwd":pg_worker_core::work_disks::worktree_root(&drives[0]).join("run"),
        "cargo_build":{"mount":drives[0]}}))
    .unwrap();
    let sample = |mount: &Path| Ok(room(mount));
    let runs = [unbuilt];
    let chosen = next_drives(&env, HOST, &runs, &Policy::default(), sample, &probe).unwrap();
    assert!(chosen.work.unwrap().0.starts_with(&drives[1]));
    assert_eq!(chosen.build.unwrap().mount.as_ref(), Some(&drives[1]));
}

/// A measured shortage is told apart from a drive that cannot be asked.
#[test]
fn a_full_drive_is_refused_as_a_shortage() {
    let env = BTreeMap::from([(
        "PLANGRAPH_WORKTREE_MOUNTS".to_owned(),
        "/fixture/first-small".to_owned(),
    )]);
    let run: Run = serde_json::from_value(json!({"host":HOST,"role":"implement",
        "status":"running"}))
    .unwrap();
    let sample = |mount: &Path| Ok(room(mount));
    let runs = [run];
    let probe = Mounts(vec![]);
    let refused = next_drives(&env, HOST, &runs, &Policy::default(), sample, &probe).unwrap_err();
    assert_eq!(refused.kind(), io::ErrorKind::StorageFull, "{refused}");
}

#[test]
fn a_work_drive_that_is_gone_fails_the_tick() {
    let result = tick_on(&["/fixture/gone"], false, None);
    assert_eq!(result["decision"], "refused", "{result}");
    assert_eq!(result["error"], true, "{result}");
    // A drive without room is a routine refusal.
    let full = tick_on(&["/fixture/only-small", "/fixture/gone"], false, None);
    assert_eq!(full["slots"], 1, "{full}");
    assert_eq!(full["error"], true, "{full}");
    let routine = two_item_tick(false, None);
    assert_eq!(routine["error"], Value::Null, "{routine}");
}

/// Oversight reads `reason` when a tick reports an error after starting work.
#[test]
fn a_drive_fault_after_one_start_names_the_fault_in_live_and_dry_ticks() {
    for receipt in [None, Some(json!({"status":"running"}))] {
        let result = tick_on(&["/fixture/only-small", "/fixture/gone"], false, receipt);
        assert_eq!(result["slots"], 1, "{result}");
        assert_eq!(result["error"], true, "{result}");
        let reason = result["reason"].as_str().expect("fault reason");
        assert!(
            reason.starts_with("disk_low:") && reason.contains("/fixture/gone"),
            "{result}"
        );
        assert_eq!(result["stopped"], reason, "{result}");
    }
}

/// A floor of 75 GB on ordered drives with 79 and 70 GB free: one writer still to build moves the
/// next start to the second drive, which is below the floor.
#[test]
fn the_disk_floor_is_read_on_the_drive_the_start_would_use() {
    let drives = ["/fixture/first", "/fixture/second"];
    let list = std::env::join_paths(drives).unwrap();
    let env: BTreeMap<String, String> = [
        ("PLANGRAPH_WORKTREE_MOUNTS", list.to_str().unwrap()),
        ("PLANGRAPH_WORKTREE_DRIVE_POLICY", "ordered:8:8"),
    ]
    .map(|(key, value)| (key.to_owned(), value.to_owned()))
    .into();
    let sample = |mount: &Path| {
        let free = if mount.ends_with("first") { 79 } else { 70 };
        Ok(DiskSpace {
            free: free * GB,
            total: 1000 * GB,
        })
    };
    let policy = Policy {
        disk_floor_bytes: 75 * GB,
        ..Policy::default()
    };
    let probe = Mounts(vec![]);
    may_start(&env, HOST, &[], &policy, sample, &probe).unwrap();
    let run: Run = serde_json::from_value(json!({"host":HOST,"role":"implement",
        "status":"running","cwd":pg_worker_core::work_disks::worktree_root(Path::new(drives[0]))
            .join("run")}))
    .unwrap();
    let Err(NoStart::Full(reason)) = may_start(&env, HOST, &[run], &policy, sample, &probe) else {
        panic!("the second drive is below the floor");
    };
    for part in [
        "/fixture/second",
        "below the disk floor",
        "70 GB free",
        "75 GB asked",
    ] {
        assert!(reason.contains(part), "{reason}");
    }
}
