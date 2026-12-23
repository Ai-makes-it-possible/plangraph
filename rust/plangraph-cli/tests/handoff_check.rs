//! The `handoff-check` binary: the fixed card form, its reasons and the worklog of Done lines.

#[path = "support/handoff_card.rs"]
mod handoff_card;

use handoff_card::{card, card_with, Home, HEADER};
use std::fs;

#[test]
fn a_valid_card_passes_and_writes_no_worklog_without_log() {
    let home = Home::new();
    let (code, out) = home.check_card(&card(&[]));
    assert_eq!(code, 0, "{out}");
    assert!(out.starts_with("ok:") && out.contains("2 Done"), "{out}");
    assert!(!home.worklog().exists());
}

#[test]
fn every_form_error_is_named() {
    let home = Home::new();
    let long = "- x\n".repeat(30);
    for (text, expected) in [
        (String::new(), "card is empty"),
        (
            card(&[]).replace("## Traps\n- none\n", ""),
            "missing heading \"## Traps\"",
        ),
        (
            card(&[]).replace("## Traps", "## Notes\n- x\n## Traps"),
            "unexpected heading \"## Notes\"",
        ),
        (
            format!("{}## Goal\n- again\n", card(&[])),
            "duplicate heading \"## Goal\"",
        ),
        (
            card(&[])
                .replace("## Planned", "## Swap")
                .replace("## Open", "## Planned")
                .replace("## Swap", "## Open"),
            "heading order: got ",
        ),
        (card(&[("Traps", long.trim_end())]), "max 40"),
        (
            card_with("# L1 card build-L1 2026-10-31T05:10Z", &[]),
            "line 1: header must be",
        ),
        (
            card_with("# L1 card · build-L1-0002 · 2026-13-31T05:10Z", &[]),
            "is not a valid UTC date",
        ),
        (
            card(&[("Traps", "")]),
            "section \"## Traps\" is empty: write \"- none\"",
        ),
        (
            card(&[("Traps", "- none\n- x")]),
            "\"- none\" must be the only line",
        ),
        (
            card_with("# L1 card ·    · 2026-10-31T05:10Z", &[]),
            "line 1: header must be",
        ),
        // Sections quoted in a code fence are text.
        (
            card(&[]).replacen("## Goal", "```\n## Goal", 1) + "```\n",
            "missing heading \"## Goal\"",
        ),
        // The restart reader looks for the heading exactly.
        (
            card(&[]).replace("## Drill-down", "##  Drill-down"),
            "missing heading \"## Drill-down\"",
        ),
        (
            card(&[("Done", "- 11-01T06:00Z D-1 - evidence text")]),
            "is not a date in the card's year",
        ),
        (
            card(&[("Done", "- 10-31T04:44Z D-1 -")]),
            "Done line must be",
        ),
        (
            card(&[("Done", "- 10-31 D-1 - evidence text")]),
            "must be a UTC MM-DDTHH:MMZ",
        ),
        (
            card(&[("Done", "- 02-29T04:44Z D-1 - evidence text")]),
            "is not a date in the card's year",
        ),
        (
            card(&[("Done", "- 10-31T04:44Z lower - evidence text")]),
            "must be a keeper KEY or D-nnnn",
        ),
        (
            card(&[("Done", "- 10-31T04:44Z D-1 main evidence text")]),
            "must be a sha",
        ),
        (
            card(&[("Done", "- 10-31T04:44Z D-1 - tbd")]),
            "Done evidence missing",
        ),
    ] {
        let (code, out) = home.check_card(&text);
        assert_eq!(code, 1, "{expected}: {out}");
        assert!(out.contains(expected), "{expected}: {out}");
    }
}

#[test]
fn a_secret_like_or_oversized_file_is_refused_unread() {
    let home = Home::new();
    for name in ["deploy.token", "keeper.dsn", ".credentials.json"] {
        let path = home.write(name, "hidden-value\n");
        let (code, out) = home.check(&[path.to_str().unwrap()]);
        assert_eq!(code, 1, "{out}");
        assert!(out.contains("secret-like file") && !out.contains("hidden-value"));
    }
    let path = home.write("big.card.md", &"x".repeat(70_000));
    let (code, out) = home.check(&[path.to_str().unwrap()]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("larger than 65536 bytes"), "{out}");
    let (code, out) = home.check(&["no-such.card.md"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("cannot read"), "{out}");
}

#[test]
fn usage_and_version_exit_codes() {
    let home = Home::new();
    assert_eq!(home.check(&[]).0, 2);
    assert_eq!(home.check(&["a", "b"]).0, 2);
    assert_eq!(home.check(&["a", "--bogus"]).0, 2);
    // The release rollout probes every installed binary with `--version`.
    let (code, out) = home.check(&["--version"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.starts_with("handoff-check "), "{out}");
}

#[test]
fn check_card_json_prints_the_reasons_and_logs_nothing() {
    let home = Home::new();
    let good = home.write("good.card.md", &card(&[]));
    let (code, out) = home.check(&[good.to_str().unwrap(), "--check-card-json"]);
    assert_eq!((code, out.trim()), (0, "[]"));
    let bad = home.write("bad.card.md", &card(&[("Traps", "")]));
    let (code, out) = home.check(&["--check-card-json", bad.to_str().unwrap()]);
    assert_eq!(code, 1, "{out}");
    let reasons: Vec<String> = serde_json::from_str(&out).unwrap();
    assert_eq!(reasons, ["section \"## Traps\" is empty: write \"- none\""]);
    assert!(!home.worklog().exists());
    let (code, _) = home.check(&[good.to_str().unwrap(), "--check-card-json", "--log"]);
    assert_eq!(code, 2);
}

fn logged(home: &Home) -> Vec<serde_json::Value> {
    fs::read_to_string(home.worklog())
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|_| panic!("torn row: {line}")))
        .collect()
}

