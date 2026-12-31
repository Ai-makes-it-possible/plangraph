use super::{evaluate, lag, runs, Good, Run, ID};
use crate::oversight::checks::Context;
use crate::oversight::config::{Config, BUILTIN};
use crate::oversight::finding::Severity;
use crate::oversight::probe_fake::FakeProbe;
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;

const NOW: i64 = 1_800_000_000;
const HOME: &str = "/srv/t";
const OLD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const MAIN: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const REFUSAL: &str = "build-host-release: prepare candidate release: writer target must match";
const JOURNAL: &str =
    "journalctl --user -u plangraph-host-sync.service --since=-12h --output=short-unix --no-pager";
const REMOTE: &str = "git -C /srv/t/code/plangraph ls-remote --exit-code origin refs/heads/main";

fn failed(at: i64) -> String {
    format!(
        "{at}.100000 host plangraph[1]: FAIL host-sync tower-1 {MAIN} {REFUSAL}\n\
         {at}.200000 host systemd[9]: plangraph-host-sync.service: Failed with result 'exit-code'.\n"
    )
}

fn succeeded(at: i64) -> String {
    format!("{at}.100000 host systemd[9]: plangraph-host-sync.service: Deactivated successfully.\n")
}

/// A host whose last install of `OLD` was `age` seconds ago; main is `MAIN`.
fn probe(journal: &str, age: i64) -> FakeProbe {
    let mut probe = FakeProbe::default();
    probe
        .commands
        .insert(JOURNAL.into(), (0, journal.to_owned()));
    probe
        .commands
        .insert(REMOTE.into(), (0, format!("{MAIN}\trefs/heads/main\n")));
    let receipt = format!(r#"{{"schema":2,"build_head":"{OLD}","activated_head":"{OLD}"}}"#);
    probe.file(
        format!("{HOME}/.local/state/plangraph/release-built-tree.json"),
        1,
        NOW - age,
        receipt,
    );
    probe
}

fn observe(probe: &FakeProbe) -> crate::oversight::checks::Observation {
    let config = Config::parse(BUILTIN).unwrap();
    let check = config.check.iter().find(|row| row.id == ID).unwrap();
    let env = Default::default();
    let roles = BTreeSet::new();
    let ctx = Context {
        check,
        config: &config,
        probe,
        env: &env,
        home: Path::new(HOME),
        host: "tower-1",
        roles: &roles,
        prior: Value::Null,
        now: NOW,
        heartbeat_age: None,
    };
    evaluate(&ctx).unwrap()
}

#[test]
fn three_failed_runs_after_a_stale_install_raise_one_urgent_finding() {
    let journal = [failed(NOW - 1800), failed(NOW - 1200), failed(NOW - 600)].concat();
    let seen = observe(&probe(&journal, 7200));
    assert_eq!(seen.signals.len(), 1);
    let signal = &seen.signals[0];
    assert_eq!(signal.severity, Severity::Urgent);
    assert!(seen.blind.is_none() && seen.complete);
    assert!(
        signal.summary.contains("last good aaaaaaaaaaaa"),
        "{signal:?}"
    );
    assert!(
        signal.summary.contains("writer target must match"),
        "{signal:?}"
    );
    assert_eq!(signal.evidence["host"], "tower-1");
    assert_eq!(signal.evidence["last_good"], OLD);
    assert_eq!(signal.evidence["refusal"], REFUSAL);
}

#[test]
fn one_failed_run_stays_quiet() {
    let journal = [succeeded(NOW - 1200), failed(NOW - 600)].concat();
    let seen = observe(&probe(&journal, 7200));
    assert!(seen.signals.is_empty() && seen.blind.is_none());
    let two = [succeeded(NOW - 1800), failed(NOW - 1200), failed(NOW - 600)].concat();
    assert!(observe(&probe(&two, 7200)).signals.is_empty());
}

#[test]
fn the_finding_goes_after_the_next_success() {
    let journal = [
        failed(NOW - 1800),
        failed(NOW - 1200),
        failed(NOW - 600),
        succeeded(NOW - 60),
    ]
    .concat();
    assert!(observe(&probe(&journal, 7200)).signals.is_empty());
}

#[test]
fn a_recent_install_or_a_current_main_is_not_behind() {
    let journal = [failed(NOW - 1800), failed(NOW - 1200), failed(NOW - 600)].concat();
    assert!(observe(&probe(&journal, 1800)).signals.is_empty());
    let mut current = probe(&journal, 7200);
    current
        .commands
        .insert(REMOTE.into(), (0, format!("{OLD}\trefs/heads/main\n")));
    assert!(observe(&current).signals.is_empty());
}

#[test]
fn a_host_with_no_receipt_counts_as_never_installed() {
    let journal = [failed(NOW - 1800), failed(NOW - 1200), failed(NOW - 600)].concat();
    let mut bare = probe(&journal, 0);
    bare.files.clear();
    let seen = observe(&bare);
    assert_eq!(seen.signals.len(), 1);
    assert!(seen.signals[0].summary.contains("last good none"));
}

#[test]
fn a_host_that_cannot_be_read_is_blind_never_fine() {
    let mut silent = FakeProbe::default();
    silent.commands.insert(JOURNAL.into(), (1, String::new()));
    let seen = observe(&silent);
    assert!(seen.signals.is_empty() && !seen.complete);
    assert!(seen.blind.unwrap().contains("journal unreadable"));
    let journal = [failed(NOW - 1800), failed(NOW - 1200), failed(NOW - 600)].concat();
    let mut offline = probe(&journal, 7200);
    offline.commands.insert(REMOTE.into(), (2, String::new()));
    let seen = observe(&offline);
    assert!(seen.signals.is_empty() && !seen.complete);
    assert!(seen
        .blind
        .unwrap()
        .contains("main of the remote unreadable"));
}

#[test]
fn the_runs_come_from_the_journal_in_order_with_their_refusal() {
    let journal = [succeeded(NOW - 900), failed(NOW - 600)].concat();
    let found = runs(&journal);
    assert_eq!(
        found,
        vec![
            Run {
                at: NOW - 900,
                failed: None
            },
            Run {
                at: NOW - 600,
                failed: Some(REFUSAL.into())
            },
        ]
    );
    let good = Good {
        head: OLD.into(),
        at: NOW - 7200,
    };
    assert!(lag(&found, Some(&good), MAIN, NOW).is_none());
}
