//! A later review round continues the reviewer's own session, or says why it cannot.
use super::*;
use crate::run::{
    group::Confinement,
    supervise::{Config, RunSpec},
    supervisor::{Supervisor, SupervisorCfg},
};
use std::{collections::BTreeSet, path::PathBuf};

const HOST: &str = "host-a";

struct Fixture {
    dir: tempfile::TempDir,
    supervisor: Supervisor,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let supervisor = Supervisor::new(SupervisorCfg::new(Config {
            state_dir: dir.path().join("state"),
            host: HOST.into(),
            confinement: Confinement::Plain,
            ..Config::default()
        }))
        .unwrap();
        Fixture { dir, supervisor }
    }

    fn state(&self) -> PathBuf {
        self.dir.path().join("state")
    }

    /// A harness of this name that records what it was asked and announces session `announced`.
    fn harness(&self, name: &str, announced: &str) -> Vec<String> {
        let path = self.dir.path().join(name);
        let init = match name {
            "claude" => {
                format!(r#"{{"type":"system","subtype":"init","session_id":"{announced}"}}"#)
            }
            "agy" => format!(r#"{{"event":"init","conversation_id":"{announced}"}}"#),
            _ => format!(r#"{{"type":"thread.started","thread_id":"{announced}"}}"#),
        };
        // More output than the retained head and tail keep, and a foreign event on stderr.
        crate::executable_test_support::write_ready_executable(
            &path,
            format!(
                "#!/bin/sh\n[ $# -gt 0 ] || exit 0\necho \"$@\" > {0}.argv\ncat > {0}.stdin\n\
                 echo '{{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"stderr\"}}' >&2\n\
                 yes '{{\"type\":\"noise\"}}' | head -c 300000\necho\necho '{init}'\n\
                 yes '{{\"type\":\"noise\"}}' | head -c 300000\necho\n",
                path.display()
            ),
        );
        let program = path.to_str().unwrap().to_owned();
        match name {
            "claude" => [&program, "-p", "--output-format", "stream-json"]
                .map(str::to_owned)
                .to_vec(),
            "agy" => [&program, "--output-format", "stream-json", "-p", ""]
                .map(str::to_owned)
                .to_vec(),
            _ => [&program, "exec", "--json", "-"]
                .map(str::to_owned)
                .to_vec(),
        }
    }

    fn asked(&self, name: &str) -> (String, String) {
        let read = |suffix: &str| {
            std::fs::read_to_string(self.dir.path().join(format!("{name}.{suffix}"))).unwrap()
        };
        (read("argv").trim().to_owned(), read("stdin"))
    }

    fn run(&self, run_id: &str, argv: &[String], base: &Value, prompt: &str) -> RunRecord {
        self.supervisor
            .start(RunSpec {
                run_id: run_id.into(),
                job_id: "job-1".into(),
                program: argv[0].clone().into(),
                args: argv[1..].iter().map(Into::into).collect(),
                cwd: self.dir.path().into(),
                env: std::env::vars_os().collect(),
                stdin: Some(prompt.as_bytes().to_vec()),
                base: base.as_object().unwrap().clone(),
                events: Vec::new(),
                finish: None,
                allow_shas: BTreeSet::new(),
            })
            .unwrap();
        let end = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            let record = RunRecord::read(&self.state(), run_id);
            if let Ok(record) = record {
                if record.status().is_some_and(Status::is_terminal) {
                    return record;
                }
            }
            assert!(std::time::Instant::now() < end, "{run_id} did not end");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn leg(harness: &str) -> Value {
    json!({"harness":harness, "family":"fam", "model":"model-1"})
}

fn base(harness: &str, review_base: &str, head: &str) -> Value {
    json!({"role":"review", "cwd":"/repo", "review_base":review_base, "head_sha":head,
        "attempts":[{"leg":leg(harness), "status":"running"}]})
}

/// Round two of `previous` as the spawner asks for it; returns the command and the record fields.
fn continued(
    fixture: &Fixture,
    run_id: &str,
    previous: &str,
    harness: &str,
    argv: &[String],
    mut fields: Value,
) -> (Vec<String>, Value) {
    let mut command = argv.to_vec();
    continue_round(
        &fixture.state(),
        Some(run_id),
        HOST,
        &json!({"review_previous_run":previous}),
        &leg(harness),
        &mut command,
        &mut fields,
    );
    (command, fields)
}

#[test]
fn round_two_resumes_the_recorded_session_and_sends_only_the_delta() {
    for (harness, form) in [
        ("claude", "-p --resume sess-1 --output-format stream-json"),
        (
            "agy",
            "--output-format stream-json --conversation sess-1 -p",
        ),
        ("codex", "exec --json resume sess-1 -"),
    ] {
        let fixture = Fixture::new();
        let argv = fixture.harness(harness, "sess-1");
        let first = fixture.run("run-r1", &argv, &base(harness, "aaa", "bbb"), "whole diff");
        assert_eq!(
            first.get("review_session_id"),
            Some(&json!("sess-1")),
            "{harness}"
        );
        assert_eq!(first.get("review_session_reason"), Some(&Value::Null));

        let (command, fields) = continued(
            &fixture,
            "run-r2",
            "run-r1",
            harness,
            &argv,
            base(harness, "bbb", "ccc"),
        );
        assert_eq!(fields["resume"], "resumed", "{fields}");
        assert_eq!(fields["review_previous_run"], "run-r1");
        let second = fixture.run("run-r2", &command, &fields, "delta bbb..ccc and the reply");
        let (asked, stdin) = fixture.asked(harness);
        assert!(asked.starts_with(form), "{harness}: {asked}");
        assert_eq!(stdin, "delta bbb..ccc and the reply");
        assert_eq!(second.get("review_session_id"), Some(&json!("sess-1")));
        assert_eq!(second.get("resume"), Some(&json!("resumed")));
        assert_eq!(second.status(), Some(Status::Completed));
    }
}

#[test]
fn a_resumed_command_that_announces_another_session_is_no_verdict() {
    let fixture = Fixture::new();
    let argv = fixture.harness("claude", "sess-1");
    fixture.run("run-r1", &argv, &base("claude", "aaa", "bbb"), "x");
    let (command, fields) = continued(
        &fixture,
        "run-r2",
        "run-r1",
        "claude",
        &argv,
        base("claude", "bbb", "ccc"),
    );
    fixture.harness("claude", "sess-other");
    let second = fixture.run("run-r2", &command, &fields, "delta");
    assert_eq!(second.status(), Some(Status::Failed));
    assert_eq!(
        second.get("reason"),
        Some(&json!("review_session_mismatch"))
    );
    assert_eq!(second.get("resume"), Some(&json!("unavailable")));
}

#[test]
fn a_round_that_cannot_resume_records_why_and_keeps_the_fresh_command() {
    let fixture = Fixture::new();
    let argv = fixture.harness("claude", "sess-1");
    fixture.run("run-r1", &argv, &base("claude", "aaa", "bbb"), "x");
    let next = base("claude", "bbb", "ccc");
    let with = |key: &str, value: Value| {
        let mut fields = next.clone();
        fields[key] = value;
        fields
    };
    let cases = [
        (
            "opencode",
            "run-r1",
            next.clone(),
            "the leg has no resume form",
        ),
        (
            "agy",
            "run-r1",
            next.clone(),
            "another reviewer ran the previous round",
        ),
        (
            "claude",
            "run-none",
            next.clone(),
            "no record of the previous review",
        ),
        (
            "claude",
            "run-r1",
            with("cwd", json!("/other")),
            "the previous round reviewed another repository",
        ),
        (
            "claude",
            "run-r1",
            with("review_base", json!("aaa")),
            "the request is not the delta from the previously reviewed head",
        ),
        (
            "claude",
            "run-r1",
            with("review_group", json!({"part":1})),
            "part reviews are not continued",
        ),
    ];
    for (harness, previous, fields, reason) in cases {
        let (command, fields) = continued(&fixture, "run-r2", previous, harness, &argv, fields);
        assert_eq!(command, argv, "{reason}");
        assert_eq!(fields["resume"], "unavailable", "{reason}");
        assert_eq!(fields["resume_reason"], reason);
    }
    let mut command = argv.clone();
    let mut fields = next.clone();
    continue_round(
        &fixture.state(),
        None,
        "host-b",
        &json!({"review_previous_run":"run-r1"}),
        &leg("claude"),
        &mut command,
        &mut fields,
    );
    assert_eq!(
        fields["resume_reason"],
        "the previous round ran on another host"
    );
    // A request that names no previous round is left alone.
    let mut fields = next.clone();
    continue_round(
        &fixture.state(),
        None,
        HOST,
        &json!({}),
        &leg("claude"),
        &mut command,
        &mut fields,
    );
    assert_eq!((command, fields), (argv, next));
}

#[test]
fn two_rounds_never_continue_one_session_at_once() {
    let fixture = Fixture::new();
    let argv = fixture.harness("claude", "sess-1");
    fixture.run("run-r1", &argv, &base("claude", "aaa", "bbb"), "x");
    let ask = |run_id: &str| {
        continued(
            &fixture,
            run_id,
            "run-r1",
            "claude",
            &argv,
            base("claude", "bbb", "ccc"),
        )
        .1
    };
    assert_eq!(ask("run-r2")["resume"], "resumed");
    assert_eq!(
        ask("run-r3")["resume_reason"],
        "another round is continuing that session"
    );
    // A retry of the same run keeps its claim; an ended claimant gives the session back.
    assert_eq!(ask("run-r2")["resume"], "resumed");
    fixture.run("run-r2", &argv, &base("claude", "bbb", "ccc"), "x");
    assert_eq!(ask("run-r3")["resume"], "resumed");
}

#[test]
fn only_structured_stdout_events_name_a_session() {
    let watched = |harness: &str, structured: bool, blocks: &[&str]| {
        let mut witness = SessionWitness {
            harness: harness.into(),
            structured,
            expected: None,
            found: None,
            problem: None,
            mid_line: false,
        };
        for block in blocks {
            witness.feed(block);
        }
        witness.outcome().0
    };
    let init = "{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"one\"}\n";
    let other = "{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"two\"}\n";
    assert_eq!(watched("claude", true, &[init]), Ok("one".into()));
    assert_eq!(
        watched("claude", true, &[init, other]),
        Err("the harness announced conflicting session ids")
    );
    // The rest of a line that was cut is text of that line, not an event.
    assert_eq!(
        watched("claude", true, &["a long line ", init]),
        Err("no session id was announced")
    );
    assert_eq!(
        watched(
            "codex",
            false,
            &["{\"type\":\"thread.started\",\"thread_id\":\"t\"}\n"]
        ),
        Err("the review command prints no structured session events")
    );
    let flag = "{\"event\":\"init\",\"conversation_id\":\"--all\"}\n";
    assert_eq!(
        watched("agy", true, &[flag]),
        Err("the harness announced an invalid session id")
    );
    let fixture: Value = serde_json::from_str(
        include_str!("../../../tests/fixtures/agy/agy-text-run.jsonl")
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(session_id_from_event("agy", &fixture), Some(Ok("c1")));
}
