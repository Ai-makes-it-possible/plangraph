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
        Watcher::start(mode, self.account(set(0..32))).unwrap().0
    }

    fn budget(&self) -> Budget {
        serde_json::from_slice(&fs::read(self.paths().budget).unwrap()).unwrap()
    }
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
fn observe_logs_readings_and_writes_no_budget_or_mask() {
    let host = Host::new();
    let mut watcher = host.watcher(Mode::Observe);
    let step = watcher.step(at(0), &[Ok(1900)]).unwrap();
    assert!(step.lines.iter().any(|line| line.contains("idle_s=1900")));
    assert!(step.lines.iter().any(|line| line.contains("state=AWAY")));
    watcher.step(at(5), &[Ok(3)]).unwrap();
    assert!(watcher.record().round_trip);
    assert!(!host.paths().budget.exists());
    assert_eq!(mask(&watcher), &set(0..32));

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
fn off_and_observe_release_only_what_an_enforcing_watcher_left() {
    for mode in [Mode::Off, Mode::Observe] {
        let host = Host::new();
        let pin = set([1, 2]);
        let (watcher, _) = Watcher::start(mode, host.account(pin.clone())).unwrap();
        assert_eq!(mask(&watcher), &pin, "no budget file: nothing to release");

        host.watcher(Mode::Enforce).step(at(0), &[]).unwrap();
        let (mut watcher, lines) = Watcher::start(mode, host.account(set(26..32))).unwrap();
        assert!(lines.iter().any(|line| line.contains("release")));
        assert_eq!(mask(&watcher), &set(0..32));
        assert!(!host.paths().budget.exists());
        if mode == Mode::Off {
            watcher.step(at(0), &[Ok(1800)]).unwrap();
            assert!(!host.paths().budget.exists());
        }
    }
}

#[test]
fn failsafe_narrows_only_for_an_enforcing_watcher() {
    let host = Host::new();
    for mode in [Mode::Observe, Mode::Off] {
        let mut account = host.account(set(0..32));
        assert!(account.failsafe(mode).unwrap().contains("skipped"));
        assert_eq!(account.affinity.masks[&10], set(0..32));
        assert!(!host.paths().budget.exists());
    }
    let mut account = host.account(set(8..32));
    assert!(account
        .failsafe(Mode::Enforce)
        .unwrap()
        .contains("changed=1"));
    assert_eq!(account.affinity.masks[&10], set(26..32));
    assert_eq!(
        (host.budget().cores, host.budget().reason.as_str()),
        (6, "failsafe")
    );
}
