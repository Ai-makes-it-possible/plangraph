use super::*;
use crate::slots::{GroupLiveness, GroupState, ProcessState, Ticket};

#[cfg(target_os = "linux")]
#[test]
fn restart_keeps_unverifiable_owners_and_mismatched_records() {
    let state = tempfile::tempdir().unwrap();
    let proc_root = tempfile::tempdir().unwrap();
    let owner_dir = proc_root.path().join(DAEMON.0.to_string());
    std::fs::create_dir(&owner_dir).unwrap();
    let stat = owner_dir.join("stat");
    let probe = slots::LinuxLiveness::new(proc_root.path(), proc_root.path());
    let run = "run-admission";
    owned_queued_record(state.path(), run, Some(DAEMON));
    seed(
        state.path(),
        vec![bound(run, unit_name(run))],
        vec![ticket(run)],
    );
    let before = table(state.path());

    // A present PID with no readable stat, and a malformed stat, are both unknown.
    assert!(release_pre_exec(state.path(), &probe, &Proof(Started::No))
        .unwrap()
        .is_empty());
    std::fs::write(&stat, "truncated").unwrap();
    assert!(release_pre_exec(state.path(), &probe, &Proof(Started::No))
        .unwrap()
        .is_empty());
    std::fs::remove_dir_all(&owner_dir).unwrap();

    let mut record = RunRecord::read(state.path(), run).unwrap();
    record.set(
        SLOT_OWNER,
        json!({"pid": DAEMON.0, "start_time": DAEMON.1 + 1}),
    );
    record.save().unwrap();
    assert!(release_pre_exec(state.path(), &probe, &Proof(Started::No))
        .unwrap()
        .is_empty());
    record.set(SLOT_OWNER, json!({"pid": DAEMON.0, "start_time": DAEMON.1}));
    record.set("status", json!("running"));
    record.save().unwrap();
    assert!(release_pre_exec(state.path(), &probe, &Proof(Started::No))
        .unwrap()
        .is_empty());
    assert_eq!(table(state.path()), before);

    record.set("status", json!("queued"));
    record.save().unwrap();
    assert_eq!(
        release_pre_exec(state.path(), &probe, &Proof(Started::No)).unwrap(),
        [run]
    );
    assert_eq!(table(state.path()), SlotTable::default());
}

#[test]
fn restart_frees_a_ticket_whose_record_was_created_first_and_never_started() {
    let d = tempfile::tempdir().unwrap();
    // The window after the ticket write: a queued record, a ticket, a dead daemon.
    record(d.path(), "run-w", None);
    let mut review = ticket("run-w");
    review.role = Role::Review;
    let mut row = bound("run-r", unit_name("run-r"));
    row.role = Role::Review;
    record(d.path(), "run-r", None);
    seed(d.path(), vec![row], vec![review]);
    let freed =
        release_pre_exec(d.path(), &Fake { owner_alive: false }, &Proof(Started::No)).unwrap();
    assert_eq!(freed, ["run-r", "run-w"]);
    assert_eq!(table(d.path()), SlotTable::default());
}

