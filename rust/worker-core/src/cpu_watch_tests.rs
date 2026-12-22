use super::*;
use crate::cpu_sweep::tests::{proc_fixture, set, Fake};

const UID: u32 = 1000;

struct Host {
    dir: tempfile::TempDir,
    proc: tempfile::TempDir,
}

impl Host {
    /// Thirty-two online CPUs and one unpinned process of the account.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("online"), "0-31\n").unwrap();
        Self {
            dir,
            proc: proc_fixture(&[(10, UID, &[10])]),
        }
    }

    fn paths(&self) -> Paths {
        Paths {
            budget: self.dir.path().join("budget.json"),
            record: self.dir.path().join("state/record.json"),
            proc: self.proc.path().to_owned(),
            online: self.dir.path().join("online"),
        }
    }

    fn account(&self, mask: CpuSet) -> Account<Fake> {
        let mut affinity = Fake::default();
        affinity.masks.insert(10, mask);
        Account {
            paths: self.paths(),
            uid: UID,
            affinity,
        }
    }

    fn watcher(&self, mode: Mode) -> Watcher<Fake> {
        start(mode, self.account(set(0..32))).0
    }

    /// Masks as a previous AWAY watcher left them.
    fn wide(&self) -> Account<Fake> {
        self.account(set(8..32))
    }

    fn budget(&self) -> Budget {
        serde_json::from_slice(&fs::read(self.paths().budget).unwrap()).unwrap()
    }
}

fn start(mode: Mode, account: Account<Fake>) -> (Watcher<Fake>, Vec<String>) {
    let mut lines = Vec::new();
    let watcher = Watcher::start(Ok(mode), account, &mut lines).unwrap();
    (watcher, lines)
}

fn at(secs: u64) -> Clock {
    Clock {
        mono: Duration::from_secs(secs),
        wall: Duration::from_secs(1_000_000 + secs),
    }
}

fn mask(watcher: &Watcher<Fake>) -> &CpuSet {
    &watcher.account.affinity.masks[&10]
}

/// Tick every five seconds from `from` to `to`, sampling `idle` each time.
fn run(watcher: &mut Watcher<Fake>, from: u64, to: u64, idle: u64) {
    for secs in (from..=to).step_by(5) {
        watcher.step(at(secs), &[Ok(idle)]).unwrap();
    }
}

#[test]
fn mode_defaults_to_observe_and_refuses_an_unknown_value() {
    assert_eq!(Mode::parse(None), Ok(Mode::Observe));
    assert_eq!(Mode::parse(Some(" enforce ")), Ok(Mode::Enforce));
    assert_eq!(Mode::parse(Some("off")), Ok(Mode::Off));
    let error = Mode::parse(Some("on")).unwrap_err();
    assert!(
        error.contains("PG_OWNER_CPU") && error.contains("\"on\""),
        "{error}"
    );
}

#[test]
fn observe_narrows_once_logs_readings_and_never_widens_or_publishes() {
    let host = Host::new();
    let mut watcher = host.watcher(Mode::Observe);
    assert_eq!(mask(&watcher), &set(26..32), "narrow at start");
    let step = watcher.step(at(0), &[Ok(1900)]).unwrap();
    assert!(step.lines.iter().any(|line| line.contains("idle_s=1900")));
    assert!(step.lines.iter().any(|line| line.contains("state=AWAY")));
    watcher.step(at(5), &[Ok(3)]).unwrap();
    assert!(watcher.record().round_trip);
    assert!(!host.paths().budget.exists());
    assert_eq!(mask(&watcher), &set(26..32));
    // A wide thread stays until a doubt, then is narrowed.
    watcher.account.affinity.masks.insert(10, set(0..32));
    watcher.step(at(8), &[Ok(3)]).unwrap();
    assert_eq!(mask(&watcher), &set(0..32));
    watcher
        .step(at(9), &[Err("probe_silent".to_owned())])
        .unwrap();
    assert_eq!(mask(&watcher), &set(26..32));

    assert!(!watcher.record().condition_met(), "not yet three hours");
    run(&mut watcher, 10, 3 * 3600 - 5, 3);
    assert!(!watcher.record().condition_met());
    run(&mut watcher, 3 * 3600, 3 * 3600, 3);
    assert!(watcher.record().condition_met());
    let shown: serde_json::Value = serde_json::from_str(&status(&host.paths())).unwrap();
    assert_eq!(shown["condition_met"], true);
    assert_eq!(shown["record"]["mode"], "observe");
    assert!(shown["budget"].is_null());

    // Observed time survives a restart.
    let again = host.watcher(Mode::Observe);
    assert_eq!(again.record().observed_s, 3 * 3600);
}

