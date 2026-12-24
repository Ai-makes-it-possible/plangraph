//! The last gate before the spawner process reads every source again: what changes or cannot be
//! read after the claims still stops the start.

use super::feeder_safety_support::{Feeder, STATE};
use super::grant::{self, git, row};
use super::live::{assert_stays_dry, live_computer, scheduled, starts, ON, POLICY, SETTING};
use super::live_findings::{attempt, put, with_policy};
use super::live_guard::assert_stopped;
use std::fs;

const SESSIONS: &str = ".local/state/routing/launch/sessions/hand.json";
const SESSION: &str = r#"{"name":"writer","session_name":"hand","host":"fixture-writer","pid":1}"#;

/// A live computer with two places by the policy and by the setting, and these `lines` of policy.
fn two_places(lines: &str) -> Feeder {
    let feeder = with_policy(lines);
    let policy = fs::read_to_string(feeder.at(POLICY)).unwrap();
    feeder.write(
        POLICY,
        policy.replace("fixture-writer = 1", "fixture-writer = 2"),
    );
    feeder
}

/// A grant withdrawn on the decision log during the dispatch stops the start.
#[test]
fn a_grant_withdrawn_during_the_dispatch_stops_the_spawn() {
    let feeder = with_policy("");
    let origin = feeder.at("log-origin.git");
    let granting = git(&origin, &["rev-parse", "main"]);
    grant::publish(&feeder, &row("D-7711", "Withdrawn."));
    let withdrawn = git(&origin, &["rev-parse", "main"]);
    git(&origin, &["update-ref", "refs/heads/main", &granting]);
    feeder.write(
        "on-dispatch",
        format!("printf '%s\\n' {withdrawn} > \"$HOME/log-origin.git/refs/heads/main\"\n"),
    );
    let (_, row) = scheduled(&feeder);
    assert_stopped(&feeder, &row, "decision_withdrawn");
}

/// Without a recent success one writer runs, a hand writer that appeared meanwhile included,
/// a parked one too.
#[test]
fn a_computer_without_a_recent_success_admits_no_second_writer() {
    let parked = r#"{"runs":[{"run_id":"run-hand","role":"implement","status":"running","host":"fixture-writer","writer_place_released":true}]}"#;
    for during in [put(SESSIONS, SESSION), put("runs.json", parked)] {
        let feeder = two_places("");
        feeder.write("on-dispatch", &during);
        let (_, row) = scheduled(&feeder);
        assert_stopped(&feeder, &row, "canary_in_progress");
    }
}

/// A writer cap lowered and a token budget enabled during the dispatch bind this start.
#[test]
fn a_policy_changed_during_the_dispatch_binds_the_start() {
    let copy = "/bin/cp \"$HOME/later.toml\" \"$HOME/deploy/feeder/policy.toml\"\n";

    // A recent success, so that only the lowered cap holds the second writer.
    let feeder = two_places("");
    feeder.write("attempts.json", attempt(0));
    let policy = fs::read_to_string(feeder.at(POLICY)).unwrap();
    feeder.write(
        "later.toml",
        policy.replace("fixture-writer = 2", "fixture-writer = 1"),
    );
    feeder.write("on-dispatch", format!("{}{copy}", put(SESSIONS, SESSION)));
    let (_, row) = scheduled(&feeder);
    assert_stopped(&feeder, &row, "max_writers");

    let feeder = with_policy("");
    feeder.write("attempts.json", attempt(2000));
    let policy = fs::read_to_string(feeder.at(POLICY)).unwrap();
    feeder.write(
        "later.toml",
        format!("token_budget_per_hour = 1000\n{policy}"),
    );
    feeder.write("on-dispatch", copy);
    let (_, row) = scheduled(&feeder);
    assert_stopped(&feeder, &row, "token_budget:2000/1000");
}

