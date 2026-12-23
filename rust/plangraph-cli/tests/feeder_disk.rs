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

const GB: u64 = 1_000_000_000;

/// Mounted drives of 1000 GB each: `a-small` has 65 GB free, any other 500 GB.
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
    let small = path.to_string_lossy().contains("a-small");
    DiskSpace {
        free: if small { 65 * GB } else { 500 * GB },
        total: 1000 * GB,
    }
}

/// A launcher whose drive question is the feeder's own, on fixture drives.
struct Disks {
    env: BTreeMap<String, String>,
    mounts: Mounts,
}

impl Launch for Disks {
    fn claim(&mut self, _: &str) -> Result<u64, ClaimError> {
        unreachable!("a trial tick claims nothing")
    }
    fn start(&mut self, _: &Value, _: &str, _: &BTreeMap<String, u64>) -> Result<Value, String> {
        unreachable!("a trial tick starts nothing")
    }
    fn release(&mut self, _: &str, _: u64) -> Result<(), String> {
        unreachable!("a trial tick releases nothing")
    }
    fn may_start(&mut self, runs: &[Run], policy: &Policy) -> Result<Option<PathBuf>, String> {
        let sample = |mount: &Path| Ok(room(mount));
        let drives = next_drives(&self.env, "dell", runs, policy, sample, &self.mounts)?;
        Ok(drives.build.and_then(|build| build.mount))
    }
}

/// 65 GB free of 1000 take one start; the second, beside that unbuilt writer, asks 80 GB.
#[test]
fn a_tick_asks_the_drive_again_before_its_second_start() {
    let env = BTreeMap::from([(
        "PLANGRAPH_WORKTREE_MOUNTS".to_owned(),
        "/fixture/a-small".to_owned(),
    )]);
    let mut launch = Disks {
        env,
        mounts: Mounts(vec![]),
    };
    let mut facts = facts("dell");
    facts.free_ram_bytes = 64 * GB;
    let checkout = pg_worker_core::git_test_support::main_checkout();
    let items = vec![
        item("ALPHA", 9, &["src/a.rs"]),
        item("BETA", 8, &["src/b.rs"]),
    ];
    let result = tick(
        &ready(items),
        &[],
        &facts,
        &policy(1),
        "rules",
        checkout.path().to_str().unwrap(),
        "/reviews",
        true,
        &mut launch,
    );
    assert_eq!(result["slots"], 1, "{result}");
    assert_eq!(result["would_start"].as_array().unwrap().len(), 1);
    let stopped = result["stopped"].as_str().unwrap();
    for part in ["disk_low:", "a-small", "65 GB free", "80 GB asked"] {
        assert!(stopped.contains(part), "{stopped}");
    }
    assert_eq!(result["refusals"], json!([stopped]));
}

/// The first drive of an ordered list is full for one more start: the feeder names the second.
#[test]
fn the_feeder_names_the_second_drive_when_the_first_has_too_little_room() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let drives = [root.join("a-small"), root.join("b-large")];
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
    let unbuilt: Run = serde_json::from_value(json!({"host":"dell-build","role":"implement",
        "status":"running","cargo_build":{"mount":drives[0]}}))
    .unwrap();
    let sample = |mount: &Path| Ok(room(mount));
    let chosen = next_drives(&env, "dell", &[unbuilt], &Policy::default(), sample, &probe).unwrap();
    assert!(chosen.work.unwrap().0.starts_with(&drives[1]));
    assert_eq!(chosen.build.unwrap().mount.as_ref(), Some(&drives[1]));
}
