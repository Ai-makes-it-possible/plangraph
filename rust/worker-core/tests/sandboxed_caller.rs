//! A caller in its own process id namespace never removes what it cannot see, and nobody removes
//! its ticket while it lives. Each "caller" is a re-executed copy of this test binary; a
//! sandboxed one runs under `unshare` with its own process ids and its own `/proc`.
#![cfg(target_os = "linux")]

use pg_worker_core::{
    cargo_pool,
    hosts::{Caps, Role},
    slots::{
        self, ActiveSlot, AgingPolicy, LinuxLiveness, ProcSeatLocks, Promotion, ReclaimPolicy,
        SlotClass, Ticket, WaitReason,
    },
};
use std::{
    io::{BufRead, BufReader, Read},
    panic::AssertUnwindSafe,
    path::Path,
    process::{Child, ChildStdout, Command, Output, Stdio},
    time::{Duration, Instant},
};

const UNSHARE: [&str; 6] = [
    "--user",
    "--map-root-user",
    "--pid",
    "--fork",
    "--mount-proc",
    "--kill-child",
];
const READY: &str = "@holding";
const GONE_SCOPE: &str = "/no-such-cgroup/pg-run.scope";

/// How `unshare` starts a report of a namespace it could not set up.
const SETUP: [&str; 5] = [
    "unshare: unshare failed: ",
    "unshare: write failed /proc/self/",
    "unshare: cannot open /proc/self/",
    "unshare: cannot change root filesystem propagation: ",
    "unshare: mount /proc failed: ",
];
/// What such a report ends with when the host forbids the namespace.
const REFUSALS: [&str; 3] = [
    "Operation not permitted",
    "Permission denied",
    "No space left on device",
];

/// The refusal of the host, `None` when the probe ran. Every other outcome, such as a missing
/// `unshare` or a killed probe, fails the test.
fn host_refusal(probe: std::io::Result<Output>) -> Option<String> {
    let out = probe.expect("unshare does not start");
    if out.status.success() {
        return None;
    }
    let error = String::from_utf8_lossy(&out.stderr).trim().to_owned();
    let refused = out.status.code().is_some()
        && SETUP.iter().any(|setup| error.starts_with(setup))
        && REFUSALS.iter().any(|refusal| error.ends_with(refusal));
    assert!(
        refused,
        "the namespace probe failed: {} {error}",
        out.status
    );
    Some(error)
}

/// Whether this host allows a process id namespace of our own; names the refusal where not.
fn namespaces_allowed(test: &str) -> bool {
    let probe = Command::new("unshare").args(UNSHARE).arg("true").output();
    let Some(reason) = host_refusal(probe) else {
        return true;
    };
    eprintln!("SKIPPED {test}: the host forbids a process id namespace: {reason}");
    false
}

#[test]
fn only_a_refusal_of_the_host_skips_the_namespace_tests() {
    let shell = |script: &str| Command::new("sh").args(["-c", script]).output();
    assert_eq!(host_refusal(shell("exit 0")), None);
    let refusal = "unshare: unshare failed: Operation not permitted";
    let refused = shell(&format!("echo '{refusal}' >&2; exit 1"));
    assert_eq!(host_refusal(refused).as_deref(), Some(refusal));
    for probe in [
        Command::new("/no-such-unshare").output(),
        shell("kill -KILL $$"),
        shell("echo 'unshare: failed to execute true: Permission denied' >&2; exit 126"),
        shell("echo 'unshare: unrecognized option' >&2; exit 1"),
    ] {
        assert!(std::panic::catch_unwind(AssertUnwindSafe(|| host_refusal(probe))).is_err());
    }
}

/// Start time of the calling process, field 22 of its own stat file.
fn own_start() -> u64 {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
    let rest = stat.rsplit_once(')').unwrap().1;
    rest.split_whitespace().nth(19).unwrap().parse().unwrap()
}

fn ticket(run_id: &str, enqueued_ms: u64) -> Ticket {
    Ticket {
        run_id: run_id.into(),
        pid: std::process::id(),
        start_time: own_start(),
        enqueued_ms,
        role: Role::Implement,
        class: SlotClass::Writer,
        repo_id: "repo".into(),
        reservation_mb: 1,
    }
}

