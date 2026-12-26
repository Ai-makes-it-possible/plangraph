//! One decision on one set of readings: what holds the start before the claims, the age of the
//! readings, a spawner call without an answer, and the two logins.

use super::feeder_safety_support::{Feeder, STATE};
use super::live::{assert_stays_dry, live_computer, scheduled, starts, ON, POLICY, SETTING};
use super::live_findings::{attempt, with_policy};
use super::live_guard::assert_stopped;
use serde_json::json;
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

/// Nothing was claimed and no spawner ran.
fn assert_untouched(feeder: &Feeder) {
    for file in ["claims", "releases", "spawns"] {
        assert!(!feeder.at(file).exists(), "{file}");
    }
}

/// Without a recent success one writer runs, a hand writer included, a parked one too.
#[test]
fn a_computer_without_a_recent_success_admits_no_second_writer() {
    let parked = r#"{"runs":[{"run_id":"run-hand","role":"implement","status":"running","host":"fixture-writer","writer_place_released":true}]}"#;
    for before in [(SESSIONS, SESSION), ("runs.json", parked)] {
        let feeder = two_places("");
        fs::create_dir_all(feeder.at(SESSIONS).parent().unwrap()).unwrap();
        feeder.write(before.0, before.1);
        let (_, row) = scheduled(&feeder);
        assert_eq!(row["reason"], "canary_in_progress", "{row}");
        assert_untouched(&feeder);
    }
}

/// A writer without host and item is a writer of this computer, as the strict reader says it: the
/// run listing leaves its host empty and so would not count it.
#[test]
fn a_writer_without_host_and_item_takes_a_place_of_this_computer() {
    let feeder = with_policy("");
    // A recent success, so that only the cap holds the second writer.
    feeder.write("attempts.json", attempt(0));
    feeder.write(
        "runs.json",
        r#"{"runs":[{"run_id":"run-anon","role":"implement","status":"running"}]}"#,
    );
    let (_, row) = scheduled(&feeder);
    assert_eq!(row["reason"], "max_writers", "{row}");
    assert_untouched(&feeder);
}

