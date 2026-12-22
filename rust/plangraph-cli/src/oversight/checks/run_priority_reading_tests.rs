//! What one reading of a process means: there, gone or unreadable.
use super::{found, spawned, Host, Observation, PS, UNSET};
use crate::oversight::{
    probe::{CommandOutput, Disk, FileRead, Metadata, Probe},
    probe_fake::FakeProbe,
};
use std::{
    ffi::c_long,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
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
    host.stat(11, 1100);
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

/// A host whose processes are others once `ps` has run.
struct Changing<'a> {
    before: &'a FakeProbe,
    after: FakeProbe,
    ran: AtomicBool,
}

impl Changing<'_> {
    fn now(&self) -> &FakeProbe {
        if self.ran.load(Ordering::SeqCst) {
            &self.after
        } else {
            self.before
        }
    }
}

impl Probe for Changing<'_> {
    fn file_chunk(
        &self,
        path: &Path,
        expected: Option<(u64, u64)>,
        offset: u64,
    ) -> Result<Option<FileRead>, String> {
        self.now().file_chunk(path, expected, offset)
    }

    fn stat(&self, path: &Path) -> Result<Option<Metadata>, String> {
        self.now().stat(path)
    }

    fn list_dir(&self, path: &Path) -> Result<Vec<PathBuf>, String> {
        self.now().list_dir(path)
    }

    fn run(&self, program: &str, args: &[&str]) -> Result<CommandOutput, String> {
        let output = self.before.run(program, args);
        self.ran.store(true, Ordering::SeqCst);
        output
    }

    fn statvfs(&self, path: &Path) -> Result<Disk, String> {
        self.now().statvfs(path)
    }

    fn io_priority(&self, pid: u32) -> Option<c_long> {
        self.now().io_priority(pid)
    }

    fn http_get(&self, path: &str, authenticated: bool) -> Result<Vec<u8>, String> {
        self.now().http_get(path, authenticated)
    }
}

/// Observe `host` while `ps` runs, after which the processes are those of `after`.
fn across_ps(host: &mut Host, after: Host) -> Observation {
    host.probe
        .commands
        .insert(PS.into(), (0, host.rows.clone()));
    host.observe_with(&Changing {
        before: &host.probe,
        after: after.probe,
        ran: AtomicBool::new(false),
    })
}

#[test]
fn a_pid_taken_by_another_process_across_the_listing_is_left_out() {
    // A cgroup member: 13 is another process after `ps`, 14 is gone.
    let mut host = Host::new();
    let group = tempfile::tempdir().unwrap();
    std::fs::write(group.path().join("cgroup.procs"), "11\n13\n14\n").unwrap();
    host.grouped("run-a", 11, group.path());
    for pid in [11, 13, 14] {
        host.process(pid, 1, 0, UNSET, "node");
    }
    let mut after = Host::new();
    after.process(11, 1, 0, UNSET, "node");
    after.process(13, 1, 0, UNSET, "node");
    after.stat(13, 9999);
    let observation = across_ps(&mut host, after);
    assert!(observation.complete);
    assert_eq!(
        found(&observation),
        [(
            "run-a",
            "run run-a stands above agent priority: node (pid 11, nice 0, io none 0)"
        )]
    );

    // A leader without a cgroup: the rows under its PID are another process's tree.
    let mut host = Host::new();
    host.record("run-b", &spawned("run-b", 21));
    host.process(21, 1, 0, UNSET, "bash");
    host.process(22, 21, 0, UNSET, "make");
    let mut after = Host::new();
    after.process(22, 21, 0, UNSET, "make");
    after.stat(21, 9999);
    let observation = across_ps(&mut host, after);
    assert!(observation.complete);
    assert_eq!(found(&observation), []);
}
