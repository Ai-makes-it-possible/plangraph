//! `plangraph pass` on the files it shares with `run.sh` and `wait.sh`.
#![cfg(unix)]

use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

fn pass(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .arg("pass")
        .args(args)
        .env("PLANGRAPH_PASS_DIR", dir)
        .output()
        .unwrap()
}

fn done(dir: &Path, args: &[&str]) -> String {
    let out = pass(dir, args);
    assert!(out.status.success(), "{args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

fn text(dir: &Path, name: &str) -> String {
    fs::read_to_string(dir.join(name)).unwrap_or_default()
}

/// A line without its `HH:MM `.
fn said(line: &str) -> &str {
    let (at, rest) = line.split_once(' ').unwrap();
    assert!(at.len() == 5 && at.as_bytes()[2] == b':', "{line}");
    rest
}

#[test]
fn a_note_is_one_whole_line_also_after_a_write_that_was_cut_off() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("lead.events"), "12:00 cut off").unwrap();
    done(dir.path(), &["note", "lead", "two\nlines", "and words"]);
    let events = text(dir.path(), "lead.events");
    let lines: Vec<&str> = events.lines().collect();
    assert_eq!(lines[0], "12:00 cut off");
    assert_eq!(said(lines[1]), "two lines and words");
    assert_eq!(lines.len(), 2);
    assert!(events.ends_with('\n'));
    assert!(!dir.path().join("lead.urgent").exists());

    done(dir.path(), &["note", "lead", "now", "--urgent"]);
    assert_eq!(said(text(dir.path(), "lead.urgent").trim_end()), "now");
}

#[test]
fn two_writers_never_lose_or_share_a_line() {
    let dir = tempfile::tempdir().unwrap();
    std::thread::scope(|scope| {
        for writer in 0..4 {
            let dir = dir.path();
            scope.spawn(move || {
                for note in 0..10 {
                    done(dir, &["note", "lead", &format!("w{writer}-{note}")]);
                }
            });
        }
    });
    let events = text(dir.path(), "lead.events");
    let mut found: Vec<&str> = events.lines().map(said).collect();
    found.sort_unstable();
    found.dedup();
    assert_eq!(found.len(), 40, "{events}");
}

#[test]
fn a_role_or_name_with_a_path_part_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("pass");
    for role in ["", ".", "..", "a/b", "../up", "a b"] {
        for args in [
            &["note", role, "x"][..],
            &["wait", role],
            &["run", role, "name", "true"],
            &["run", "lead", role, "true"],
        ] {
            let out = pass(&folder, args);
            assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
        }
    }
    assert!(!folder.exists(), "nothing is written for a refused name");
}

#[test]
fn an_urgent_file_ends_the_wait_and_the_events_since_the_seen_mark_are_printed() {
    let dir = tempfile::tempdir().unwrap();
    done(dir.path(), &["note", "lead", "read before"]);
    fs::write(dir.path().join("lead.seen"), "1\n").unwrap();
    done(dir.path(), &["note", "lead", "new one"]);
    done(dir.path(), &["note", "lead", "--urgent", "come now"]);
    let out = done(dir.path(), &["wait", "lead"]);
    let lines: Vec<&str> = out.lines().collect();
    assert!(lines[0].starts_with("URGENT: "), "{out}");
    assert!(lines[0].ends_with("come now"), "{out}");
    assert!(
        lines[1].starts_with("pass ") && lines[1].ends_with(" UTC, 2 events"),
        "{out}"
    );
    assert_eq!(said(lines[2]), "new one");
    assert_eq!(said(lines[3]), "come now");
    assert_eq!(lines.len(), 4, "{out}");
    assert_eq!(text(dir.path(), "lead.seen").trim(), "3");
    assert!(!dir.path().join("lead.urgent").exists());
}

#[test]
fn one_wait_per_role() {
    let dir = tempfile::tempdir().unwrap();
    let held = fs::File::create(dir.path().join("lead.lock")).unwrap();
    held.lock().unwrap();
    fs::write(dir.path().join("lead.urgent"), "12:00 x\n").unwrap();
    let out = pass(dir.path(), &["wait", "lead"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(dir.path().join("lead.urgent").exists());
    drop(held);
    done(dir.path(), &["wait", "lead"]);
}

#[test]
fn a_finished_command_gives_one_line_with_its_result_and_its_last_line() {
    let dir = tempfile::tempdir().unwrap();
    let gate = dir.path().join("gate");
    let script =
        "until [ -e \"$0\" ]; do sleep 0.05; done; echo first; echo --dir last >&2; exit 3";
    let gate_name = gate.to_str().unwrap();
    done(
        dir.path(),
        &["run", "lead", "build", "sh", "-c", script, gate_name],
    );
    // The command still waits for the gate, so the call has not waited for it.
    assert_eq!(text(dir.path(), "lead.events"), "");
    fs::write(&gate, "").unwrap();
    let started = Instant::now();
    let line = loop {
        let events = text(dir.path(), "lead.events");
        if events.ends_with('\n') {
            break events;
        }
        assert!(started.elapsed() < Duration::from_secs(20), "no line");
        std::thread::sleep(Duration::from_millis(50));
    };
    let line = said(line.trim_end());
    let rest = line.strip_prefix("build rc=3 ").expect(line);
    let (log, last) = rest.split_once(" | ").expect(line);
    assert_eq!(last, "--dir last");
    assert_eq!(fs::read_to_string(log).unwrap(), "first\n--dir last\n");
}

#[test]
fn the_folder_is_below_the_state_folder_unless_one_is_named() {
    let dir = tempfile::tempdir().unwrap();
    let note = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .arg("pass")
            .args(args)
            .env_remove("PLANGRAPH_PASS_DIR")
            .env("XDG_STATE_HOME", dir.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    note(&["note", "lead", "below"]);
    assert!(dir.path().join("plangraph/pass/lead.events").is_file());
    let named = dir.path().join("named");
    note(&["note", "--dir", named.to_str().unwrap(), "lead", "named"]);
    assert!(named.join("lead.events").is_file());
}
