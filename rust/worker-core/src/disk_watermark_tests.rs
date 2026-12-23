use super::*;
use crate::run::record_io::staged;

/// Incomplete refreshes leave the preceding directory sample and timestamp intact.
#[test]
fn round3_partial_watermark_preserves_last_complete_sample() {
    let a = PathBuf::from("/fixture/a");
    let b = PathBuf::from("/fixture/b");
    let roots = BTreeMap::from([(a.clone(), 7), (b.clone(), 7)]);
    let mut active = BTreeMap::new();
    assert_eq!(
        observe(&mut active, &roots, 100, |_| Ok((10, 100)), |_, _| Some(42)),
        [7]
    );
    assert!(observe(
        &mut active,
        &roots,
        101,
        |_| Ok((8, 100)),
        |path, _| { (path == a).then_some(99) }
    )
    .is_empty());
    let sample = &active[&7];
    assert_eq!(sample.free, 8);
    assert_eq!(sample.measured_at, Some(100));
    assert_eq!(sample.directories.len(), 2);
    assert!(sample
        .directories
        .iter()
        .all(|directory| directory.bytes == 42));
    observe(&mut active, &roots, 102, |_| Ok((7, 100)), |_, _| Some(88));
    assert_eq!(active[&7].measured_at, Some(102));
}

/// Maintenance on an untracked device still contributes to persisted reclaimed bytes.
#[test]
fn alpha_regression_hygiene_persists_reclaimed_copy_bytes() {
    let state = tempfile::tempdir().unwrap();
    let mut report = HygieneReport::new(std::time::Duration::ZERO, false);
    report.summary.freed_bytes = 2048;
    let (row, queued) = report.persist(state.path(), || panic!("no pressure event"));
    queued.unwrap();
    let row: serde_json::Value = serde_json::from_slice(&row.unwrap()).unwrap();
    assert_eq!(row["freed_bytes"], 2048);
}

/// A pass that runs out of room cannot erase another root's growth baseline.
#[test]
fn alpha_regression_partial_disk_pass_keeps_the_complete_growth_sample() {
    let fixture = tempfile::tempdir().unwrap();
    let state = fixture.path().join("state");
    let a = fixture.path().join("a");
    let b = fixture.path().join("b");
    for path in [&a, &b] {
        std::fs::create_dir(path).unwrap();
    }
    let paths = [a.as_path(), b.as_path()];
    let sample = |_: &Path| Ok((80, 100));
    record_sampled(&state, paths, 1, sample, &|| true, &[]).unwrap();
    let file = state.join("disk-growth.json");
    let before = std::fs::read(&file).unwrap();
    let calls = std::cell::Cell::new(0);
    let cached = KeptPath {
        path: a.clone(),
        device: Some(a.metadata().unwrap().dev()),
        bytes: Some(0),
        bytes_is_lower_bound: false,
        reason: "fixture",
    };
    record_sampled(
        &state,
        paths,
        2,
        sample,
        &|| {
            calls.set(calls.get() + 1);
            calls.get() == 1
        },
        &[cached],
    )
    .unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), before);
    std::fs::remove_dir(&b).unwrap();
    record_sampled(&state, paths, 3, sample, &|| true, &[]).unwrap();
    assert_eq!(std::fs::read(file).unwrap(), before);
}
use std::cell::Cell;

fn roots() -> BTreeMap<PathBuf, u64> {
    BTreeMap::from([
        (PathBuf::from("/fixture/worktrees"), 1),
        (PathBuf::from("/fixture/build"), 1),
        (PathBuf::from("/fixture/scratch"), 1),
        (PathBuf::from("/fixture/pool"), 1),
        (PathBuf::from("/fixture/tmp"), 1),
        (PathBuf::from("/fixture/cache"), 1),
        (PathBuf::from("/offline/build"), 2),
    ])
}

fn pulse(
    active: &mut BTreeMap<u64, Alert>,
    free: &Cell<u64>,
    now: u64,
    measure: impl Fn(&Path, u64) -> u64,
) -> Vec<u64> {
    observe(
        active,
        &roots(),
        now,
        |path| {
            Ok((
                if path.starts_with("/fixture") {
                    free.get()
                } else {
                    20
                },
                100,
            ))
        },
        |path, device| Some(measure(path, device)),
    )
}

fn sizes(path: &Path, device: u64) -> u64 {
    assert_eq!(device, 1);
    match path.file_name().unwrap().to_str().unwrap() {
        "tmp" => 50,
        "build" => 40,
        "scratch" => 30,
        "worktrees" => 20,
        "pool" => 10,
        "cache" => 5,
        _ => panic!("root on a separate filesystem"),
    }
}

