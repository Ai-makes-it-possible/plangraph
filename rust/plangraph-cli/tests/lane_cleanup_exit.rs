//! `plangraph lane-cleanup` runs that end with exit code 2: what the first stderr line says after
//! a deletion, and that a journal which cannot be written deletes and refuses nothing.
#![cfg(unix)]

mod lane_support;
use lane_support::{git, Fixture};
use pg_worker_core::executable_test_support::write_script;
use std::fs;
use std::path::{Path, PathBuf};

const GUIDE: &str = ", see docs/lane-lifetime.md \"Restore and retry\"";

fn has(f: &Fixture, name: &str) -> bool {
    f.branches().iter().any(|branch| branch == name)
}

/// Branches inside main, old enough that no age rule keeps them.
fn finished(names: &[&str]) -> Fixture {
    let f = Fixture::new();
    for (i, name) in names.iter().enumerate() {
        f.aged(name, "main", &format!("f{i}.txt"));
    }
    f.merge_into_main(names);
    f
}

/// The exit code, stdout and stderr of an apply run.
fn apply(f: &Fixture, extra: &[&str]) -> (Option<i32>, String, String) {
    let out = f
        .cleanup_command(&["--apply"])
        .args(extra)
        .output()
        .unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn journal(f: &Fixture) -> PathBuf {
    f.root.path().join(".local/state/plangraph/cleanup.ndjson")
}

/// A hook of the bare remote that leaves a directory where the run writes `file` next.
fn block_in_remote(f: &Fixture, hook: &str, file: &Path, exit: i32) {
    let file = file.to_str().unwrap();
    let bare = f.work.parent().unwrap().join("fixture/origin.git");
    write_script(
        &bare.join("hooks"),
        hook,
        &format!("#!/bin/sh\nrm -f '{file}'\nmkdir -p '{file}'\nexit {exit}\n"),
    );
}

#[test]
fn every_exit_two_after_a_delete_names_cause_and_restore_in_the_first_error_line() {
    for (failing, cause) in [
        ("journal", "cleanup journal not written"),
        ("retry order", "os error"),
        ("probes", "probe reconciliation failed: probe record"),
    ] {
        let mut f = finished(&["a"]);
        if failing == "retry order" {
            f.state = f.root.path().join("line\nbreak");
        }
        let tip = git(&f.work, &["rev-parse", "a"]);
        let mut extra: &[&str] = &[];
        match failing {
            "journal" => block_in_remote(&f, "post-receive", &journal(&f), 0),
            "retry order" => {
                let order = f.state.join("lane-attempts.json");
                block_in_remote(&f, "post-receive", &order, 0);
            }
            _ => {
                fs::create_dir_all(&f.state).unwrap();
                fs::write(f.state.join("probe-prs.jsonl"), "not a record\n").unwrap();
                extra = &["--close-probes"];
            }
        }
        f.hook_on(true);
        let (code, out, err) = apply(&f, extra);
        assert_eq!(code, Some(2), "{failing}: {out}{err}");
        assert!(!has(&f, "a"), "{failing}: {out}{err}");
        assert!(out.contains("merged deleted restore="), "{failing}: {out}");
        let first = err.lines().next().unwrap_or_default();
        assert!(first.starts_with("lane-cleanup: "), "{failing}: {err}");
        assert!(first.contains(cause), "{failing}: {err}");
        let facts = format!("; deleted refs/heads/a at {tip}, restore record ");
        let record = first
            .split_once(&facts)
            .and_then(|(_, rest)| rest.strip_suffix(GUIDE))
            .unwrap_or_else(|| panic!("{failing}: {err}"));
        let rows = fs::read_to_string(record.replace("\\n", "\n")).unwrap();
        assert!(rows.contains(&tip), "{failing}: {rows}");
        // No ready command: the guide says how each kind of ref comes back.
        assert!(!first.contains("push "), "{failing}: {err}");
    }
}

/// The retry order is saved, the journal is not: exit 2 and never a refusal of the remote.
#[test]
fn a_journal_that_cannot_be_written_ends_the_run_and_refuses_nothing() {
    for started in [false, true] {
        let f = finished(&["a", "b"]);
        if started {
            // The first line is written; the remote refuses and the second one cannot be.
            block_in_remote(&f, "update", &journal(&f), 1);
        } else {
            fs::create_dir_all(journal(&f)).unwrap();
        }
        f.hook_on(true);
        let (code, out, err) = apply(&f, &[]);
        assert_eq!(code, Some(2), "{started}: {out}{err}");
        assert!(has(&f, "a") && has(&f, "b"), "{started}: {out}{err}");
        assert!(
            err.starts_with("lane-cleanup: cleanup journal not written"),
            "{started}: {err}"
        );
        assert!(!out.contains("refused"), "{started}: {out}");
        assert!(f.state.join("lane-attempts.json").is_file(), "{started}");
    }
}

/// Without any variable that names a state directory there is no journal at all.
#[test]
fn a_run_with_no_journal_directory_deletes_nothing() {
    let f = finished(&["a"]);
    f.hook_on(true);
    let out = f
        .cleanup_command(&["--apply"])
        .env_remove("HOME")
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(
        err.starts_with("lane-cleanup: cleanup journal not written"),
        "{err}"
    );
    assert!(has(&f, "a"), "{out:?}");
}
