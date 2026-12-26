//! The published `handoff-check`: card form, In flight coverage and the worklog of Done lines.
#![cfg(target_os = "linux")]

#[path = "handoff_check/children.rs"]
mod children;
use serde_json::{json, Value};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output, Stdio},
};

const SID: &str = "11111111-2222-3333-4444-555555555555";
const CHILD: &str = "66666666-7777-8888-9999-000000000000";
const DONE: &str = "- 12-19T09:00Z DEMO-ITEM abc1234 CI run 7 green";

struct Fixture(tempfile::TempDir);

impl Fixture {
    fn new() -> Self {
        let fixture = Self(tempfile::tempdir().unwrap());
        fs::create_dir(fixture.path("bin")).unwrap();
        fixture.program("claude", "cat \"$HOME/agents.json\"");
        fixture.write("agents.json", "[]");
        fixture
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.path(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    fn program(&self, name: &str, body: &str) {
        pg_worker_core::executable_test_support::write_executable(
            self.path("bin").join(name),
            format!("#!/bin/sh\n{body}\n"),
        );
    }

    fn card(&self, name: &str, done: &str, in_flight: &str) -> PathBuf {
        self.write(name, &card(done, in_flight))
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_handoff-check"));
        command
            .env_clear()
            .env("HOME", self.0.path())
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.path("bin").display()),
            )
            .current_dir(self.0.path())
            .args(args);
        command
    }

    fn run(&self, args: &[&str]) -> (i32, String, String) {
        text(&self.command(args).output().unwrap())
    }

