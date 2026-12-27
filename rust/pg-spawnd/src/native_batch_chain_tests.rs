//! Exercise the native batch's real review dispatch, saved attempts and queue reader.
use super::{tests::*, *};
use pg_spawnd::step_runner::ReviewAttempt;
use pg_worker_core::{executable_test_support::write_private_executable, run::chain_record};
use std::{
    collections::{BTreeSet, HashMap},
    fs,
};

const FIXTURE: &str = "PG_BATCH_CHAIN_FIXTURE";
const ORIGIN: &str = "ssh://example.invalid/demo/repo.git";

/// A newly written head reaches one review and the queue counts its owner receipt.
#[test]
fn native_batch_checked_head_reaches_review_and_queue() {
    isolated(
        "native_batch_checked_head_reaches_review_and_queue",
        "accept",
        |actions| {
            let (head, _, stamp) = first_head(actions);
            let accepted = decided(actions.review_attempt(&head, &stamp).unwrap());
            assert!(matches!(accepted.verdict, Verdict::Accept));
            check_queue(actions, &head, 1);
        },
    );
}

/// A fix after a rejected head gets a new receipt covering the full admitted range.
#[test]
fn native_batch_reviews_the_checked_fix_after_rejection() {
    isolated(
        "native_batch_reviews_the_checked_fix_after_rejection",
        "fix",
        |actions| {
            let (head, session, stamp) = first_head(actions);
            let rejected = decided(actions.review_attempt(&head, &stamp).unwrap());
            assert!(matches!(rejected.verdict, Verdict::RequestChanges));
            let fixed = actions.fix(&head, &session, &rejected.review).unwrap().head;
            let stamp = actions.fast_checks(&fixed).unwrap().stamp;
            let accepted = decided(actions.review_attempt(&fixed, &stamp).unwrap());
            assert!(matches!(accepted.verdict, Verdict::Accept));
            check_queue(actions, &fixed, 2);
        },
    );
}

/// The admitted pin cannot replace pair dispatch or let a one-seat result become a vote.
#[test]
fn native_batch_pair_cannot_be_satisfied_by_the_pinned_leg() {
    isolated(
        "native_batch_pair_cannot_be_satisfied_by_the_pinned_leg",
        "pair",
        |actions| {
            actions.record["batch_review_pair"] = json!(true);
            actions.host.review_override =
                Some(("fixture-leg".into(), "fixture review pin".into()));
            let (head, _, stamp) = first_head(actions);
            let result = actions.review_attempt(&head, &stamp);
            assert!(
                matches!(result, Err(ref reason) if reason == "review returned 1 decisions for 2 seats")
            );
            assert!(
                chain_record::review_vote(&actions.host.state, &actions.record)
                    .unwrap()
                    .is_none()
            );
        },
    );
}

/// Open the first native writer turn and run the batch's exact-head checks.
fn first_head(actions: &mut Actions) -> (String, String, String) {
    actions.claim(&ITEMS.map(str::to_owned)).unwrap();
    let dir = actions.host.cwd.to_string_lossy().into_owned();
    let written = actions.write(&dir, "fixture").unwrap();
    let checks = actions.fast_checks(&written.head).unwrap();
    (written.head, written.session, checks.stamp)
}

/// Require a verdict, including the status supplied by a deferred review on failure.
fn decided(review: ReviewAttempt) -> Review {
    match review {
        ReviewAttempt::Decided(result) => result,
        ReviewAttempt::Waiting(reason) => panic!("review waited: {reason}"),
    }
}

/// Read the same vote through the production queue's record and head filters.
fn check_queue(actions: &Actions, head: &str, attempt: u64) {
    let state = &actions.host.state;
    let receipt = chain_record::review_vote_evidence(state, &actions.record)
        .unwrap()
        .unwrap();
    assert_eq!(receipt.common.attempt, attempt);
    let [seat] = receipt.detail.vote.seats.as_slice() else {
        panic!("expected one seat")
    };
    assert_eq!(
        (&seat.from, seat.through.as_str()),
        (&actions.services.base, head)
    );
    assert_eq!(
        receipt.detail.witnesses[&seat.run_id],
        chain_record::Witness::Witnessed
    );
    let records = plangraph_cli::land_queue::read_review_records(state, "demo/repo").unwrap();
    let votes = records
        .for_head(
            head,
            &BTreeSet::new(),
            &BTreeSet::from(["openai".into()]),
            &HashMap::new(),
        )
        .unwrap();
    assert!(votes.counting);
    assert!(!votes.high);
}

