use super::*;
use std::collections::BTreeMap;

#[derive(Default)]
pub(crate) struct Fake {
    pub(crate) masks: BTreeMap<i32, CpuSet>,
    refused: Option<(i32, i32)>,
}

impl Fake {
    /// Fail every `set` of `tid` with `errno`.
    pub(crate) fn refuse(&mut self, tid: i32, errno: i32) {
        self.refused = Some((tid, errno));
    }
}

impl Affinity for Fake {
    fn get(&mut self, tid: i32) -> io::Result<CpuSet> {
        self.masks
            .get(&tid)
            .cloned()
            .ok_or_else(|| io::Error::from_raw_os_error(libc::ESRCH))
    }

    fn set(&mut self, tid: i32, cpus: &CpuSet) -> io::Result<()> {
        if let Some((_, error)) = self.refused.filter(|(refused, _)| *refused == tid) {
            return Err(io::Error::from_raw_os_error(error));
        }
        self.masks.insert(tid, cpus.clone());
        Ok(())
    }
}

/// A `/proc` with one process per `(pid, uid, tids)`.
pub(crate) fn proc_fixture(processes: &[(i32, u32, &[i32])]) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("self")).unwrap();
    for (pid, uid, tids) in processes {
        let process = root.path().join(pid.to_string());
        for tid in *tids {
            fs::create_dir_all(process.join("task").join(tid.to_string())).unwrap();
        }
        let status = format!("Name:\tfixture\nUid:\t{uid}\t0\t0\t0\n");
        fs::write(process.join("status"), status).unwrap();
    }
    root
}

pub(crate) fn set(cpus: impl IntoIterator<Item = usize>) -> CpuSet {
    cpus.into_iter().collect()
}

#[test]
fn narrowing_and_widening_keep_deliberate_narrower_pins() {
    let online = set(0..32);
    let narrow = budget_set(&online, 6);
    let wide = budget_set(&online, 24);
    assert_eq!(narrow, set(26..32));
    let root = proc_fixture(&[(10, 1000, &[10, 11, 12, 13]), (20, 0, &[20])]);
    let mut fake = Fake::default();
    fake.masks.extend([
        (10, online.clone()),
        (11, set([30, 31])),
        (12, set([0, 1])),
        (13, set([25, 26])),
        (20, online.clone()),
    ]);
    let report = sweep(root.path(), 1000, &Rule::Narrow(&narrow), &mut fake).unwrap();
    assert_eq!((report.threads, report.changed.len()), (4, 3));
    assert!(report.failed.is_empty());
    assert_eq!(fake.masks[&10], narrow);
    assert_eq!(fake.masks[&11], set([30, 31]));
    assert_eq!(
        fake.masks[&12], narrow,
        "an empty intersection gets the set"
    );
    assert_eq!(fake.masks[&13], set([26]));
    assert_eq!(fake.masks[&20], online, "another account is not touched");

    let pins = Pins::new();
    let rule = Rule::Widen {
        budget: &wide,
        previous: &narrow,
        pins: &pins,
    };
    let report = sweep(root.path(), 1000, &rule, &mut fake).unwrap();
    assert_eq!(report.changed.len(), 2);
    assert_eq!(fake.masks[&10], wide);
    assert_eq!(fake.masks[&12], wide);
    assert_eq!(fake.masks[&11], set([30, 31]));
    assert_eq!(fake.masks[&13], set([26]));

    let report = sweep(root.path(), 1000, &Rule::Release(&online), &mut fake).unwrap();
    assert_eq!(report.changed.len(), 4);
    assert!((10..14).all(|tid| fake.masks[&tid] == online));
}

#[test]
fn an_exited_thread_is_silent_and_a_refusal_is_named() {
    let online = set(0..8);
    let root = proc_fixture(&[(10, 1000, &[10, 11])]);
    let mut fake = Fake::default();
    fake.refuse(10, libc::EPERM);
    fake.masks.insert(10, online.clone());
    let budget = budget_set(&online, 6);
    let report = sweep(root.path(), 1000, &Rule::Narrow(&budget), &mut fake).unwrap();
    assert_eq!((report.threads, report.changed.len()), (2, 0));
    assert!(report.failed[0].starts_with("tid 10:"), "{report:?}");
    let error = report.outcome("start").unwrap_err();
    assert!(error.contains("failed=1\n  tid 10:"), "{error}");
}

#[test]
fn an_unreadable_process_is_a_miss_and_a_binary_name_is_not() {
    let online = set(0..8);
    let budget = budget_set(&online, 6);
    let root = proc_fixture(&[(10, 1000, &[10]), (11, 1000, &[11]), (12, 1000, &[12])]);
    // 11 has a task list that cannot be read, 12 a process name that is not UTF-8.
    fs::remove_dir_all(root.path().join("11/task")).unwrap();
    fs::write(root.path().join("11/task"), "").unwrap();
    fs::write(
        root.path().join("12/status"),
        b"Name:\t\xff\xfe\nUid:\t1000\t1000\t1000\t1000\n",
    )
    .unwrap();
    let mut fake = Fake::default();
    fake.masks
        .extend([(10, online.clone()), (12, online.clone())]);
    let report = sweep(root.path(), 1000, &Rule::Narrow(&budget), &mut fake).unwrap();
    assert_eq!(fake.masks[&12], budget);
    assert_eq!(report.failed.len(), 1, "{report:?}");
    assert!(report.failed[0].starts_with("pid 11 task:"), "{report:?}");
}

#[test]
fn cpu_lists_parse_and_a_small_host_clamps_the_budget() {
    assert_eq!(parse_cpu_list("0-2,8\n"), Some(set([0, 1, 2, 8])));
    for bad in ["", "3-1", "a", "0-"] {
        assert_eq!(parse_cpu_list(bad), None, "{bad:?}");
    }
    assert_eq!(budget_set(&set(0..4), 24), set(0..4));
}

/// The real kernel calls, on a child this test owns and on nothing else.
#[cfg(target_os = "linux")]
#[test]
fn real_affinity_pins_and_releases_only_the_own_child() {
    struct Child(std::process::Child);
    impl Drop for Child {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let child = Child(
        std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .unwrap(),
    );
    let pid = i32::try_from(child.0.id()).unwrap();
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    let root = proc_fixture(&[(pid, uid, &[pid])]);
    let mut affinity = LinuxAffinity;
    let allowed = affinity.get(pid).unwrap();
    assert!(allowed.len() > 1, "a pin shows only with two CPUs allowed");
    let budget = budget_set(&allowed, 1);
    let report = sweep(root.path(), uid, &Rule::Narrow(&budget), &mut affinity).unwrap();
    assert_eq!((report.threads, report.changed.len()), (1, 1), "{report:?}");
    assert_eq!(affinity.get(pid).unwrap(), budget);
    sweep(root.path(), uid, &Rule::Release(&allowed), &mut affinity).unwrap();
    assert_eq!(affinity.get(pid).unwrap(), allowed);
}
