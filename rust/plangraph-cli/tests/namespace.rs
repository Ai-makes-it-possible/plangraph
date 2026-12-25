//! `plangraph namespace`: only `apply --yes` writes, and only the rows classified as state move.
#![cfg(target_os = "linux")]
#[path = "namespace_support/mod.rs"]
mod support;

use pg_worker_core::executable_test_support::write_executable_with_mode;
use plangraph_cli::{
    namespace::{self, Kind},
    setup::{self, Mode},
};
use std::{fs, os::unix::fs::symlink, path::Path};
use support::{is_link, put, rows, snapshot, Host};

#[test]
fn namespace_preview_and_apply_contract() {
    let host = Host::new();
    let poll = host.state("autoos/fleet-poll/seen");
    put(&poll, "opaque-state");
    let limits = host.home().join(".config/autoos/daily-gate.conf");
    put(&limits, "private-limit");
    let before = snapshot(host.root());
    for (args, code) in [
        (&["inventory"][..], 0),
        (&["check"], 1),
        (&["apply"], 0),
        (&["apply", "--dry-run"], 0),
    ] {
        let out = host.run(args);
        assert_eq!(out.status.code(), Some(code), "{args:?}: {out:?}");
        assert!(!rows(&out).contains("private-limit"));
        assert_eq!(snapshot(host.root()), before, "{args:?} wrote");
    }
    let out = host.run(&["apply", "--yes"]);
    assert!(out.status.success(), "{out:?}");
    assert!(rows(&out).contains("namespace fleet-poll-state moved"));
    assert!(is_link(&host.state("autoos/fleet-poll")));
    assert_eq!(fs::read_to_string(&poll).unwrap(), "opaque-state");
    assert!(host.state("plangraph/fleet-poll/seen").is_file());
    // The limits are the operator's to convert: nothing copies or moves them.
    assert!(rows(&out).contains("namespace daily-gate-limits operator-only"));
    assert!(!is_link(&limits) && !is_link(&host.home().join(".config/autoos")));
    assert!(!host.home().join(".config/plangraph").exists());
    let after = snapshot(host.root());
    let out = host.run(&["apply", "--yes"]);
    assert!(
        rows(&out).contains("namespace fleet-poll-state skipped"),
        "{out:?}"
    );
    assert_eq!(snapshot(host.root()), after);
}

#[test]
fn a_host_that_never_had_the_old_names_is_left_alone() {
    let host = Host::new();
    put(&host.state("plangraph/fleet-poll/seen"), "new");
    put(&host.home().join(".config/plangraph/keys"), "opaque");
    let before = snapshot(host.root());
    for args in [&["check"][..], &["apply", "--yes"]] {
        let out = host.run(args);
        assert_eq!(out.status.code(), Some(0), "{args:?}: {out:?}");
    }
    assert!(!host.state("autoos").exists());
    let lock = |line: &String| !line.contains("namespace-migration");
    let after: Vec<_> = snapshot(host.root()).into_iter().filter(lock).collect();
    assert_eq!(after, before);
}

#[test]
fn namespace_validates_invocation() {
    let host = Host::new();
    put(&host.state("autoos/fleet-poll/seen"), "opaque");
    let before = snapshot(host.root());
    for args in [
        &[][..],
        &["--yes"],
        &["apply", "--dry-run", "--yes"],
        &["apply", "--yes", "--dry-run"],
        &["apply", "--force"],
        &["check", "--yes"],
        &["inventory", "--dry-run"],
        &["remove"],
    ] {
        let out = host.run(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("usage:"),
            "{args:?}"
        );
        assert_eq!(snapshot(host.root()), before, "{args:?} wrote");
    }
}

fn row(name: &str, old: &str, new: &str, kind: &str) -> String {
    format!("[[namespace]]\nname='{name}'\nold='{old}'\nnew='{new}'\nkind='{kind}'\nconsumers=[]\n")
}

fn refused(home: &Path, state: &Path, manifest: &str) {
    let (code, lines) = namespace::run(home, state, &format!("files=[]\n{manifest}"), Mode::Apply);
    assert_eq!(code, 2, "{manifest}: {lines:?}");
}