struct Fake {
    owner_alive: bool,
}
impl GroupLiveness for Fake {
    fn group_state(&self, _: &str) -> GroupState {
        GroupState::Unknown
    }
    fn process_alive(&self, pid: u32, start: u64) -> bool {
        self.owner_alive && (pid, start) == DAEMON
    }
    fn process_state(&self, pid: u32, start: u64) -> ProcessState {
        match ((pid, start) == DAEMON, self.owner_alive) {
            (true, true) => ProcessState::Alive,
            (true, false) => ProcessState::Dead,
            (false, _) => ProcessState::Unknown,
        }
    }
}
struct Proof(Started);
impl StartProof for Proof {
    fn scope_started(&self, _: &str) -> Started {
        self.0
    }
}
fn record(dir: &Path, id: &str, pid: Option<u32>) {
    let mut r = RunRecord::create(
        dir,
        id,
        "h",
        Default::default(),
        Status::Queued,
        finalize::now(),
    )
    .unwrap();
    if let Some(pid) = pid {
        r.set("pid", json!(pid));
    }
    r.set(SLOT_OWNER, json!({"pid": DAEMON.0, "start_time": DAEMON.1}));
    r.save().unwrap();
}
fn bound(id: &str, group: String) -> ActiveSlot {
    ActiveSlot {
        run_id: id.into(),
        pid: DAEMON.0,
        start_time: DAEMON.1,
        role: Role::Implement,
        class: SlotClass::Writer,
        repo_id: "repo".into(),
        seat_slot: None,
        group: Some(group),
        reservation_mb: 512,
        created_ms: 1,
        bound: true,
    }
}
fn ticket(id: &str) -> Ticket {
    Ticket {
        run_id: id.into(),
        pid: DAEMON.0,
        start_time: DAEMON.1,
        enqueued_ms: 1,
        role: Role::Implement,
        class: SlotClass::Writer,
        repo_id: "repo".into(),
        reservation_mb: 512,
    }
}
fn seed(dir: &Path, rows: Vec<ActiveSlot>, tickets: Vec<Ticket>) {
    slots::with_table(dir, Duration::from_secs(2), |t| {
        t.active = rows;
        t.queued = tickets;
    })
    .unwrap();
}

#[test]
fn restart_releases_a_proven_pre_exec_bind_and_its_ticket() {
    let d = tempfile::tempdir().unwrap();
    record(d.path(), "run-a", None);
    record(d.path(), "run-b", None);
    seed(
        d.path(),
        vec![bound("run-a", unit_name("run-a"))],
        vec![ticket("run-b")],
    );
    let freed =
        release_pre_exec(d.path(), &Fake { owner_alive: false }, &Proof(Started::No)).unwrap();
    assert_eq!(freed, ["run-a", "run-b"]);
    assert_eq!(table(d.path()), SlotTable::default());
}

#[test]
fn restart_keeps_a_live_started_or_unverifiable_binding() {
    let d = tempfile::tempdir().unwrap();
    record(d.path(), "run-a", None);
    seed(
        d.path(),
        vec![bound("run-a", unit_name("run-a"))],
        vec![ticket("run-a2")],
    );
    let before = table(d.path());
    let keeps = |live: bool, proof: Started| {
        let freed = release_pre_exec(d.path(), &Fake { owner_alive: live }, &Proof(proof)).unwrap();
        assert!(
            freed.is_empty(),
            "freed {freed:?} for live={live} proof={proof:?}"
        );
        assert_eq!(table(d.path()), before);
    };
    // The owning daemon is alive: it may be mid-launch.
    keeps(true, Started::No);
    // A scope of the run exists, or the probe cannot tell.
    keeps(false, Started::Yes);
    keeps(false, Started::Unknown);
    // The run record names a process: the run started.
    record(d.path(), "run-a", Some(1234));
    keeps(false, Started::No);
    // A record that carries the launch marker: the launcher may have spawned a process.
    let mut marked = RunRecord::read(d.path(), "run-a").unwrap();
    marked.set("pid", serde_json::Value::Null);
    marked.set(LAUNCH_STARTED, json!(1));
    marked.save().unwrap();
    keeps(false, Started::No);
    // No record at all is no proof (the ticket of run-a2 has none either).
    std::fs::remove_dir_all(d.path().join("runs")).unwrap();
    keeps(false, Started::No);
}

#[test]
fn restart_keeps_a_row_already_keyed_by_a_launched_process() {
    let d = tempfile::tempdir().unwrap();
    record(d.path(), "run-a", None);
    let mut row = bound("run-a", "/sys/fs/cgroup/pg-run-a.scope".into());
    row.pid = 4242;
    seed(d.path(), vec![row], vec![]);
    let before = table(d.path());
    let freed =
        release_pre_exec(d.path(), &Fake { owner_alive: false }, &Proof(Started::No)).unwrap();
    assert!(freed.is_empty());
    assert_eq!(table(d.path()), before);
}