/// Attempts that cannot be read, or an ended one without its usage, leave no start.
#[test]
fn attempts_that_say_too_little_at_the_gate_stop_the_spawn() {
    let partial = attempt(5).replace(r#""tokens_out":0"#, r#""tokens_out":null"#);
    for (lines, later, reason) in [
        ("", "torn".to_owned(), "attempts_unavailable: "),
        (
            "token_budget_per_hour = 1000000\n",
            partial,
            "token_total_unknown: an ended attempt reports no token count",
        ),
    ] {
        let feeder = with_policy(lines);
        feeder.write("later.json", later);
        feeder.write(
            "on-dispatch",
            "/bin/cp \"$HOME/later.json\" \"$HOME/attempts.json\"\n",
        );
        let (_, row) = scheduled(&feeder);
        let said = row["reason"].as_str().unwrap();
        assert!(said.starts_with(reason), "{row}");
        assert!(!feeder.at("spawns").exists(), "{row}");
    }
}

/// The start the first batch of a tick made counts when the gate of the second one adds up.
#[test]
fn the_gate_counts_the_start_the_tick_already_made() {
    let feeder =
        two_places("token_budget_per_hour = 2500\nestimate_tokens = 1000\nbatch_max_items = 1\n");
    // Two families, so two batches.
    feeder.write("claim-bbb", "");
    feeder.write(
        "ready.json",
        r#"{"items":[{"key":"plangraph:AAA-1","state":"open","priority":20},{"key":"plangraph:BBB-1","state":"open","priority":10}]}"#,
    );
    feeder.write(
        "snapshot.json",
        r#"{"items":[{"key":"plangraph:AAA-1","state":"claimed","epoch":11},{"key":"plangraph:BBB-1","state":"claimed","epoch":33}]}"#,
    );
    feeder.write("attempts.json", attempt(0));
    feeder.write("later.json", attempt(1600));
    // At the second dispatch, 1600 tokens have ended: with the first start's 1000, over 2500.
    feeder.write(
        "on-dispatch",
        "if [ -f \"$HOME/dispatched\" ]; then /bin/cp \"$HOME/later.json\" \"$HOME/attempts.json\"; fi\n: > \"$HOME/dispatched\"\n",
    );
    let (exit, row) = scheduled(&feeder);
    assert_eq!(exit, 0, "{row}");
    assert_eq!(row["slots"], 1, "{row}");
    assert_eq!(row["stopped"], "token_budget:2600/2500", "{row}");
    assert_eq!(fs::read_to_string(feeder.at("spawns")).unwrap(), "spawn\n");
}

/// A start that cannot be taken back stays counted, and the tick says so as a fault.
#[test]
fn a_start_that_cannot_be_taken_back_is_a_fault() {
    let feeder = with_policy("");
    let old = |n: usize| {
        format!("{{\"at\":1,\"event\":\"start\",\"status_path\":\"/fixture/{n}/status.txt\"}}\n")
    };
    // The next row fills the record; the one after it must move a row to the kept list.
    feeder.write(
        &format!("{STATE}/starts.jsonl"),
        (0..4999).map(old).collect::<String>(),
    );
    fs::create_dir(feeder.at(STATE).join("permitted-starts.txt")).unwrap();
    feeder.write(
        "on-dispatch",
        ": > \"$HOME/.config/plangraph/feeder.off\"\n",
    );
    let (exit, row) = scheduled(&feeder);
    assert_eq!(exit, 2, "{row}");
    assert_eq!(row["error"], true, "{row}");
    assert_eq!(
        row["reason"], "kill_switch; start not taken back: start_record_unwritable",
        "{row}"
    );
    assert!(!feeder.at("spawns").exists());
    assert_eq!(starts(&feeder).len(), 5000);
}

/// A dry tick, a readback and a held tick list the runs without finishing any of them.
#[test]
fn a_tick_that_starts_nothing_leaves_the_run_records_alone() {
    let run = |feeder: &Feeder, mode: &str| {
        let output = feeder
            .command()
            .args([
                "feed",
                "--once",
                "--house-rules",
                "rules.md",
                "--live-facts",
            ])
            .args([mode])
            .env("PLANGRAPH_LIFECYCLE_PUBLISHER", feeder.at("bin/publisher"))
            .output()
            .unwrap();
        assert!(!output.stdout.is_empty(), "{output:?}");
    };
    let feeder = live_computer();
    feeder.script("publisher", ": >> \"$HOME/reconciled\"");
    for mode in ["--dry-run", "--readback", "--record-shadow"] {
        // Without a setting the last mode is a held tick.
        run(&feeder, mode);
        assert!(!feeder.at("reconciled").exists(), "{mode}");
    }
    assert_stays_dry(&feeder, "no_setting");
    feeder.write(SETTING, ON);
    run(&feeder, "--record-shadow");
    assert!(
        feeder.at("reconciled").exists(),
        "a live tick finishes runs"
    );
}

/// The public admission judges the roster itself: a card cannot narrow what counts as related.
#[test]
fn a_card_cannot_claim_the_started_only_exception_for_new_items() {
    use std::io::Write;
    use std::process::Stdio;

    let feeder = live_computer();
    let policy = fs::read_to_string(feeder.at(POLICY)).unwrap();
    feeder.write(POLICY, format!("open_pr_bound = 0\n{policy}"));
    feeder.script("gh", "printf '[0]'");
    feeder.write(
        "docs/specs/BBB-1.card.yaml",
        r#"{"cards":{"BBB-1":{"write_set":["src/one.rs"]}}}"#,
    );
    // The related ready item is new, so only a roster of started items may leave it out.
    feeder.write(
        "ready.json",
        r#"{"items":[{"key":"plangraph:BBB-1","state":"open","priority":5}]}"#,
    );
    let card = r#"{"item_keys":["plangraph:AAA-1"],"batch_reason":"no-related-ready-item","only_started_items":true}"#;
    let admit = || {
        let mut child = feeder
            .command()
            .args(["batch", "admit"])
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(card.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    };
    let refused = admit();
    assert!(!refused.status.success(), "{refused:?}");
    let said = String::from_utf8_lossy(&refused.stderr);
    assert!(said.contains("batch_size: 1 items"), "{said}");
    // With work on record for the member, the same card passes.
    feeder.write(
        "show-plangraph:AAA-1",
        r#"{"state":"claimed","evidence":[],"work_exists":{"commits":[],"lanes":["lane/aaa-1"]}}"#,
    );
    let admitted = admit();
    assert!(admitted.status.success(), "{admitted:?}");
}