#[test]
fn watermark_ranks_five_same_filesystem_roots_at_86_percent() {
    let free = Cell::new(16);
    let mut active = BTreeMap::new();
    assert!(pulse(&mut active, &free, 1, sizes).is_empty());
    free.set(14);
    assert_eq!(pulse(&mut active, &free, 2, sizes), [1]);
    let alert = &active[&1];
    assert_eq!(
        (alert.free, alert.total, alert.measured_at),
        (14, 100, Some(2))
    );
    assert_eq!(
        alert
            .directories
            .iter()
            .map(|row| (row.path.as_path(), row.bytes))
            .collect::<Vec<_>>(),
        [
            (Path::new("/fixture/tmp"), 50),
            (Path::new("/fixture/build"), 40),
            (Path::new("/fixture/scratch"), 30),
            (Path::new("/fixture/worktrees"), 20),
            (Path::new("/fixture/pool"), 10),
        ]
    );
}

#[test]
fn watermark_rearms_at_exactly_85_percent() {
    let free = Cell::new(14);
    let mut active = BTreeMap::new();
    assert_eq!(pulse(&mut active, &free, 1, sizes), [1]);
    free.set(15);
    assert!(pulse(&mut active, &free, 2, sizes).is_empty());
    assert!(active.is_empty(), "85% used is recovery");
    free.set(14);
    assert_eq!(pulse(&mut active, &free, 3, sizes), [1]);
}

#[test]
fn a_hot_filesystem_is_measured_again_on_every_pass() {
    let free = Cell::new(10);
    let mut active = BTreeMap::new();
    assert_eq!(pulse(&mut active, &free, 1, sizes), [1]);
    assert!(pulse(&mut active, &free, 2, |_, _| 7).is_empty());
    let alert = &active[&1];
    assert_eq!(alert.measured_at, Some(2));
    assert!(alert.directories.iter().all(|row| row.bytes == 7));
}

#[test]
fn rows_without_a_timestamp_still_load_and_the_next_hot_pass_replaces_them() {
    let mut active: BTreeMap<u64, Alert> = serde_json::from_str(
        r#"{"1":{"free":10,"total":100,"directories":[{"path":"/old","bytes":1}]}}"#,
    )
    .unwrap();
    assert_eq!(active[&1].measured_at, None);
    let free = Cell::new(10);
    assert!(pulse(&mut active, &free, 9, sizes).is_empty());
    assert_eq!(active[&1].measured_at, Some(9));
    assert_ne!(active[&1].directories[0].path, Path::new("/old"));
}

#[test]
fn record_crossings_refreshes_the_file_while_the_device_key_stays_the_same() {
    let state = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    let device = root.path().metadata().unwrap().dev().to_string();
    let hot = |_: &Path| Ok((10, 100));
    let paths = [root.path()];
    let events = record_sampled(state.path(), paths, 100, hot, &|| true, &[]).unwrap();
    assert_eq!(events.len(), 1);
    let file = state.path().join("disk-watermarks.json");
    let read =
        || -> serde_json::Value { serde_json::from_slice(&fs::read(&file).unwrap()).unwrap() };
    assert_eq!(read()[&device]["measured_at"], 100);
    assert!(record_sampled(state.path(), paths, 200, hot, &|| true, &[])
        .unwrap()
        .is_empty());
    assert_eq!(read()[&device]["measured_at"], 200);
    let cool = |_: &Path| Ok((15, 100));
    assert!(
        record_sampled(state.path(), paths, 300, cool, &|| true, &[])
            .unwrap()
            .is_empty()
    );
    assert!(read().as_object().unwrap().is_empty());
}

#[test]
fn fast_growth_names_the_directories_even_below_the_usage_watermark() {
    let state = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    let busy = root.path().join("compiler-cache");
    let idle = root.path().join("stable-cache");
    fs::create_dir(&busy).unwrap();
    fs::create_dir(&idle).unwrap();
    let device = busy.metadata().unwrap().dev();
    let kept = |bytes| {
        [
            KeptPath {
                path: busy.clone(),
                device: Some(device),
                bytes: Some(bytes),
                bytes_is_lower_bound: false,
                reason: "fixture",
            },
            KeptPath {
                path: idle.clone(),
                device: Some(device),
                bytes: Some(4096),
                bytes_is_lower_bound: false,
                reason: "fixture",
            },
        ]
    };
    let sample = |_: &Path| Ok((40 << 30, 100 << 30));
    let paths = [busy.as_path(), idle.as_path()];
    assert!(
        record_sampled(state.path(), paths, 100, sample, &|| true, &kept(4096))
            .unwrap()
            .is_empty()
    );
    let events =
        record_sampled(state.path(), paths, 160, sample, &|| true, &kept(2 << 30)).unwrap();
    assert_eq!(events.len(), 1);
    assert!(events[0].contains("disk growth"));
    assert!(events[0].contains("compiler-cache"));
    assert!(!events[0].contains("stable-cache"));
}