#[test]
fn a_probe_failure_while_away_is_not_a_round_trip_and_a_day_suffices() {
    let host = Host::new();
    let mut watcher = host.watcher(Mode::Observe);
    watcher.step(at(0), &[Ok(1900)]).unwrap();
    watcher
        .step(at(5), &[Err("probe_exit".to_owned())])
        .unwrap();
    watcher.step(at(10), &[Ok(3)]).unwrap();
    assert!(!watcher.record().round_trip);
    assert_eq!((watcher.record().valid, watcher.record().invalid), (2, 1));
    let mut record = watcher.record().clone();
    record.observed_s = 24 * 3600 - 1;
    assert!(!record.condition_met());
    record.observed_s += 1;
    assert!(record.condition_met());
    record.valid = 0;
    assert!(
        !record.condition_met(),
        "a probe that never worked proves nothing"
    );
}

#[test]
fn enforce_narrows_publishes_and_widens_with_the_owner() {
    let host = Host::new();
    let mut watcher = host.watcher(Mode::Enforce);
    watcher.step(at(0), &[]).unwrap();
    assert_eq!(mask(&watcher), &set(26..32));
    assert_eq!(
        (host.budget().cores, host.budget().state),
        (6, State::Present)
    );

    watcher.step(at(1), &[Ok(1800)]).unwrap();
    assert_eq!(mask(&watcher), &set(8..32));
    assert_eq!(
        (host.budget().cores, host.budget().present_cores),
        (24, 6),
        "published at the change"
    );

    // A thread from an unpinned parent is caught by the next two-second sweep.
    watcher.account.affinity.masks.insert(10, set(0..32));
    watcher.step(at(2), &[]).unwrap();
    assert_eq!(mask(&watcher), &set(0..32));
    watcher.step(at(3), &[]).unwrap();
    assert_eq!(mask(&watcher), &set(8..32));
    // One that kept the narrow mask through the widening follows on a later sweep.
    watcher.account.affinity.masks.insert(10, set(26..32));
    watcher.step(at(5), &[]).unwrap();
    assert_eq!(mask(&watcher), &set(8..32));

    let step = watcher.step(at(6), &[Ok(0)]).unwrap();
    assert!(step.lines.iter().any(|line| line.contains("state=PRESENT")));
    assert_eq!(mask(&watcher), &set(26..32));
}

#[test]
fn a_clock_jump_discards_buffered_samples_and_asks_for_a_new_probe() {
    let host = Host::new();
    let mut watcher = host.watcher(Mode::Enforce);
    watcher.step(at(0), &[Ok(1800)]).unwrap();
    let step = watcher.step(at(3600), &[Ok(1800)]).unwrap();
    assert!(step.restart_probe);
    assert_eq!(mask(&watcher), &set(26..32));
    assert_eq!(host.budget().reason, "clock_jump");
    let step = watcher.step(at(7200), &[]).unwrap();
    assert!(step.lines.iter().any(|line| line.contains("clock jump")));
}