fn slot(run_id: &str, bound: bool, group: Option<&str>) -> ActiveSlot {
    ActiveSlot {
        run_id: run_id.into(),
        pid: std::process::id(),
        start_time: own_start(),
        role: Role::Implement,
        class: SlotClass::Writer,
        repo_id: "repo".into(),
        seat_slot: None,
        group: group.map(Into::into),
        reservation_mb: 1,
        created_ms: 1,
        bound,
    }
}

fn table(state: &Path) -> slots::SlotTable {
    slots::with_table(state, Duration::from_secs(5), |table| table.clone()).unwrap()
}

fn queued(state: &Path) -> Vec<String> {
    let mut rows = table(state).queued;
    rows.sort_by_key(|t| t.enqueued_ms);
    rows.into_iter().map(|t| t.run_id).collect()
}

fn held(state: &Path) -> Vec<String> {
    table(state).active.into_iter().map(|s| s.run_id).collect()
}

fn reclaim(state: &Path) {
    let seats = ProcSeatLocks::new("/proc", |_: &str| None);
    let live = LinuxLiveness::host().with_tickets(state);
    slots::with_table(state, Duration::from_secs(5), |table| {
        slots::reclaim(table, &live, &seats, 2, &ReclaimPolicy::default());
    })
    .unwrap();
}

/// The parts a re-executed copy of this test binary plays; without the variables it does nothing.
#[test]
fn role_of_a_caller() {
    let (Ok(state), Ok(role)) = (
        std::env::var("PG_CALLER_STATE"),
        std::env::var("PG_CALLER_ROLE"),
    ) else {
        return;
    };
    let state = Path::new(&state);
    if role == "reclaim" {
        reclaim(state);
        if let Ok(primary) = std::env::var("PG_CALLER_POOL") {
            let pool = cargo_pool::pool_slots(Path::new(&primary), 2).unwrap();
            cargo_pool::reap_stale_leases(&pool, None).unwrap();
        }
        return;
    }
    let (run_id, enqueued) = role.split_once(':').unwrap();
    let row = ticket(run_id, enqueued.parse().unwrap());
    let _lock = slots::hold_ticket(state, run_id, row.pid, row.start_time).unwrap();
    slots::with_table(state, Duration::from_secs(5), |table| {
        table.queued.push(row)
    })
    .unwrap();
    println!("\n{READY}");
    // Holds the ticket until the test kills this process or closes its input.
    std::io::stdin().read_to_end(&mut Vec::new()).unwrap();
}

fn caller(state: &Path, role: &str, sandboxed: bool) -> Command {
    let this = std::env::current_exe().unwrap();
    let mut command = if sandboxed {
        let mut command = Command::new("unshare");
        command.args(UNSHARE).arg(this);
        command
    } else {
        Command::new(this)
    };
    command
        .args(["--exact", "role_of_a_caller", "--nocapture"])
        .env("PG_CALLER_STATE", state)
        .env("PG_CALLER_ROLE", role);
    command
}

