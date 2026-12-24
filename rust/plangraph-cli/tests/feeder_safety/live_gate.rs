//! The last gate before the spawner process reads every source again: what changes or cannot be
//! read after the claims still stops the start.

use super::feeder_safety_support::{tick_row, Feeder, MARKER, STATE};
use super::grant::{self, git, row};
use super::live::{assert_stays_dry, live_computer, scheduled, starts, ON, POLICY, SETTING};
use super::live_findings::{attempt, put, with_policy};
use super::live_guard::assert_stopped;
use serde_json::json;
use std::fs;

const HOSTS: &str = ".config/plangraph/hosts.json";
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

/// What changes while the gate lists the writers, or counts the open pull requests, is read after.
#[test]
fn what_changes_while_the_gate_reads_is_seen() {
    let inventory = "/bin/cp \"$HOME/later.sh\" \"$HOME/on-inventory\"\n";

    // The grant row is withdrawn during the writer inventory, then during the pull request count.
    for (lines, during, later) in [
        ("", inventory, "later.sh"),
        (
            "open_pr_bound = 1\n",
            ": > \"$HOME/dispatched\"\n",
            "on-pulls",
        ),
    ] {
        let feeder = with_policy(lines);
        feeder.script(
            "gh",
            "if [ -f \"$HOME/dispatched\" ]; then . \"$HOME/on-pulls\"; fi\nprintf '[]'",
        );
        let origin = feeder.at("log-origin.git");
        let granting = git(&origin, &["rev-parse", "main"]);
        grant::publish(&feeder, &row("D-7711", "Withdrawn."));
        let withdrawn = git(&origin, &["rev-parse", "main"]);
        git(&origin, &["update-ref", "refs/heads/main", &granting]);
        feeder.write(
            later,
            format!("printf '%s\\n' {withdrawn} > \"$HOME/log-origin.git/refs/heads/main\"\n"),
        );
        feeder.write("on-dispatch", during);
        let (_, row) = scheduled(&feeder);
        assert_stopped(&feeder, &row, "decision_withdrawn");
    }

    // An attempt ends during the writer inventory and passes the hour's budget.
    let feeder = with_policy("token_budget_per_hour = 1000000\n");
    feeder.write("attempts.json", attempt(0));
    feeder.write("later.json", attempt(2_000_000));
    feeder.write(
        "later.sh",
        "/bin/cp \"$HOME/later.json\" \"$HOME/attempts.json\"\n",
    );
    feeder.write("on-dispatch", inventory);
    let (_, row) = scheduled(&feeder);
    assert_stopped(&feeder, &row, "token_budget:2000000/1000000");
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
        ("", "torn".to_owned(), "attempts_unavailable"),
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
        r#"{"items":[{"key":"plangraph:AAA-1","state":"claimed","epoch":11,"priority":20},{"key":"plangraph:BBB-1","state":"claimed","epoch":33,"priority":10}]}"#,
    );
    feeder.write(
        "ready-after-claim-11",
        r#"{"items":[{"key":"plangraph:BBB-1","state":"open","priority":10}]}"#,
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

/// Attempts of the last minute, as `(host, item, exit class, output tokens)`.
fn attempts(rows: &[(&str, &str, &str, Option<u64>)]) -> String {
    let ended = chrono::Utc::now().to_rfc3339();
    let rows: Vec<_> = rows
        .iter()
        .enumerate()
        .map(|(n, (host, item, class, tokens))| {
            json!({"role":"implement","host":host,"item":item,"exit_class":class,
                "attempt_id":format!("run-{n}"),"started_at":ended,"ended_at":ended,
                "tokens_in":0,"tokens_out":tokens})
        })
        .collect();
    json!(rows).to_string()
}

/// Copy `name` of the home over `target` while the Keeper answers the dispatch.
fn swap(name: &str, target: &str) -> String {
    format!("/bin/cp \"$HOME/{name}\" \"$HOME/{target}\"\n")
}

/// Each source changes between the tick's decision and the second one right before the spawn:
/// the claim is given back and nothing starts, so no rule is the first decision's alone.
#[test]
fn every_source_that_changes_during_the_dispatch_holds_the_start() {
    let later = |name: &str, body: &str| {
        let body = body.to_owned();
        let name = name.to_owned();
        move |feeder: &Feeder| feeder.write(&name, &body)
    };
    let changed_policy = |from: &'static str, to: &'static str| {
        move |feeder: &Feeder| {
            let policy = fs::read_to_string(feeder.at(POLICY)).unwrap();
            assert!(policy.contains(from), "{from}");
            feeder.write("later.toml", policy.replacen(from, to, 1));
        }
    };
    let policy = swap("later.toml", POLICY);
    let history = swap("later.json", "attempts.json");
    let fail = ("fixture-writer", "plangraph:ZZZ-1", "timeout", Some(0));
    let away = ("fixture-other", "plangraph:AAA-9", "timeout", Some(0));
    let start = json!({"at":chrono::Utc::now().timestamp(),"event":"start","status_path":"/other"});
    let unnamed = r#"{"runs":[{"role":"implement","status":"running","host":"fixture-writer"}]}"#;
    let other_family = r#"{"name":"writer","session_name":"hand","host":"fixture-writer","pid":1,"card":"plangraph:AAA-3"}"#;
    let prerequisite = json!({"items":[
        {"key":"plangraph:AAA-1","state":"claimed","epoch":11,"priority":20,"depends_on":["plangraph:ZZZ-1"]},
        {"key":"plangraph:AAA-2","state":"claimed","epoch":22,"priority":10},
        {"key":"plangraph:ZZZ-1","state":"open","owner":"fixture-owner"}]})
    .to_string();
    let registry = |name: &str| json!({"self":name,"hosts":[{"id":"fixture-writer"}]}).to_string();
    let scoped = r#"{"name":"fixture","role":"worker","projects":["plangraph"]}"#;

    type Setup<'a> = Box<dyn Fn(&Feeder) + 'a>;
    let cases: Vec<(&str, Setup<'_>, String, &str)> = vec![
        (
            "",
            Box::new(|_| ()),
            format!(": > \"$HOME/{MARKER}\"\n"),
            "kill_switch",
        ),
        (
            "",
            Box::new(later("later.toml", &ON.replace("true", "false"))),
            swap("later.toml", SETTING),
            "setting_off",
        ),
        (
            "",
            Box::new(changed_policy("\"fixture-writer\"", "\"other\"")),
            policy.clone(),
            "not_the_live_host:other",
        ),
        (
            "",
            Box::new(changed_policy("ram_per_run_bytes = 1", "ram_per_run_bytes = 900000000000000")),
            policy.clone(),
            "no_writer_place: memory",
        ),
        (
            "",
            Box::new(|_| ()),
            "/bin/rm \"$HOME/docs/specs/AAA-1.md\"\n".to_owned(),
            "no_spec",
        ),
        (
            "",
            Box::new(|_| ()),
            put(SESSIONS, SESSION),
            "max_writers",
        ),
        (
            "",
            Box::new(|_| ()),
            put(SESSIONS, r#"{"name":"writer","session_name":"hand","pid":1}"#),
            "writers_unreadable",
        ),
        (
            "",
            Box::new(later("later.json", unnamed)),
            swap("later.json", "runs.json"),
            "writers_unreadable",
        ),
        (
            "",
            Box::new(later("later.json", &attempts(&[fail; 4]))),
            history.clone(),
            "barren_rate:4/4",
        ),
        (
            "",
            Box::new(later("later.json", &attempts(&[away; 3]))),
            history.clone(),
            "barren_family:",
        ),
        (
            "token_budget_per_hour = 1000\n",
            Box::new(later(
                "later.json",
                &attempts(&[("fixture-writer", "plangraph:ZZZ-1", "ok", Some(1000))]),
            )),
            history.clone(),
            "token_budget:1000/1000",
        ),
        (
            "token_budget_per_hour = 1000\n",
            Box::new(later(
                "later.json",
                &attempts(&[("fixture-writer", "plangraph:ZZZ-1", "ok", None)]),
            )),
            history.clone(),
            "token_total_unknown: ",
        ),
        (
            "token_budget_per_hour = 1000\n",
            Box::new(later("later.json", scoped)),
            swap("later.json", "whoami.json"),
            "token_total_unknown: ",
        ),
        (
            "",
            Box::new(later("later.json", scoped)),
            swap("later.json", "whoami.json"),
            "attempt_history_unknown: ",
        ),
        (
            "",
            Box::new(|feeder: &Feeder| {
                let origin = feeder.at("log-origin.git");
                let granting = git(&origin, &["rev-parse", "main"]);
                grant::publish(feeder, &row("D-7711", "Withdrawn."));
                let withdrawn = git(&origin, &["rev-parse", "main"]);
                git(&origin, &["update-ref", "refs/heads/main", &granting]);
                feeder.write(
                    "later.sh",
                    format!("printf '%s\\n' {withdrawn} > \"$HOME/log-origin.git/refs/heads/main\"\n"),
                );
            }),
            ". \"$HOME/later.sh\"\n".to_owned(),
            "decision_withdrawn",
        ),
        (
            "",
            Box::new(|feeder: &Feeder| {
                feeder.write(HOSTS, registry("fixture-writer"));
                feeder.write("later.json", registry("fixture-other"));
            }),
            swap("later.json", HOSTS),
            "not_the_live_host:fixture-writer",
        ),
        (
            "",
            // Two places and a recent success: only the hand writer's scope is in the way.
            Box::new(|feeder: &Feeder| {
                let policy = fs::read_to_string(feeder.at(POLICY)).unwrap();
                feeder.write(
                    POLICY,
                    policy.replace("fixture-writer = 1", "fixture-writer = 2"),
                );
                feeder.write("attempts.json", attempt(0));
            }),
            put(SESSIONS, other_family),
            "batch_changed",
        ),
        (
            "",
            Box::new(changed_policy("ram_per_run_bytes", "batch_max_items = 1\nram_per_run_bytes")),
            policy.clone(),
            "batch_changed",
        ),
        (
            "",
            Box::new(changed_policy("ram_per_run_bytes", "quota_floor_percent = 20\nram_per_run_bytes")),
            policy.clone(),
            "limits_changed",
        ),
        (
            "open_pr_bound = 1\n",
            Box::new(|feeder: &Feeder| {
                feeder.write("pulls", "[0,0]");
                feeder.write("ready.json", ON_A_BRANCH);
                feeder.write("show-plangraph:AAA-1", shown(11, r#""lane/aaa-1""#));
                feeder.write("later.json", shown(11, ""));
            }),
            swap("later.json", "show-plangraph:AAA-1"),
            "only_started_items: 2 pull requests open, bound 1",
        ),
        (
            "",
            Box::new(later("later.json", &shown(12, ""))),
            swap("later.json", "show-plangraph:AAA-1"),
            "plangraph:AAA-1 changed while it was read",
        ),
        (
            "",
            Box::new(later("later.json", &prerequisite)),
            swap("later.json", "snapshot.json"),
            "dependency_open",
        ),
        (
            "",
            Box::new(later("later.json", "torn")),
            swap("later.json", "ready.json"),
            "keeper response invalid JSON",
        ),
        (
            "",
            Box::new(later("later.json", "torn")),
            swap("later.json", "show-plangraph:AAA-1"),
            "keeper response invalid JSON",
        ),
        (
            "",
            Box::new(later("later.json", "torn")),
            history.clone(),
            "attempts_unavailable",
        ),
        (
            "",
            Box::new(|_| ()),
            ": > \"$HOME/backoff-down\"\n".to_owned(),
            "feeder_backoff_unavailable: ",
        ),
        (
            "",
            Box::new(later(
                "later.json",
                r#"{"name":"fixture","role":"spawner","projects":[]}"#,
            )),
            swap("later.json", "whoami.json"),
            "keeper_principal:fixture:spawner",
        ),
        (
            "",
            Box::new(later("later.json", "1")),
            swap("later.json", "quota-left"),
            "provider_quota",
        ),
        (
            "open_pr_bound = 1\n",
            Box::new(later("later.json", "[0,0]")),
            swap("later.json", "pulls"),
            "only_started_items: 2 pull requests open, bound 1",
        ),
        (
            "landing_backlog_max = 5\n",
            // What the count needs: the checkout's origin and the run records.
            Box::new(|feeder: &Feeder| {
                fs::create_dir_all(feeder.at(".local/state/plangraph/runs")).unwrap();
                let origin = "https://example.invalid/fixture/repo.git";
                git(&feeder.at("."), &["remote", "add", "origin", origin]);
            }),
            ": > \"$HOME/gh-down\"\n".to_owned(),
            "landing_backlog_unavailable: ",
        ),
        (
            "",
            Box::new(|_| ()),
            format!("printf '%s\\n' '{start}' '{start}' '{start}' '{start}' >> \"$HOME/{STATE}/starts.jsonl\"\n"),
            "starts_per_hour:4/4",
        ),
    ];
    let mut passed = Vec::new();
    for (lines, setup, during, reason) in cases {
        let feeder = with_policy(lines);
        feeder.script(
            "gh",
            "if [ -f \"$HOME/gh-down\" ]; then exit 1; fi\nif [ -f \"$HOME/pulls\" ]; then /bin/cat \"$HOME/pulls\"; else printf '[]'; fi",
        );
        setup(&feeder);
        feeder.write("on-dispatch", during);
        let mut command = feeder.command();
        command
            .args(["feed", "--once", "--house-rules", "rules.md"])
            .args(["--record-shadow", "--live-facts"])
            .env(
                "FIXTURE_RECEIPT",
                r#"{"run_id":"run-live","status":"running"}"#,
            );
        // Without a name in the environment the registry says who this computer is.
        if feeder.at(HOSTS).exists() {
            command.env_remove("PLANGRAPH_HOST_NAME");
        }
        let row = tick_row(&command.output().unwrap());
        let held = row["reason"]
            .as_str()
            .is_some_and(|said| said.starts_with(reason));
        // The claim was taken and given back: the first decision was a start.
        let claimed = feeder.at("held-11").exists() || feeder.at("held-22").exists();
        let returned = feeder.at("releases").exists();
        if !held || claimed || !returned || feeder.at("spawns").exists() {
            passed.push(format!("{reason}: {}", row["reason"]));
        }
    }
    assert!(passed.is_empty(), "{passed:#?}");
}

/// One ready item whose only work on record is its branch, and what `show` says of it.
const ON_A_BRANCH: &str = r#"{"items":[{"key":"plangraph:AAA-1","state":"open","priority":20,"context":{"work_exists":{"lanes":["lane/aaa-1"]}}}]}"#;
fn shown(epoch: u64, lanes: &str) -> String {
    format!(
        r#"{{"state":"claimed","epoch":{epoch},"evidence":[],"work_exists":{{"commits":[],"lanes":[{lanes}]}}}}"#
    )
}

/// The second decision leaves out the start it judges: the reservation of this start in the
/// start budget does not hold the items it reserves.
#[test]
fn the_start_being_judged_does_not_stand_against_itself() {
    let feeder = with_policy("");
    let item = json!({"eligible":false,"reason":"feeder_attempt_unresolved"});
    let view = json!({"limits":{},"items":{"plangraph:AAA-1":item,"plangraph:AAA-2":item}});
    feeder.write("later.json", view.to_string());
    feeder.write("on-dispatch", swap("later.json", "backoff.json"));
    let (exit, row) = scheduled(&feeder);
    assert_eq!(exit, 0, "{row}");
    assert_eq!(row["decision"], "spawned", "{row}");
}

/// A spawner still running a minute after the second decision began is ended: nothing starts
/// after that bound, although the tick's own launch window is longer.
#[test]
fn nothing_starts_a_minute_after_the_second_decision_began() {
    let feeder = with_policy("");
    feeder.write("on-spawn", "/bin/sleep 65\n: > \"$HOME/started-late\"\n");
    let (_, row) = scheduled(&feeder);
    assert_eq!(row["error"], true, "{row}");
    assert!(feeder.at("spawns").exists(), "{row}");
    assert!(!feeder.at("started-late").exists(), "{row}");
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