#[test]
fn log_appends_each_done_line_once_whatever_card_holds_it() {
    let home = Home::new();
    // A row the earlier checker wrote, for the first Done line, from another card and session.
    let seeded = r#"{"ts": "2026-10-31T04:44Z", "role": "old", "session": "old-0001", "item": "D-3294", "ref": "07e60525", "evidence": "CI run 41168126109 green", "src": "/elsewhere/old.card.md"}"#;
    // No final newline, as a killed writer would leave it.
    home.write("fleet/worklog.jsonl", seeded);
    let path = home.write("handoff.card.md", &card(&[]));
    let (code, out) = home.check(&[path.to_str().unwrap(), "--log"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("1 new in "), "{out}");
    let rows = logged(&home);
    assert_eq!(rows.len(), 2);
    let keys: Vec<&String> = rows[1].as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        ["ts", "role", "session", "item", "ref", "evidence", "src"]
    );
    assert_eq!(rows[1]["ts"], "2026-10-31T03:12Z");
    assert_eq!(rows[1]["role"], "L1");
    assert_eq!(rows[1]["session"], "build-L1-0002");
    assert_eq!(rows[1]["ref"], "PR#257");
    let (code, out) = home.check(&[path.to_str().unwrap(), "--log"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("0 new in "), "{out}");
    assert_eq!(logged(&home).len(), 2);
}

#[test]
fn a_done_stamp_later_than_the_card_belongs_to_the_year_before_and_a_dash_is_null() {
    let home = Home::new();
    let text = card_with(
        "# L1 card · build-L1-0002 · 2027-01-01T00:10Z",
        &[("Done", "- 12-31T23:50Z D-9 - merged and green")],
    );
    let path = home.write("handoff.card.md", &text);
    assert_eq!(home.check(&[path.to_str().unwrap(), "--log"]).0, 0);
    let rows = logged(&home);
    assert_eq!(rows[0]["ts"], "2026-12-31T23:50Z");
    assert!(rows[0]["ref"].is_null());
}

#[test]
fn concurrent_log_runs_append_one_copy_of_each_line() {
    let home = Home::new();
    let path = home.write("handoff.card.md", &card(&[]));
    let children: Vec<_> = (0..8)
        .map(|_| {
            home.command(env!("CARGO_BIN_EXE_handoff-check"))
                .args([path.to_str().unwrap(), "--log"])
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
    assert_eq!(logged(&home).len(), 2);
}

#[test]
fn a_failing_card_logs_nothing_and_an_unwritable_worklog_is_a_reason() {
    let home = Home::new();
    let path = home.write("handoff.card.md", &card(&[("Traps", "")]));
    assert_eq!(home.check(&[path.to_str().unwrap(), "--log"]).0, 1);
    assert!(!home.worklog().exists());
    fs::create_dir_all(home.worklog()).unwrap();
    let path = home.write("handoff.card.md", &card(&[]));
    let (code, out) = home.check(&[path.to_str().unwrap(), "--log"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("cannot log to "), "{out}");
    assert!(HEADER.contains("build-L1"));
}

#[test]
fn an_item_key_with_a_further_colon_is_an_id() {
    let home = Home::new();
    let done = "- 10-31T04:44Z plangraph:plangraph:ALIAS.1 - merged and green";
    let (code, out) = home.check_card(&card(&[("Done", done)]));
    assert_eq!(code, 0, "{out}");
}

#[test]
fn half_a_record_from_a_killed_writer_does_not_stay_in_the_worklog() {
    let home = Home::new();
    home.write("fleet/worklog.jsonl", "{\"ts\": \"2026-10-31T0");
    let path = home.write("handoff.card.md", &card(&[]));
    let (code, out) = home.check(&[path.to_str().unwrap(), "--log"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(logged(&home).len(), 2);
}

/// A write that stops part way, as on a full disk, leaves the worklog as it was.
#[cfg(unix)]
#[test]
fn a_write_that_cannot_finish_leaves_no_half_record() {
    use std::os::unix::process::CommandExt;
    let home = Home::new();
    let seeded = format!("{}\n", serde_json::json!({"note": "n".repeat(3000)}));
    home.write("fleet/worklog.jsonl", &seeded);
    let path = home.write("handoff.card.md", &card(&[]));
    let mut command = home.command(env!("CARGO_BIN_EXE_handoff-check"));
    command.args([path.to_str().unwrap(), "--log"]);
    // Room for part of the first new record only.
    let limit = seeded.len() as libc::rlim_t + 40;
    // SAFETY: only async-signal-safe calls run between fork and exec.
    unsafe {
        command.pre_exec(move || {
            libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
            let size = libc::rlimit {
                rlim_cur: limit,
                rlim_max: limit,
            };
            if libc::setrlimit(libc::RLIMIT_FSIZE, &size) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let out = command.output().unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(fs::read_to_string(home.worklog()).unwrap(), seeded);
}