/// Isolate the repository registry, local Git transport, and model commands from other tests.
fn isolated(name: &str, case: &str, check: impl FnOnce(&mut Actions)) {
    if let Some(root) = std::env::var_os(FIXTURE).map(PathBuf::from) {
        let _stand_ins =
            crate::native_writer_host::test_seam::install(Some(node("turn_stand_in")), None);
        let run = root.join("runs/run-fixture");
        let repo = root.join("repo");
        let tools = root.join("tools");
        let brief = root.join("brief.md");
        let base = git(&repo, &["rev-parse", "HEAD"]);
        let args = args(&run, &repo, &brief, &tools.join("provider"), &base);
        fs::create_dir_all(run.join("cargo")).unwrap();
        let record = json!({"run_id":"run-fixture","run_kind":"native-codex","host":"fixture",
            "status":"running","role":"implement","base_admitted":true,"base_sha":base,
            "repo":repo,"cwd":repo,"review_dir":run.join("reviews"),"base_ref":"refs/heads/main",
            "tool_path":format!("{}:/usr/bin:/bin", tools.display()),
            "cargo_build":pg_worker_core::cargo_build_target::Placement::legacy(run.join("cargo"))});
        fs::write(run.join("record.json"), record.to_string()).unwrap();
        let mut host = host(&root, &run, &repo, &tools);
        host.python_src = Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."));
        host.review_cli = vec![tools.join("reviewer").to_str().unwrap().into()];
        check(&mut Actions::new(
            host,
            record,
            services(&root, &run, &tools, &base),
            &args,
            "lane/fixture".into(),
        ));
        return;
    }
    let (root, _, tools) = fixture();
    let root = root.path();
    let repo = root.join("repo");
    git(&repo, &["remote", "set-url", "origin", ORIGIN]);
    let config = root.join("config");
    let registry = pg_worker_core::git_test_support::host_registry(&config, &repo, root);
    let mut hosts: Value = serde_json::from_slice(&fs::read(&registry).unwrap()).unwrap();
    hosts["hosts"][0]["repos"]["plangraph"]["remote"] = json!(ORIGIN);
    fs::write(registry, hosts.to_string()).unwrap();
    fs::write(root.join("brief.md"), "fixture prompt\n").unwrap();
    write_private_executable(
        tools.join("git-ssh"),
        "#!/bin/sh\nexec git-upload-pack \"$PG_BATCH_CHAIN_FIXTURE/origin.git\"\n",
    );
    write_private_executable(
        tools.join("reviewer"),
        r#"#!/bin/sh
case "$3" in
    route) printf '%s\n' '{"legs":["fixture-leg"]}'; exit 0;;
    spawn) export PG_BATCH_REVIEW_CARD="$5";;
    *) exit 90;;
esac
for arg in "$@"; do
    case "$arg" in
        --seats) export PG_BATCH_REVIEW_SEATS=1;;
        --leg) export PG_BATCH_REVIEW_LEG=1;;
    esac
done
exec "$PG_BATCH_REVIEW_TEST" --exact "$PG_BATCH_REVIEW_NODE" --nocapture
"#,
    );
    let current = std::env::current_exe().unwrap();
    let module = module_path!().split_once("::").unwrap().1;
    let output = Command::new(&current)
        .env(FIXTURE, root)
        .env("XDG_CONFIG_HOME", config)
        .env("GIT_SSH_COMMAND", tools.join("git-ssh"))
        .env("GIT_SSH_VARIANT", "simple")
        .env("PG_BATCH_REVIEW_CASE", case)
        .env("PG_BATCH_REVIEW_TEST", &current)
        .env(
            "PG_BATCH_REVIEW_NODE",
            format!("{module}::reviewer_program"),
        )
        .args(["--exact", &format!("{module}::{name}"), "--nocapture"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed; 0 failed"),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The offline model returns its verdict after the real native-basis admission accepts the card.
#[test]
fn reviewer_program() {
    let Ok(card) = std::env::var("PG_BATCH_REVIEW_CARD") else {
        return;
    };
    let card: Value = serde_json::from_str(&card).unwrap();
    let root = PathBuf::from(std::env::var_os(FIXTURE).unwrap());
    let writer_record = root.join("runs/run-fixture/record.json");
    let writer = commands::read_record(&writer_record).unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src");
    let output = crate::test_python::command()
        .env("PYTHONPATH", source)
        .args([
            "-c",
            r#"
import json, sys
from pathlib import Path
from types import SimpleNamespace
from plangraph.spawner.base_fresh import _native_review_base
writer = json.loads(Path(sys.argv[1]).read_text())
card = json.loads(sys.argv[2])
proof = _native_review_base(SimpleNamespace(result=lambda run: writer), {'role': 'review'}, card)
assert proof and proof['diff_base'] == proof['base'], proof
"#,
            writer_record.to_str().unwrap(),
            &card.to_string(),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let case = std::env::var("PG_BATCH_REVIEW_CASE").unwrap();
    assert_eq!(
        std::env::var_os("PG_BATCH_REVIEW_SEATS").is_some(),
        case == "pair"
    );
    assert!(std::env::var_os("PG_BATCH_REVIEW_LEG").is_none());
    assert_eq!(card["required_review_pair"], case == "pair");
    let rejected = case == "fix" && writer["review"].is_null();
    let head = card["diff_ref"]["head"].as_str().unwrap();
    let text = if rejected {
        "FINDING: HIGH fixture.txt:1 - fix the fixture turn - ENTRY POINT fixture.txt:1\nVERDICT: REQUEST_CHANGES"
    } else {
        "FILES READ: fixture.txt:1\nVERDICT: ACCEPT"
    };
    let id = if rejected {
        "run-rejected"
    } else {
        "run-accepted"
    };
    let record = json!({"run_id":id,"role":"review","status":"completed","exit_code":0,
        "head_sha":head,"host":"fixture","native_writer_run":"run-fixture","item_keys":ITEMS,
        "chosen_leg":{"id":"fixture-leg","tool_mode":"tools"},
        "served_model":"claude-sonnet-5-6","served_family":"anthropic","witness_kind":"native_harness",
        "attempts":[{"status":"completed","served_model":"claude-sonnet-5-6","served_family":"anthropic",
                     "witness_kind":"native_harness","finish_reason":"stop"}],
        "rendered_review_answer":format!("HEAD: {head}\n{text}\n")});
    let folder = root.join("runs").join(id);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("record.json"), record.to_string()).unwrap();
    println!("{record}");
    std::io::Write::flush(&mut std::io::stdout()).unwrap();
    std::process::exit(0);
}