#[test]
fn a_start_for_an_id_that_already_has_a_run_leaves_that_run_untouched() {
    let d = tempfile::tempdir().unwrap();
    let mut existing = RunRecord::create(
        d.path(),
        "run-5",
        "h",
        Default::default(),
        Status::Running,
        finalize::now(),
    )
    .unwrap();
    existing.set("pid", json!(4242));
    existing.save().unwrap();
    let before = RunRecord::read(d.path(), "run-5").unwrap().to_value();
    let (s, launcher) = supervisor(d.path(), 2);
    assert!(matches!(
        s.start(spec(d.path(), 5, "true")),
        Err(SupervisorError::Start(StartError::Admission(
            BindError::Exists
        )))
    ));
    assert_eq!(
        RunRecord::read(d.path(), "run-5").unwrap().to_value(),
        before
    );
    assert_eq!(launcher.calls.load(Ordering::SeqCst), 0);
    assert_eq!(table(d.path()), SlotTable::default());
}

#[test]
fn the_queued_record_names_the_daemon_that_created_it() {
    let d = tempfile::tempdir().unwrap();
    let (s, _launcher) = supervisor(d.path(), 1);
    s.start(spec(d.path(), 0, HOLD)).unwrap();
    until(|| status(d.path(), 0) == "running");
    let v = RunRecord::read(d.path(), "run-0").unwrap().to_value();
    assert_eq!(
        v[SLOT_OWNER],
        json!({"pid": DAEMON.0, "start_time": DAEMON.1})
    );
    std::fs::write(d.path().join("go"), "").unwrap();
    until(|| status(d.path(), 0) == "completed");
}

fn owned_queued_record(dir: &Path, id: &str, owner: Option<(u32, u64)>) {
    let base = owner
        .map(|(pid, start)| json!({SLOT_OWNER: {"pid": pid, "start_time": start}}))
        .map(|v| v.as_object().unwrap().clone())
        .unwrap_or_default();
    RunRecord::create(dir, id, "h", base, Status::Queued, finalize::now()).unwrap();
}

#[test]
fn restart_settles_a_queued_record_a_dead_daemon_abandoned_before_its_ticket() {
    let d = tempfile::tempdir().unwrap();
    // No ticket and no slot row: the crash came between the record and the ticket.
    owned_queued_record(d.path(), "run-lost", Some(DAEMON));
    // Records that must stay: another owner, no owner, a launch that began.
    owned_queued_record(d.path(), "run-other", Some((99, 5)));
    owned_queued_record(d.path(), "run-plain", None);
    owned_queued_record(d.path(), "run-began", Some(DAEMON));
    let mut began = RunRecord::read(d.path(), "run-began").unwrap();
    began.set(LAUNCH_STARTED, json!(1));
    began.save().unwrap();
    struct OnlyDaemonDead;
    impl GroupLiveness for OnlyDaemonDead {
        fn group_state(&self, _: &str) -> GroupState {
            GroupState::Unknown
        }
        fn process_alive(&self, pid: u32, _: u64) -> bool {
            pid != DAEMON.0
        }
        fn process_state(&self, pid: u32, start: u64) -> ProcessState {
            if (pid, start) == DAEMON {
                ProcessState::Dead
            } else {
                ProcessState::Alive
            }
        }
    }
    let settled = release_pre_exec(d.path(), &OnlyDaemonDead, &Proof(Started::No)).unwrap();
    assert_eq!(settled, ["run-lost"]);
    let state = |id: &str| RunRecord::read(d.path(), id).unwrap().to_value()["status"].clone();
    assert_eq!(state("run-lost"), "failed");
    for kept in ["run-other", "run-plain", "run-began"] {
        assert_eq!(state(kept), "queued", "{kept}");
    }
}