#[test]
fn off_releases_and_observe_stays_narrow_after_an_enforcing_watcher() {
    for mode in [Mode::Off, Mode::Observe] {
        let host = Host::new();
        host.watcher(Mode::Enforce).step(at(0), &[]).unwrap();
        assert!(host.paths().budget.exists());
        let (mut watcher, lines) = start(mode, host.wide());
        assert!(lines[0].starts_with("owner-cpu start threads=1 changed=1"));
        assert!(!host.paths().budget.exists());
        watcher.step(at(0), &[Ok(1800)]).unwrap();
        assert!(!host.paths().budget.exists());
        let expected = if mode == Mode::Off {
            set(0..32)
        } else {
            set(26..32)
        };
        assert_eq!(mask(&watcher), &expected, "{}", mode.name());
    }
}

#[test]
fn an_unknown_mode_fails_the_start_after_narrowing() {
    let host = Host::new();
    let mut lines = Vec::new();
    let mode = Mode::parse(Some("enforced"));
    let error = Watcher::start(mode, host.wide(), &mut lines).err().unwrap();
    assert!(error.contains("PG_OWNER_CPU"), "{error}");
    assert!(lines[0].starts_with("owner-cpu start threads=1 changed=1"));
}

#[test]
fn an_odd_record_is_named_and_the_largest_observed_time_does_not_overflow() {
    let host = Host::new();
    let record = host.paths().record;
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    fs::write(&record, b"{\"observed_s\":").unwrap();
    let (watcher, lines) = start(Mode::Observe, host.wide());
    assert!(lines.iter().any(|line| line.contains("record ignored")));
    assert_eq!(mask(&watcher), &set(26..32));

    fs::write(&record, format!("{{\"observed_s\":{}}}", u64::MAX)).unwrap();
    let mut watcher = host.watcher(Mode::Observe);
    watcher.step(at(0), &[]).unwrap();
    watcher.step(at(5), &[]).unwrap();
    assert_eq!(watcher.record().observed_s, u64::MAX);
}

#[test]
fn widening_returns_a_clipped_pin_to_its_own_set() {
    let host = Host::new();
    let (mut watcher, _) = start(Mode::Enforce, host.account(set(24..32)));
    watcher.step(at(0), &[]).unwrap();
    assert_eq!(mask(&watcher), &set(26..32));
    watcher.step(at(1), &[Ok(1800)]).unwrap();
    assert_eq!(mask(&watcher), &set(24..32));
    watcher.step(at(2), &[Ok(0)]).unwrap();
    watcher.step(at(3), &[Ok(1800)]).unwrap();
    assert_eq!(mask(&watcher), &set(24..32));
    // A pin lifted while narrow is forgotten at the next narrowing.
    watcher.account.affinity.masks.insert(10, set(0..32));
    watcher.step(at(4), &[Ok(0)]).unwrap();
    watcher.step(at(5), &[Ok(1800)]).unwrap();
    assert_eq!(mask(&watcher), &set(8..32));
}

#[test]
fn failsafe_narrows_without_a_mode_a_budget_or_a_record() {
    let host = Host::new();
    let mut paths = host.paths();
    // Nothing under a regular file can be written or read.
    paths.budget = host.dir.path().join("online/budget.json");
    paths.record = host.dir.path().join("online/record.json");
    let mut account = host.wide();
    account.paths = paths;
    assert!(account.failsafe().unwrap().contains("changed=1"));
    assert_eq!(account.affinity.masks[&10], set(26..32));
}

#[test]
fn a_release_that_misses_a_thread_fails_and_keeps_the_budget() {
    let host = Host::new();
    host.watcher(Mode::Enforce).step(at(0), &[]).unwrap();
    let mut account = host.account(set(26..32));
    account.affinity.refuse(10, libc::EPERM);
    let error = account.release().unwrap_err();
    assert!(
        error.contains("failed=1") && error.contains("tid 10:"),
        "{error}"
    );
    assert!(host.paths().budget.exists());
}
