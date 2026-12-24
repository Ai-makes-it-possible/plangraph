//! What one reading of a process means: there, gone or unreadable.
use super::{found, spawned, Host, Observation, LOWERED, PS, UNSET};
use crate::oversight::{
    probe::{CommandOutput, Disk, FileRead, Metadata, Probe, SystemProbe},
    probe_fake::FakeProbe,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::c_long,
    io,
    path::{Path, PathBuf},
    sync::Mutex,
};

#[test]
fn only_a_gone_process_is_left_out_and_an_unreadable_one_leaves_the_run_incomplete() {
    let mut host = Host::new();
    host.record("run-a", &spawned("run-a", 11));
    host.process(11, 1, 0, UNSET, "node");
    host.process(12, 11, 0, UNSET, "cargo");
    let unread = |host: &mut Host| {
        let observation = host.observe();
        assert!(!observation.complete);
        assert_eq!(found(&observation), []);
        assert_eq!(
            observation.blind.as_deref(),
            Some("process of run run-a not read")
        );
    };
    // The leader: a failed read, then a line that does not parse.
    host.probe.reads_fail = true;
    unread(&mut host);
    host.probe.reads_fail = false;
    host.probe.file("/proc/11/stat", 1, 0, "11 (node)");
    unread(&mut host);
    // A member.
    host.stat(11, 1, 0, 1100, "node");
    host.probe.file("/proc/12/stat", 1, 0, "12 (cargo)");
    unread(&mut host);
    host.probe.files.remove(Path::new("/proc/12/stat"));
    let observation = host.observe();
    assert!(observation.complete);
    assert_eq!(found(&observation).len(), 1);
}

#[test]
fn a_missing_cgroup_listing_is_incomplete_while_the_leader_lives() {
    let mut host = Host::new();
    let group = tempfile::tempdir().unwrap();
    host.grouped("run-a", 11, group.path());
    host.process(11, 1, 0, UNSET, "node");
    let observation = host.observe();
    assert!(!observation.complete);
    assert_eq!(
        observation.blind.as_deref(),
        Some("cgroup of run run-a not read")
    );
    host.probe.files.remove(Path::new("/proc/11/stat"));
    let observation = host.observe();
    assert!(observation.complete);
    assert_eq!(found(&observation), []);
}

/// A host that changes while the check reads it.
#[derive(Default)]
struct Changing {
    before: FakeProbe,
    /// What a PID's line says once its I/O priority was read.
    after: FakeProbe,
    taken: Mutex<BTreeSet<PathBuf>>,
    /// A cgroup listing as it stands after the first priority was read.
    relisted: Option<(PathBuf, &'static str)>,
    /// A line whose process ends after its file was opened.
    ending: Option<PathBuf>,
}

impl Probe for Changing {
    fn file_chunk(
        &self,
        path: &Path,
        expected: Option<(u64, u64)>,
        offset: u64,
    ) -> io::Result<Option<FileRead>> {
        if self.ending.as_deref() == Some(path) {
            return Err(io::Error::from_raw_os_error(libc::ESRCH));
        }
        let taken = self.taken.lock().unwrap().contains(path);
        let host = if taken { &self.after } else { &self.before };
        host.file_chunk(path, expected, offset)
    }

    fn stat(&self, path: &Path) -> Result<Option<Metadata>, String> {
        self.before.stat(path)
    }

    fn list_dir(&self, path: &Path) -> Result<Vec<PathBuf>, String> {
        self.before.list_dir(path)
    }

    fn run_within(
        &self,
        program: &str,
        args: &[&str],
        limit: std::time::Duration,
    ) -> Result<CommandOutput, String> {
        self.before.run_within(program, args, limit)
    }

    fn keeper_view(&self, path: &str, limit: std::time::Duration) -> Result<Vec<u8>, String> {
        self.before.keeper_view(path, limit)
    }

    fn statvfs(&self, path: &Path) -> Result<Disk, String> {
        self.before.statvfs(path)
    }