#[test]
fn an_interrupted_second_removal_leaves_the_first_result_durable() {
    let state = tempfile::tempdir().unwrap();
    let first = state.path().join("fixture-first");
    let second = state.path().join("fixture-second");
    fs::write(&first, "first").unwrap();
    fs::write(&second, "second").unwrap();

    let remove = crate::cleanup_policy::remove;
    remove(&first, None, Some(state.path()), "fixture", || {
        fs::remove_file(&first)
    })
    .unwrap();
    let stopped = std::panic::catch_unwind(|| {
        crate::cleanup_policy::remove::<()>(&second, None, Some(state.path()), "fixture", || {
            panic!("fixture interrupted after authorization")
        })
    });
    assert!(stopped.is_err());

    let journal = fs::read_to_string(state.path().join("cleanup.ndjson")).unwrap();
    let records: Vec<serde_json::Value> = journal
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(records.len(), 3);
    assert_eq!(records[1]["event"], "removed");
    assert_eq!(records[1]["path"].as_str(), first.to_str());
    assert_eq!(records[2]["event"], "removal-started");
    assert_eq!(records[2]["path"].as_str(), second.to_str());
    assert!(second.is_file());
}

/// Sampling limits and a damaged growth journal cannot suppress a free-space crossing.
#[test]
fn round_two_watermark_survives_optional_measurement_failures() {
    for corrupt in [false, true] {
        let state = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let calls = std::cell::Cell::new(0);
        if corrupt {
            std::fs::write(state.path().join("disk-growth.json"), "invalid").unwrap();
        }
        let events = record_sampled(
            state.path(),
            [root.path()],
            100,
            |_| Ok((10, 100)),
            &|| {
                calls.set(calls.get() + 1);
                corrupt || calls.get() <= 1
            },
            &[],
        )
        .unwrap();
        assert!(events
            .iter()
            .any(|event| event.starts_with("disk watermark")));
    }
}

/// One pass over a hot root whose budget ends for good once `over` says so, given the state
/// folder and whether the capacity probe ran: the files it left and the kinds of its events.
fn pass_until(over: impl Fn(&Path, bool) -> bool) -> (Vec<String>, Vec<String>) {
    let fixture = tempfile::tempdir().unwrap();
    let state = fixture.path().join("state");
    let root = fixture.path().join("root");
    std::fs::create_dir(&root).unwrap();
    let probed = std::cell::Cell::new(false);
    let sample = |_: &Path| {
        probed.set(true);
        Ok((10, 100))
    };
    let ended = std::cell::Cell::new(false);
    let room = || {
        ended.set(ended.get() || over(&state, probed.get()));
        !ended.get()
    };
    let events = record_sampled(&state, [root.as_path()], 1, sample, &room, &[]).unwrap();
    let mut files: Vec<String> = std::fs::read_dir(&state)
        .unwrap()
        .map(|row| row.unwrap().file_name().into_string().unwrap())
        .filter(|name| !name.ends_with(".plangraph-lock"))
        .collect();
    files.sort();
    let kind = |event: &String| event.split(" device=").next().unwrap().to_owned();
    (files, events.iter().map(kind).collect())
}

const CROSSED: &str = "disk watermark 85%";
const UNSTORED: &str = "watermark record not stored: disk measurement budget exhausted";
const UNGROWN: &str = "disk growth unavailable: disk measurement budget exhausted";

#[test]
fn a_watermark_synced_past_the_budget_is_not_published() {
    let watermark = |state: &Path, _| staged(&state.join("disk-watermarks.json"));
    let (files, events) = pass_until(watermark);
    assert!(files.is_empty(), "{files:?}");
    assert_eq!(events, [UNSTORED, CROSSED, UNGROWN]);
}

#[test]
fn a_growth_sample_synced_past_the_budget_is_not_published() {
    let growth = |state: &Path, _| staged(&state.join("disk-growth.json"));
    let (files, events) = pass_until(growth);
    assert_eq!(files, ["disk-watermarks.json"]);
    assert_eq!(events, [CROSSED, UNGROWN]);
}

#[test]
fn a_capacity_probe_past_the_budget_stores_nothing() {
    // The budget ends during the probe: its sample is dropped.
    let (files, events) = pass_until(|_, probed| probed);
    assert!(files.is_empty(), "{files:?}");
    assert_eq!(events, [UNGROWN]);
    // Late before the probe already: the crossing is still reported.
    let (files, events) = pass_until(|_, _| true);
    assert!(files.is_empty(), "{files:?}");
    assert_eq!(events, [UNSTORED, CROSSED]);
}