#[test]
fn a_run_directory_that_already_holds_a_prompt_is_claimed_not_refused() {
    let d = tempfile::tempdir().unwrap();
    let (s, launcher) = supervisor(d.path(), 2);
    // The daemon claims the id, then writes the prompt into the run directory, then starts.
    s.claim_run("run-6").unwrap();
    std::fs::write(d.path().join("runs/run-6/prompt.txt"), "prompt").unwrap();
    s.start(spec(d.path(), 6, "true")).unwrap();
    until(|| status(d.path(), 6) == "completed");
    assert_eq!(launcher.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        std::fs::read_to_string(d.path().join("runs/run-6/prompt.txt")).unwrap(),
        "prompt"
    );
    // A start that skipped the claim, in a directory that already holds files, also works.
    std::fs::create_dir_all(d.path().join("runs/run-7")).unwrap();
    std::fs::write(d.path().join("runs/run-7/prompt.txt"), "prompt").unwrap();
    s.start(spec(d.path(), 7, "true")).unwrap();
    until(|| status(d.path(), 7) == "completed");
}

#[test]
fn a_claim_of_another_owner_refuses_the_start_and_keeps_its_files() {
    let d = tempfile::tempdir().unwrap();
    let dir = d.path().join("runs/run-8");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("claim"), r#"{"pid":99,"start_time":5}"#).unwrap();
    std::fs::write(dir.join("prompt.txt"), "theirs").unwrap();
    let (s, launcher) = supervisor(d.path(), 2);
    assert!(matches!(
        s.claim_run("run-8"),
        Err(SupervisorError::Start(StartError::Admission(
            BindError::Exists
        )))
    ));
    assert!(matches!(
        s.start(spec(d.path(), 8, "true")),
        Err(SupervisorError::Start(StartError::Admission(
            BindError::Exists
        )))
    ));
    assert!(RunRecord::read(d.path(), "run-8").is_err());
    assert_eq!(
        std::fs::read_to_string(dir.join("prompt.txt")).unwrap(),
        "theirs"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("claim")).unwrap(),
        r#"{"pid":99,"start_time":5}"#
    );
    assert_eq!(launcher.calls.load(Ordering::SeqCst), 0);
}

/// A restart in another process id namespace reads every process id of the daemon as dead; the
/// lock on the ticket the supervisor made is what keeps its queued run.
#[cfg(target_os = "linux")]
#[test]
fn restart_keeps_a_queued_run_of_a_supervisor_whose_process_id_reads_dead() {
    let d = tempfile::tempdir().unwrap();
    let proc_root = tempfile::tempdir().unwrap();
    let (s, _launcher) = supervisor(d.path(), 1);
    s.start(spec(d.path(), 0, HOLD)).unwrap();
    until(|| status(d.path(), 0) == "running");
    s.start(spec(d.path(), 1, "true")).unwrap();
    until(|| table(d.path()).queued.iter().any(|t| t.run_id == "run-1"));
    let probe =
        slots::LinuxLiveness::new(proc_root.path(), proc_root.path()).with_tickets(d.path());
    assert_eq!(probe.process_state(DAEMON.0, DAEMON.1), ProcessState::Dead);
    let release = || release_pre_exec(d.path(), &probe, &Proof(Started::No)).unwrap();

    // The queued row of the slot table.
    assert!(release().is_empty());
    assert!(table(d.path()).queued.iter().any(|t| t.run_id == "run-1"));
    // The run record alone, as in the window between the record and its row.
    slots::with_table(d.path(), Duration::from_secs(2), |t| t.queued.clear()).unwrap();
    assert!(release().is_empty());
    assert_eq!(status(d.path(), 1), "queued");

    std::fs::write(d.path().join("go"), "").unwrap();
    until(|| status(d.path(), 1) == "completed");
}

