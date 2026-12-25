//! The namespace move comes after the imports: it reads their markers and shares their lock.
#![cfg(target_os = "linux")]
#[path = "namespace_support/mod.rs"]
mod support;

use std::{fs, os::unix::fs::symlink};
use support::{is_link, put, rows, snapshot, Host};

#[test]
fn namespace_requires_gate_visible_import_markers() {
    let mut host = Host::new();
    host.xdg = Some("xdg-state");
    let legacy = host.state("autoos/breaker/watch.service.json");
    put(&legacy, "4");
    let below_home = host
        .home()
        .join(".local/state/autoos/breaker/other.service.json");
    put(&below_home, "2");
    put(&host.state("autoos/daily-gate.json"), "{}");
    let refused = |host: &Host, import: &str| {
        let before = snapshot(host.root());
        for args in [&["check"][..], &["apply"], &["apply", "--yes"]] {
            let out = host.run(args);
            assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
            assert!(rows(&out).contains(import), "{args:?}: {out:?}");
        }
        let lock = |line: &String| !line.contains("namespace-migration");
        let after: Vec<_> = snapshot(host.root()).into_iter().filter(lock).collect();
        assert_eq!(after, before);
    };
    refused(&host, "unit-breaker migrate");

    // What the import leaves: the active record, and its marker beside it.
    let active = host.state("plangraph/breaker/watch.service.json");
    put(&active, "1");
    let marker = host.state("plangraph/breaker/.autoos-imported");
    symlink(&active, &marker).unwrap();
    refused(&host, "unit-breaker migrate");
    fs::remove_file(&marker).unwrap();
    put(&marker, "{}");
    refused(&host, "cost-gate migrate");
    put(&host.state("plangraph/.daily-gate-imported"), "{}");

    let out = host.run(&["apply", "--yes"]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(fs::read_to_string(&active).unwrap(), "1");
    assert!(is_link(&host.state("autoos/breaker")));
    assert!(is_link(&host.home().join(".local/state/autoos/breaker")));
    let archived =
        |name: &str| fs::read_to_string(host.state("plangraph/legacy-namespace").join(name));
    assert_eq!(archived("breaker-state/watch.service.json").unwrap(), "4");
    assert_eq!(archived("breaker-state.1/other.service.json").unwrap(), "2");
    assert!(host.state("autoos/daily-gate.json").is_file());
    let done = snapshot(host.root());
    assert!(host.run(&["apply", "--yes"]).status.success());
    assert_eq!(snapshot(host.root()), done);
}

#[test]
fn a_held_import_lock_refuses_the_move_and_leaves_the_preview() {
    let host = Host::new();
    put(&host.state("autoos/fleet-poll/seen"), "opaque");
    // The shared side, as a wrapped command of the breaker holds it.
    let path = host.state("plangraph/namespace-migration.plangraph-lock");
    put(&path, "");
    let held = fs::File::open(&path).unwrap();
    held.lock_shared().unwrap();
    let out = host.run(&["apply", "--yes"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(rows(&out).contains("migration busy"), "{out:?}");
    assert!(!is_link(&host.state("autoos/fleet-poll")));
    assert!(host.run(&["apply"]).status.success());
    drop(held);
    assert!(host.run(&["apply", "--yes"]).status.success());
    assert!(is_link(&host.state("autoos/fleet-poll")));
}

#[test]
fn an_empty_state_variable_counts_as_unset() {
    let mut host = Host::new();
    host.xdg = Some("");
    put(&host.state("autoos/fleet-poll/seen"), "opaque");
    let out = host.run(&["apply", "--yes"]);
    assert!(out.status.success(), "{out:?}");
    assert!(host.state("plangraph/fleet-poll/seen").is_file());
}