    fn worklog(&self) -> Vec<Value> {
        fs::read_to_string(self.path(".local/state/fleet/worklog.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

fn text(out: &Output) -> (i32, String, String) {
    (
        out.status.code().unwrap(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn card(done: &str, in_flight: &str) -> String {
    format!(
        "# L1 card · routing-0001 · 2026-12-20T10:00Z\n## Goal\n- land the batch\n## Keeper\n- none\n\
         ## Done\n{done}\n## In flight\n{in_flight}\n## Planned\n1. DEMO-NEXT next\n## Open\n- none\n\
         ## Traps\n- none\n## Drill-down\n- none\n"
    )
}

#[test]
fn published_binary_matches_card_and_worklog_contract() {
    let f = Fixture::new();
    f.card("a.card.md", DONE, "- none");
    assert_eq!(f.run(&["a.card.md"]).0, 0);
    assert!(f.worklog().is_empty(), "a plain check writes nothing");
    let (code, out, _) = f.run(&["a.card.md", "--log"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("1 new worklog line"), "{out}");
    let rows = f.worklog();
    assert_eq!(rows.len(), 1);
    for (key, value) in [
        ("ts", "2026-12-19T09:00Z"),
        ("role", "L1"),
        ("session", "routing-0001"),
        ("item", "DEMO-ITEM"),
        ("ref", "abc1234"),
        ("evidence", "CI run 7 green"),
        ("src", "a.card.md"),
    ] {
        assert_eq!(rows[0][key], value, "{rows:?}");
    }
    // The same finished step from another card and session appends nothing.
    let other = card(DONE, "- none").replace("routing-0001", "routing-0002");
    f.write("deep/b.card.md", &other);
    let (code, out, _) = f.run(&["deep/b.card.md", "--log"]);
    assert_eq!((code, f.worklog().len()), (0, 1), "{out}");
}

#[test]
fn a_card_whose_file_name_is_not_utf_8_is_logged() {
    use std::os::unix::ffi::OsStrExt;
    let f = Fixture::new();
    let name = std::ffi::OsStr::from_bytes(b"\xff.card.md");
    fs::write(f.0.path().join(name), card(DONE, "- none")).unwrap();
    let out = f.command(&[]).arg(name).arg("--log").output().unwrap();
    let (code, out, err) = text(&out);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(f.worklog()[0]["src"], "\u{fffd}.card.md");
}

#[test]
fn without_a_home_directory_the_fleet_records_are_not_taken_as_empty() {
    let f = Fixture::new();
    f.card("a.card.md", DONE, "- none");
    let out = f
        .command(&["a.card.md"])
        .env_remove("HOME")
        .output()
        .unwrap();
    let (code, out, _) = text(&out);
    assert_eq!(code, 1);
    assert_eq!(out, "cannot read the fleet records: no home directory\n");
}

#[test]
fn a_done_stamp_may_lie_one_hour_after_the_card() {
    let f = Fixture::new();
    for (stamp, code) in [("12-20T11:00Z", 0), ("12-20T11:01Z", 1)] {
        f.card("a.card.md", &format!("- {stamp} DEMO-X - done"), "- none");
        assert_eq!(f.run(&["a.card.md"]).0, code, "{stamp}");
    }
}

#[test]
fn a_stored_donor_row_is_not_logged_again_and_an_unreadable_log_refuses() {
    let f = Fixture::new();
    let log = f.path("shared.jsonl");
    let row = json!({"ts":"12-19T09:00Z","role":"L2","session":"old-0001","item":"DEMO-ITEM",
        "ref":"abc1234","evidence":"CI  run 7 green","src":"/elsewhere.card.md"});
    fs::write(&log, format!("{row}\n")).unwrap();
    f.card("a.card.md", DONE, "- none");
    let logged = |f: &Fixture| {
        text(
            &f.command(&["a.card.md", "--log"])
                .env("FLEET_WORKLOG", &log)
                .output()
                .unwrap(),
        )
    };
    assert_eq!(logged(&f).0, 0);
    assert_eq!(fs::read_to_string(&log).unwrap().lines().count(), 1);
    fs::write(&log, "{\"ts\":\n").unwrap();
    let (code, out, _) = logged(&f);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("line 1 of the worklog is unreadable"), "{out}");
    assert_eq!(fs::read_to_string(&log).unwrap(), "{\"ts\":\n");
}

#[test]
fn concurrent_duplicate_writes_collapse() {
    let f = Fixture::new();
    f.card("a.card.md", DONE, "- none");
    let children: Vec<_> = (0..8)
        .map(|_| {
            f.command(&["a.card.md", "--log"])
                .stdout(Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
    assert_eq!(f.worklog().len(), 1);
}

#[test]
fn malformed_and_incompatible_cards_name_the_field_and_not_the_contents() {
    let f = Fixture::new();
    let good = card(DONE, "- none");
    let long = good.clone() + &"- filler\n".repeat(30);
    let cases = [
        (good.replace("## Open\n- none\n", ""), "headings must be"),
        (
            good.replace("## Open\n- none\n", "## Open\n"),
            "`Open` is empty",
        ),
        (
            good.replace("## Open\n- none\n", "## Open\n- none\n- PRIVATE\n"),
            "`- none` stands alone",
        ),
        (good.replace("# L1 card", "# L1 status"), "line 1 must be"),
        (long, "at most 40"),
        (
            card("- 12-19 PRIVATE done", "- none"),
            "`Done` line 1: must be",
        ),
        (
            card("- 12-19T09:00Z DEMO-X abc1234", "- none"),
            "`Done` line 1",
        ),
        (
            card("- 12-25T09:00Z DEMO-X - PRIVATE", "- none"),
            "no date within",
        ),
        (
            card("- 02-30T09:00Z DEMO-X - PRIVATE", "- none"),
            "no date within",
        ),
        (
            card("- none", "- DEMO-X PRIVATE running"),
            "`In flight` line 1",
        ),
        (
            card("- none", "- DEMO-X PRIVATE since 25:00Z next check 10:00Z"),
            "`In flight` line 1",
        ),
    ];
    for (index, (text, reason)) in cases.iter().enumerate() {
        f.write("bad.card.md", text);
        let (code, out, err) = f.run(&["bad.card.md", "--log"]);
        assert_eq!(code, 1, "case {index}: {out}{err}");
        assert!(out.contains(reason), "case {index}: {out}");
        assert!(
            !format!("{out}{err}").contains("PRIVATE"),
            "case {index}: {out}"
        );
        let (code, out, _) = f.run(&["bad.card.md", "--check-card-json"]);
        let reasons: Vec<String> = serde_json::from_str(&out).unwrap();
        assert_eq!(code, 1, "case {index}");
        assert!(
            reasons.iter().any(|r| r.contains(reason)),
            "case {index}: {out}"
        );
    }
    assert!(f.worklog().is_empty());
    f.write("good.card.md", &good);
    assert_eq!(f.run(&["good.card.md", "--check-card-json"]).1, "[]\n");
    assert!(f.worklog().is_empty());
    let (code, out, _) = f.run(&["missing.card.md"]);
    assert_eq!(code, 1);
    assert!(out.contains("cannot read card"), "{out}");
    for args in [
        &[][..],
        &["good.card.md", "--log", "--check-card-json"],
        &["good.card.md", "--unknown"],
        &["good.card.md", "bad.card.md"],
    ] {
        assert_eq!(f.run(args).0, 2, "{args:?}");
    }
    assert_eq!(f.run(&["--version"]).0, 0);
}

#[test]
fn the_skill_card_block_carries_the_same_headings() {
    let skill = include_str!("../../../skills/fleet-handoff/SKILL.md");
    let block = skill.split_once("# <role> card ·").unwrap().1;
    let block = block.split_once("```").unwrap().0;
    let headings: Vec<&str> = block
        .lines()
        .filter_map(|line| line.strip_prefix("## "))
        .collect();
    assert_eq!(headings, plangraph_cli::handoff_check::HEADINGS);
}

/// Both card-check modes refuse a bypass line without live routing authority.
#[test]
fn handoff_check_refuses_card_bypasses_without_a_live_grant() {
    let fx = Fixture::new();
    let form = card(DONE, "- none");
    let line = "- push --no-verify";
    let form = form.replace("## Traps\n- none", &format!("## Traps\n{line}"));
    let number = form.lines().position(|text| text == line).unwrap() + 1;
    let path = fx.write("card.md", &form);
    let path = path.to_str().unwrap();
    let (code, out, _) = fx.run(&[path]);
    assert_eq!(code, 1);
    assert!(out.contains(&format!("line {number}: gate bypass refused (rule 3.55)")));
    let (code, out, _) = fx.run(&[path, "--check-card-json"]);
    let reasons: Vec<String> = serde_json::from_str(&out).unwrap();
    assert_eq!(code, 1);
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert!(reasons[0].starts_with(&format!("line {number}: gate bypass refused (rule 3.55)")));
}