/// Moving a row to the launched process needs no write of its ticket file, so neither a full
/// disk nor a failed table save can leave the two naming different holders.
#[cfg(target_os = "linux")]
#[test]
fn the_row_follows_the_launched_process_without_a_ticket_write() {
    use std::fs;
    let d = tempfile::tempdir().unwrap();
    let bind = SlotBind::new(bind_cfg(d.path()));
    bind.claim_run("run-k").unwrap();
    bind.hold("run-k").unwrap();
    bind.pending("run-k", None).unwrap();
    let reservation = bind.reserve("run-k").unwrap();
    let ticket_file = d.path().join("runs/run-k/holder.json");
    let before = fs::read(&ticket_file).unwrap();

    let keyed = || {
        let row = &table(d.path()).active[0];
        (row.pid, row.start_time)
    };
    bind.launched("run-k", 4242, 9, None);
    assert_eq!(keyed(), (4242, 9));
    assert_eq!(fs::read(&ticket_file).unwrap(), before);
    // Even a ticket file that nothing can be written over holds no row back.
    fs::remove_file(&ticket_file).unwrap();
    fs::create_dir(&ticket_file).unwrap();
    bind.launched("run-k", 4343, 10, None);
    assert_eq!(keyed(), (4343, 10));
    drop(reservation);
    assert!(table(d.path()).active.is_empty());
}

/// Make every save of the table fail, without waiting for its lock.
#[cfg(target_os = "linux")]
fn block_saves(dir: &Path) -> std::path::PathBuf {
    let temp = dir.join("slots.json.tmp");
    std::fs::create_dir(&temp).unwrap();
    std::fs::write(temp.join("block"), "").unwrap();
    temp
}

/// Whether the ticket file of `id` says that its holder let it go.
#[cfg(target_os = "linux")]
fn released(dir: &Path, id: &str) -> bool {
    let file = dir.join(format!("runs/{id}/holder.json"));
    std::fs::read_to_string(file)
        .unwrap()
        .contains(r#""locked":false"#)
}

/// A ticket is released only once its row is off the saved table: a daemon killed before that
/// leaves a locked record with a free lock, which reads as dead from any namespace. The next
/// saved write takes off the rows that could not be, a finished reservation included.
#[cfg(target_os = "linux")]
#[test]
fn a_ticket_stays_held_until_a_later_write_takes_its_row_off() {
    let d = tempfile::tempdir().unwrap();
    let bind = SlotBind::new(bind_cfg(d.path()));
    for id in ["run-q", "run-b"] {
        bind.claim_run(id).unwrap();
        bind.hold(id).unwrap();
        bind.pending(id, None).unwrap();
    }
    let reservation = bind.reserve("run-b").unwrap();
    let blocked = block_saves(d.path());
    bind.withdraw("run-q");
    drop(reservation);
    assert!(!released(d.path(), "run-q") && !released(d.path(), "run-b"));
    assert!(d.path().join("runs/run-q/claim").exists());
    assert_eq!(table(d.path()).active.len(), 1);

    std::fs::remove_dir_all(blocked).unwrap();
    bind.pending("run-other", None).unwrap();
    assert!(table(d.path()).active.is_empty());
    let queued: Vec<_> = table(d.path()).queued;
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].run_id, "run-other");
    assert!(released(d.path(), "run-q") && released(d.path(), "run-b"));
    assert!(!d.path().join("runs/run-q/claim").exists());
}

/// Every save of the daemon takes the deferred rows off, not only that of a new queue entry.
#[cfg(target_os = "linux")]
#[test]
fn a_launch_and_a_finished_run_also_take_a_deferred_row_off() {
    let d = tempfile::tempdir().unwrap();
    let bind = SlotBind::new(bind_cfg(d.path()));
    let [a, b, c] = ["run-a", "run-b", "run-c"].map(|id| {
        bind.claim_run(id).unwrap();
        bind.hold(id).unwrap();
        bind.pending(id, None).unwrap();
        bind.reserve(id).unwrap()
    });
    let blocked = block_saves(d.path());
    drop(a);
    std::fs::remove_dir_all(blocked).unwrap();
    bind.launched("run-c", DAEMON.0 + 1, 5, None);
    assert!(released(d.path(), "run-a"));
    assert_eq!(table(d.path()).active.len(), 2);

    let blocked = block_saves(d.path());
    drop(b);
    std::fs::remove_dir_all(blocked).unwrap();
    drop(c);
    assert!(released(d.path(), "run-b"));
    assert!(table(d.path()).active.is_empty());
}