#[test]
fn unclassified_roots_traversal_collisions_and_links_are_refused() {
    let host = Host::new();
    let (home, state) = (host.home(), host.state(""));
    put(&host.state("autoos/fleet-poll/seen"), "old");
    let before = snapshot(host.root());
    let child = row(
        "child",
        "@STATE@/autoos/fleet-poll",
        "@STATE@/plangraph/a",
        "state",
    );
    let root = row("root", "@STATE@/autoos", "@STATE@/plangraph", "state");
    refused(&home, &state, &format!("{child}{root}"));
    for (old, new) in [
        ("../outside", "kept/new"),
        ("/etc", "kept/new"),
        ("kept/old", "@STATE@/../outside"),
        ("@STATE@/", "kept/new"),
    ] {
        refused(&home, &state, &row("bad", old, new, "state"));
    }
    refused(
        &home,
        &state,
        &row("new-kind", "kept/old", "kept/new", "cache"),
    );
    assert_eq!(snapshot(host.root()), before);

    put(&host.state("plangraph/fleet-poll/seen"), "active");
    let poll = row(
        "poll",
        "@STATE@/autoos/fleet-poll",
        "@STATE@/plangraph/fleet-poll",
        "state",
    );
    refused(&home, &state, &poll);
    assert_eq!(
        fs::read_to_string(host.state("autoos/fleet-poll/seen")).unwrap(),
        "old"
    );

    let outside = tempfile::tempdir().unwrap();
    symlink(outside.path(), home.join("linked")).unwrap();
    put(&outside.path().join("old"), "outside");
    put(&home.join("legacy"), "old");
    refused(&home, &state, &row("out", "legacy", "linked/new", "state"));
    refused(&home, &state, &row("in", "linked/old", "kept/new", "state"));
    symlink(outside.path().join("missing"), home.join("stray")).unwrap();
    refused(&home, &state, &row("stray", "stray", "kept/new", "state"));
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 1);
}

#[test]
fn the_shipped_rows_move_named_state_only_and_pair_the_operator_task() {
    let manifest: setup::Manifest = toml::from_str(setup::MANIFEST).unwrap();
    let moved: Vec<_> = manifest
        .namespace
        .iter()
        .filter(|entry| entry.kind == Kind::State)
        .map(|entry| entry.old.as_str())
        .collect();
    assert_eq!(
        moved,
        [
            "@STATE@/autoos/breaker",
            "@STATE@/autoos/fleet-poll",
            "@STATE@/autoos/ctx-watchdog"
        ]
    );
    let consumers = manifest
        .namespace
        .iter()
        .flat_map(|entry| entry.consumers.clone())
        .collect::<Vec<_>>()
        .join(" ");
    for consumer in [
        "bind mount",
        "shell profile",
        "fleet-poll",
        "ctx-watchdog",
        "hooks",
        "units",
    ] {
        assert!(consumers.contains(consumer), "{consumer}");
    }
    let [task] = &manifest.operator_tasks[..] else {
        panic!("one operator task");
    };
    assert_eq!(task.task, "plangraph:HOST-NAMESPACE-OPERATOR");
    assert_eq!(task.requires, ["plangraph:AUTOOS-OUT-S5-NAMESPACE"]);
    assert_eq!(task.gates, ["autoos:REMOVE-AUTOOS"]);
}

#[test]
fn a_moved_secret_that_others_can_read_stays_reported() {
    let host = Host::new();
    let (home, state) = (host.home(), host.state(""));
    let text = format!(
        "files=[]\n{}",
        row("keys", "legacy/keys", "new/keys", "secret")
    );
    put(&home.join("new/keys"), "opaque");
    fs::create_dir_all(home.join("legacy")).unwrap();
    symlink(home.join("new/keys"), home.join("legacy/keys")).unwrap();
    for (mode, code) in [(0o644, 1), (0o600, 0)] {
        write_executable_with_mode(home.join("new/keys"), "opaque", mode);
        let (got, lines) = namespace::run(&home, &state, &text, Mode::Check);
        assert_eq!(got, code, "{mode:o}: {lines:?}");
    }
}