    fn io_priority(&self, pid: u32) -> Option<c_long> {
        let line = PathBuf::from(format!("/proc/{pid}/stat"));
        self.taken.lock().unwrap().insert(line);
        if let Some((group, members)) = &self.relisted {
            std::fs::write(group.join("cgroup.procs"), members).unwrap();
        }
        self.before.io_priority(pid)
    }

    fn http_get(&self, path: &str, authenticated: bool) -> Result<Vec<u8>, String> {
        self.before.http_get(path, authenticated)
    }
}

/// Observe `host` through a probe that `change` makes move underneath the check.
fn changing(mut host: Host, change: impl FnOnce(&mut Changing)) -> Observation {
    host.probe
        .commands
        .insert(PS.into(), (0, host.rows.clone()));
    let mut probe = Changing {
        before: std::mem::take(&mut host.probe),
        ..Changing::default()
    };
    change(&mut probe);
    host.observe_with(&probe)
}

#[test]
fn a_pid_reused_between_the_readings_gives_no_finding() {
    // Another process takes 13 between its two readings, and 14 ends.
    let mut host = Host::new();
    let group = tempfile::tempdir().unwrap();
    std::fs::write(group.path().join("cgroup.procs"), "11\n13\n14\n").unwrap();
    host.grouped("run-a", 11, group.path());
    host.process(11, 1, 10, LOWERED, "claude");
    host.process(13, 1, 0, UNSET, "node");
    host.process(14, 1, 0, UNSET, "node");
    let mut after = Host::new();
    after.process(11, 1, 10, LOWERED, "claude");
    after.stat(13, 1, 0, 9999, "other");
    let observation = changing(host, |probe| probe.after = after.probe);
    assert!(observation.complete);
    assert_eq!(found(&observation), []);
}

#[test]
fn a_pid_taken_before_its_first_reading_is_not_a_member() {
    // A cgroup: the process now holding 13 reads the same twice but is not listed again.
    let mut host = Host::new();
    let group = tempfile::tempdir().unwrap();
    std::fs::write(group.path().join("cgroup.procs"), "11\n13\n").unwrap();
    host.grouped("run-a", 11, group.path());
    host.process(11, 1, 10, LOWERED, "claude");
    host.process(13, 1, 0, UNSET, "other");
    let mut after = Host::new();
    after.process(11, 1, 10, LOWERED, "claude");
    after.process(13, 1, 0, UNSET, "other");
    let listing = group.path().to_path_buf();
    let observation = changing(host, |probe| {
        probe.after = after.probe;
        probe.relisted = Some((listing, "11\n"));
    });
    assert!(observation.complete);
    assert_eq!(found(&observation), []);

    // A tree: the row says child of 21, the line of the process now holding 22 does not.
    let mut host = Host::new();
    host.record("run-b", &spawned("run-b", 21));
    host.process(21, 1, 10, LOWERED, "bash");
    host.process(22, 21, 0, UNSET, "make");
    host.stat(22, 1, 0, 9999, "other");
    let observation = host.observe();
    assert!(observation.complete);
    assert_eq!(found(&observation), []);
}

#[test]
fn a_process_that_ends_while_its_line_is_read_is_gone_not_unreadable() {
    for pid in [11, 12] {
        let mut host = Host::new();
        host.record("run-a", &spawned("run-a", 11));
        host.process(11, 1, 10, LOWERED, "node");
        host.process(12, 11, 0, UNSET, "cargo");
        let ending = PathBuf::from(format!("/proc/{pid}/stat"));
        let observation = changing(host, |probe| probe.ending = Some(ending));
        assert!(observation.complete);
        assert_eq!(found(&observation), []);
    }
    // The system probe hands the error on with its number: reading unmapped memory is EIO.
    let probe = SystemProbe {
        env: BTreeMap::new(),
    };
    let error = probe
        .file_chunk(Path::new("/proc/self/mem"), None, 0)
        .unwrap_err();
    assert_eq!(error.raw_os_error(), Some(libc::EIO));
}