/// A retry of an id whose withdrawal is not saved yet finishes it before it claims: no later
/// write of another run can take the retry's claim and let a second daemon claim the id.
#[cfg(target_os = "linux")]
#[test]
fn a_retry_of_a_withdrawn_id_keeps_its_claim_against_later_writes() {
    let d = tempfile::tempdir().unwrap();
    let bind = SlotBind::new(bind_cfg(d.path()));
    bind.claim_run("run-r").unwrap();
    bind.hold("run-r").unwrap();
    bind.pending("run-r", None).unwrap();
    let blocked = block_saves(d.path());
    bind.withdraw("run-r");
    // While the withdrawal cannot be saved, the id is not claimed again.
    assert!(bind.claim_run("run-r").is_err());
    std::fs::remove_dir_all(blocked).unwrap();

    bind.claim_run("run-r").unwrap();
    bind.pending("run-other", None).unwrap();
    let other = SlotBind::new(SlotBindCfg {
        daemon_pid: DAEMON.0 + 1,
        ..bind_cfg(d.path())
    });
    assert!(matches!(other.claim_run("run-r"), Err(BindError::Exists)));
    bind.hold("run-r").unwrap();
    bind.pending("run-r", None).unwrap();
    assert!(!released(d.path(), "run-r"));
    assert_eq!(table(d.path()).queued.len(), 2);
}

/// The queued runs of one daemon link to one locked file, so a full queue holds one
/// descriptor; releasing one run leaves the others held.
#[cfg(target_os = "linux")]
#[test]
fn the_queued_runs_of_a_daemon_share_one_ticket_lock() {
    use std::{fs, os::unix::fs::MetadataExt};
    let d = tempfile::tempdir().unwrap();
    let proc_root = tempfile::tempdir().unwrap();
    let probe =
        slots::LinuxLiveness::new(proc_root.path(), proc_root.path()).with_tickets(d.path());
    let bind = SlotBind::new(bind_cfg(d.path()));
    let ids = ["run-a", "run-b", "run-c"];
    for id in ids {
        bind.claim_run(id).unwrap();
        bind.hold(id).unwrap();
        bind.pending(id, None).unwrap();
    }
    let inode = |id: &str| {
        let file = d.path().join(format!("runs/{id}/holder.json"));
        fs::metadata(file).unwrap().ino()
    };
    let shared = inode("run-a");
    assert_eq!([inode("run-b"), inode("run-c")], [shared, shared]);
    let descriptors = fs::read_dir("/proc/self/fd")
        .unwrap()
        .filter_map(|entry| fs::metadata(entry.ok()?.path()).ok())
        .filter(|meta| meta.ino() == shared)
        .count();
    assert_eq!(descriptors, 1);

    // Linking a ticket that already is this file leaves no second name behind.
    let holder = slots::hold_ticket(d.path(), "run-d", DAEMON.0, DAEMON.1).unwrap();
    drop(holder.share(d.path(), "run-d").unwrap());
    let names: Vec<_> = fs::read_dir(d.path().join("runs/run-d"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, ["holder.json"]);

    bind.withdraw("run-a");
    assert_ne!(inode("run-a"), shared);
    let state = |id: &str| probe.holder_state(id, DAEMON.0, DAEMON.1);
    assert_eq!(state("run-b"), ProcessState::Alive);
    assert_eq!(state("run-c"), ProcessState::Alive);
    // A daemon that is gone releases nothing: every shared ticket reads dead.
    drop(bind);
    assert_eq!(state("run-b"), ProcessState::Dead);
    assert_eq!(state("run-c"), ProcessState::Dead);
}