/// History or a token total that cannot be read is a fault with its finding, not a quiet tick.
#[test]
fn attempts_that_say_too_little_are_a_fault() {
    let partial = attempt(5).replace(r#""tokens_out":0"#, r#""tokens_out":null"#);
    for (lines, history, reason) in [
        ("", "torn".to_owned(), "attempts_unavailable"),
        (
            "token_budget_per_hour = 1000000\n",
            partial,
            "token_total_unknown: an ended attempt reports no token count",
        ),
    ] {
        let feeder = with_policy(lines);
        feeder.write("attempts.json", history);
        let (exit, row) = scheduled(&feeder);
        let said = row["reason"].as_str().unwrap();
        assert!(said.starts_with(reason), "{row}");
        assert_eq!(exit, 2, "{row}");
        assert_eq!(row["finding"], "no_progress", "{row}");
        assert_untouched(&feeder);
    }
}

/// A failure that ends while the tick still reads is inside the window: the window ends at the
/// read of the attempts.
#[test]
fn a_failure_that_ends_during_the_earlier_reads_counts() {
    let feeder = with_policy("");
    let ended = (chrono::Utc::now() + chrono::Duration::seconds(4)).to_rfc3339();
    let rows: Vec<_> = (0..4)
        .map(|n| {
            json!({"role":"implement","host":"fixture-writer","item":"plangraph:ZZZ-1",
                "exit_class":"timeout","attempt_id":format!("run-{n}"),"started_at":ended,
                "ended_at":ended,"tokens_in":0,"tokens_out":0})
        })
        .collect();
    feeder.write("attempts.json", json!(rows).to_string());
    // The login is asked between the start of the decision and the history.
    feeder.write("delay-whoami", "6");
    let (_, row) = scheduled(&feeder);
    assert_eq!(row["reason"], "barren_rate:4/4", "{row}");
    assert_untouched(&feeder);
}

/// Readings older than a minute start nothing, and the claims and the start go back. The tick's
/// own windows are still open then, so only the age holds it.
#[test]
fn readings_older_than_a_minute_start_nothing() {
    let feeder = with_policy("tick_budget_seconds = 75\n");
    feeder.write("delay-ready", "48");
    feeder.write("delay-claim", "7");
    let (_, row) = scheduled(&feeder);
    assert_stopped(&feeder, &row, "facts_too_old");
    assert!(starts(&feeder).iter().any(|row| row["event"] != "start"));
}

/// One tick starts one batch; the next one is the next tick's.
#[test]
fn a_tick_starts_one_batch() {
    let feeder = two_places("batch_max_items = 1\n");
    feeder.write("attempts.json", attempt(0));
    // Two families, so two batches.
    feeder.write("claim-bbb", "");
    feeder.write(
        "ready.json",
        r#"{"items":[{"key":"plangraph:AAA-1","state":"open","priority":20},{"key":"plangraph:BBB-1","state":"open","priority":10}]}"#,
    );
    let (exit, row) = scheduled(&feeder);
    assert_eq!(exit, 0, "{row}");
    assert_eq!(row["slots"], 1, "{row}");
    assert_eq!(row["stopped"], "one_start_per_tick", "{row}");
    assert_eq!(feeder.rows("claims").len(), 1);
    assert_eq!(fs::read_to_string(feeder.at("spawns")).unwrap(), "spawn\n");
}

/// The snapshot after a spawner call without an answer: both items claimed until `lease`.
fn claimed_until(feeder: &Feeder, lease: chrono::DateTime<chrono::Utc>) {
    let item = |n: u8| {
        json!({"key":format!("plangraph:AAA-{n}"),"state":"claimed","epoch":11 * u64::from(n),
            "priority":10,"lease_until":lease.to_rfc3339()})
    };
    feeder.write(
        "snapshot.json",
        json!({"items":[item(1), item(2)]}).to_string(),
    );
}

/// A live computer whose spawner call was killed: nothing says whether a writer started.
fn killed_spawner() -> Feeder {
    let feeder = with_policy("");
    feeder.write("on-spawn", "kill -9 $$\n");
    let (_, row) = scheduled(&feeder);
    assert_eq!(row["error"], true, "{row}");
    assert!(
        feeder.at("held-11").exists() && feeder.at("held-22").exists(),
        "{row}"
    );
    assert!(!feeder.at("releases").exists(), "{row}");
    let writes = fs::read_to_string(feeder.at("backoff-writes")).unwrap();
    assert!(!writes.contains(r#""op":"settle""#), "{writes}");
    fs::remove_file(feeder.at("on-spawn")).unwrap();
    feeder
}

/// The writer of a killed call shows up in the run records later: the next tick keeps its claims
/// and starts no second one, after the claim lease too.
#[test]
fn a_killed_spawner_call_whose_run_appears_later_gives_one_writer() {
    let feeder = killed_spawner();
    let status = starts(&feeder)[0]["status_path"].clone();
    let run = json!({"run_id":"run-late","role":"implement","status":"running",
        "host":"fixture-writer","item_key":"plangraph:AAA-1",
        "item_keys":["plangraph:AAA-1","plangraph:AAA-2"],"writer_status_path":status});
    feeder.write("runs.json", json!({"runs":[run]}).to_string());
    feeder.write("attempts.json", attempt(0));
    claimed_until(&feeder, chrono::Utc::now() - chrono::Duration::hours(1));
    let (_, row) = scheduled(&feeder);
    assert_eq!(row["reason"], "max_writers", "{row}");
    assert!(!feeder.at("releases").exists(), "{row}");
    assert_eq!(fs::read_to_string(feeder.at("spawns")).unwrap(), "spawn\n");
}

/// Without any run record the start stays reserved while the claims hold, and is given back when
/// their lease has ended.
#[test]
fn a_killed_spawner_call_without_a_run_is_given_back_after_the_lease() {
    let settled = |feeder: &Feeder| {
        let writes = fs::read_to_string(feeder.at("backoff-writes")).unwrap();
        writes.contains(r#""outcome":"capacity""#)
    };
    let feeder = killed_spawner();
    // No new start in the ticks that settle the first one.
    feeder.write("ready.json", r#"{"items":[]}"#);
    claimed_until(&feeder, chrono::Utc::now() + chrono::Duration::hours(1));
    let (_, row) = scheduled(&feeder);
    assert!(
        !feeder.at("releases").exists() && !settled(&feeder),
        "{row}"
    );
    claimed_until(&feeder, chrono::Utc::now() - chrono::Duration::seconds(1));
    let (_, row) = scheduled(&feeder);
    assert_eq!(feeder.rows("releases").len(), 2, "{row}");
    assert!(settled(&feeder), "{row}");
    assert!(!feeder.at("held-11").exists() && !feeder.at("held-22").exists());
}

/// Claims and reservations need the login of the live mode: without one, the tick runs dry.
#[test]
fn a_computer_without_the_claiming_login_stays_dry() {
    let feeder = live_computer();
    feeder.write(SETTING, ON);
    let output = feeder
        .command()
        .args(["feed", "--once", "--house-rules", "rules.md"])
        .args(["--record-shadow", "--live-facts"])
        .env_remove("PG_FEEDER_TOKEN_FILE")
        .output()
        .unwrap();
    let row = super::feeder_safety_support::tick_row(&output);
    assert_eq!(row["dry_run"], true, "{row}");
    assert_eq!(row["live"]["held_by"], "live_login_missing", "{row}");
    assert_untouched(&feeder);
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
    // A failed check and a row of an earlier claim are no work of this one. Both Keeper answers
    // give the same rows.
    let answers = |epoch: u64, verified: bool, shown_epoch: u64| {
        let row = json!({"kind":"commit","epoch":epoch,"verified":verified});
        let item = json!({"key":"plangraph:AAA-1","state":"claimed","epoch":11,"evidence":[row]});
        feeder.write("snapshot.json", json!({"items":[item]}).to_string());
        let shown = json!({"state":"claimed","epoch":shown_epoch,"evidence":[row],
            "work_exists":{"commits":[],"lanes":[]}});
        feeder.write("show-plangraph:AAA-1", shown.to_string());
        admit()
    };
    let proven = |epoch, verified| answers(epoch, verified, 11);
    for (epoch, verified) in [(11, false), (10, true)] {
        let refused = proven(epoch, verified);
        assert!(!refused.status.success(), "{epoch} {verified}: {refused:?}");
    }
    let admitted = proven(11, true);
    assert!(admitted.status.success(), "{admitted:?}");
    // A claim taken between the two answers leaves no evidence of the one before it.
    let reclaimed = answers(11, true, 12);
    assert!(!reclaimed.status.success(), "{reclaimed:?}");
    let said = String::from_utf8_lossy(&reclaimed.stderr);
    assert!(said.contains("changed while it was read"), "{said}");
    fs::remove_file(feeder.at("snapshot.json")).unwrap();
    // With work on record for the member, the same card passes.
    feeder.write(
        "show-plangraph:AAA-1",
        r#"{"state":"open","epoch":11,"evidence":[],"work_exists":{"commits":[],"lanes":["lane/aaa-1"]}}"#,
    );
    let admitted = admit();
    assert!(admitted.status.success(), "{admitted:?}");
}

/// One ready item whose only work on record is its branch, and what `show` says of it.
const ON_A_BRANCH: &str = r#"{"items":[{"key":"plangraph:AAA-1","state":"open","priority":20,"context":{"work_exists":{"lanes":["lane/aaa-1"]}}}]}"#;
fn shown(epoch: u64, lanes: &str) -> String {
    format!(
        r#"{{"state":"claimed","epoch":{epoch},"evidence":[],"work_exists":{{"commits":[],"lanes":[{lanes}]}}}}"#
    )
}

/// Above the bound of open pull requests an item with work on record still starts.
#[test]
fn started_work_stays_allowed_above_the_bound_of_open_pull_requests() {
    let feeder = with_policy("open_pr_bound = 1\n");
    feeder.script("gh", "printf '[0,0]'");
    feeder.write("ready.json", ON_A_BRANCH);
    feeder.write("show-plangraph:AAA-1", shown(11, r#""lane/aaa-1""#));
    let (exit, row) = scheduled(&feeder);
    assert_eq!(exit, 0, "{row}");
    assert_eq!(row["decision"], "spawned", "{row}");
}

/// A dry or readback tick names a publisher that cannot run in the command it sends to another
/// computer too; a live tick sends the command as it is.
#[test]
fn a_tick_that_starts_nothing_sends_no_reconcile_to_other_computers() {
    let named = "PLANGRAPH_LIFECYCLE_PUBLISHER=/dev/null/read-only PYTHONDONTWRITEBYTECODE=1";
    let posix = "test -d src || exit 44; python3 -m plangraph.spawner.remote_ps";
    let guest = "wsl.exe --distribution Fixture --exec pg-spawnd steps";
    let run = |feeder: &Feeder, command: &str, mode: &str| {
        feeder.write("remote-query", command);
        let output = feeder
            .command()
            .args(["feed", "--once", "--house-rules", "rules.md"])
            .args(["--live-facts", mode])
            .env(
                "FIXTURE_RECEIPT",
                r#"{"run_id":"run-live","status":"running"}"#,
            )
            .output()
            .unwrap();
        assert!(!output.stdout.is_empty(), "{output:?}");
        let sent = fs::read_to_string(feeder.at("ssh-sent")).unwrap();
        fs::remove_file(feeder.at("ssh-sent")).unwrap();
        sent.lines().next().unwrap().to_owned()
    };
    let feeder = live_computer();
    feeder.script(
        "ssh",
        "for last do :; done\nprintf '%s\\n' \"$last\" >> \"$HOME/ssh-sent\"",
    );
    for mode in ["--dry-run", "--readback"] {
        assert_eq!(
            run(&feeder, posix, mode),
            format!("export {named}; {posix}")
        );
        assert_eq!(
            run(&feeder, guest, mode),
            format!("wsl.exe --distribution Fixture --exec /usr/bin/env {named} pg-spawnd steps")
        );
    }
    feeder.write(SETTING, ON);
    assert_eq!(run(&feeder, posix, "--record-shadow"), posix);
}