/// One reclaim pass by a caller inside its own process id namespace.
fn reclaim_sandboxed(state: &Path, pool: Option<&Path>) {
    let mut command = caller(state, "reclaim", true);
    if let Some(primary) = pool {
        command.env("PG_CALLER_POOL", primary);
    }
    let out = command.output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A live caller that holds the ticket `run_id`; dropping it kills the process.
struct Holder {
    child: Child,
    _output: BufReader<ChildStdout>,
}

impl Holder {
    fn start(state: &Path, run_id: &str, enqueued: u64, sandboxed: bool) -> Self {
        let mut child = caller(state, &format!("{run_id}:{enqueued}"), sandboxed)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        // The reader stays open: the child's harness still writes to it.
        let mut output = BufReader::new(child.stdout.take().unwrap());
        assert!(
            output.by_ref().lines().any(|line| line.unwrap() == READY),
            "{run_id} did not take its ticket"
        );
        Holder {
            child,
            _output: output,
        }
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The lock of a killed holder frees only once the kernel has closed its files.
fn until_dropped(state: &Path, run_id: &str, pass: impl Fn()) {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        pass();
        if !queued(state).iter().any(|id| id == run_id) {
            return;
        }
        assert!(Instant::now() < end, "{run_id} is still queued");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_sandboxed_reclaim_keeps_what_live_callers_outside_hold() {
    if !namespaces_allowed("a_sandboxed_reclaim_keeps_what_live_callers_outside_hold") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let primary = dir.path().join("cargo-target");
    std::fs::create_dir_all(&state).unwrap();
    let ids = ["run-waiting", "run-pending", "run-bound", "run-launched"];
    let (pid, start) = (std::process::id(), own_start());
    let _locks: Vec<_> = ids
        .iter()
        .map(|id| slots::hold_ticket(&state, id, pid, start).unwrap())
        .collect();
    // A launched row names a process its holder started, and a group only its own side can see.
    let mut launched = slot("run-launched", true, Some(GONE_SCOPE));
    launched.start_time += 1;
    slots::with_table(&state, Duration::from_secs(5), |table| {
        table.queued.push(ticket("run-waiting", 1));
        table.active.push(slot("run-pending", false, None));
        table.active.push(slot("run-bound", true, None));
        table.active.push(launched);
    })
    .unwrap();
    let lease = cargo_pool::acquire_check_slot(&primary, 2, "lease", None).unwrap();
    let record = cargo_pool::lease_file_path(&lease.path).unwrap();
    let sandboxed = Holder::start(&state, "run-sandboxed", 2, true);

    reclaim_sandboxed(&state, Some(&primary));
    assert_eq!(queued(&state), ["run-waiting", "run-sandboxed"]);
    assert_eq!(held(&state), ["run-pending", "run-bound", "run-launched"]);
    assert!(record.exists(), "the pool lease of the caller outside");

    reclaim(&state);
    assert_eq!(queued(&state), ["run-waiting", "run-sandboxed"]);
    // Outside, the group of the launched row really is gone: that side may free it.
    assert_eq!(held(&state), ["run-pending", "run-bound"]);
    drop(sandboxed);
}

#[test]
fn a_ticket_whose_holder_was_killed_is_removed_by_both_sides() {
    if !namespaces_allowed("a_ticket_whose_holder_was_killed_is_removed_by_both_sides") {
        return;
    }
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    for holder_sandboxed in [false, true] {
        for reclaimer_sandboxed in [false, true] {
            let run_id = format!(
                "run-killed{}{}",
                u8::from(holder_sandboxed),
                u8::from(reclaimer_sandboxed)
            );
            drop(Holder::start(state, &run_id, 1, holder_sandboxed));
            until_dropped(state, &run_id, || {
                if reclaimer_sandboxed {
                    reclaim_sandboxed(state, None);
                } else {
                    reclaim(state);
                }
            });
        }
    }
}

#[test]
fn four_callers_of_which_one_is_sandboxed_keep_their_order_of_arrival() {
    if !namespaces_allowed("four_callers_of_which_one_is_sandboxed_keep_their_order_of_arrival") {
        return;
    }
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let order = ["run-first", "run-sandboxed", "run-third", "run-fourth"];
    let mut callers: Vec<_> = order
        .iter()
        .zip(1..)
        .map(|(id, arrival)| Some(Holder::start(state, id, arrival, *id == "run-sandboxed")))
        .collect();
    let caps = Caps {
        max_runs: 1,
        max_writers: 1,
        max_seats: 1,
        max_sessions: 1,
        mem_floor_mb: 0,
        max_load_per_core: None,
        min_free_gb: None,
    };
    let turn = |run_id: &str| {
        slots::promote(
            &table(state),
            run_id,
            &caps,
            1_000,
            |_| 0,
            10,
            &AgingPolicy::default(),
        )
    };
    for (position, id) in order.iter().enumerate() {
        reclaim(state);
        reclaim_sandboxed(state, None);
        assert_eq!(queued(state), order[position..]);
        assert!(matches!(turn(id), Promotion::Promoted(_)), "{id}");
        for later in &order[position + 1..] {
            assert_eq!(
                turn(later),
                Promotion::Wait(WaitReason::Older((*id).into()))
            );
        }
        callers[position] = None;
        until_dropped(state, id, || reclaim(state));
    }
}
