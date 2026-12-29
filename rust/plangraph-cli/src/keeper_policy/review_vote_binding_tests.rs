//! Exercise the production chain reader with independently damaged receipt facts.
use super::*;

const RUN: &str = "run-reader";
const WRITER: &str = "run-writer";
const HOST: &str = "fixture-reader";
const ITEM: &str = "demo:ONE";
const MODEL: &str = "gpt-6.2-sol";
const REPO: &str = "demo/repo";
const SOURCE: &str = "response-side-gateway-call-log";
const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const OTHER: &str = "cccccccccccccccccccccccccccccccccccccccc";

/// A full admitted vote and its review record, including optional duplicated facts.
fn evidence(state: &Path) -> (Value, Value, Value) {
    let binding = json!({"head_sha":HEAD,"base_sha":BASE,"diff_sha256":"c".repeat(64)});
    let answer = format!("FILES READ: src/lib.rs\nHEAD: {HEAD}\nTEST-GAMING: no\nVERDICT: ACCEPT");
    let review = json!({"run_id":RUN,"host":HOST,"role":"review","native_writer_run":WRITER,
        "item_key":ITEM,"item_keys":[ITEM],"head_sha":HEAD,"review_base":BASE,
        "repository":REPO,"checked_review_repository":REPO,"review_binding":binding,
        "request":{"verdict_binding":{"key":ITEM,"epoch":1,"round":1,"head":HEAD,"seat_run":RUN}},
        "chosen_leg":{"id":"fixture-leg"},"review_brief_sha256":"fixture-prompt",
        "completion":{"head_sha":HEAD,"review_binding":binding,"finish_reason":"stop",
            "run_id":RUN,"event_id":format!("{RUN}:completion"),"idempotency_key":format!("{RUN}:completed"),
            "item":ITEM,"leg":"fixture-leg","event":"DONE","status":"completed","rc":0},
        "status":"completed","exit_code":0,"verdict":"pass","test_gaming":false,
        "served_model":MODEL,"served_family":"openai","witness_kind":SOURCE,
        "attempts":[{"status":"completed","served_model":MODEL,"served_family":"openai",
            "leg":{"id":"fixture-leg"},"witness_kind":SOURCE,"exit_code":0,"finish_reason":"stop","stdout_tail":answer}],
        "stdout_tail":answer});
    let vote = json!({"schema":1,"batch_id":WRITER,"writer_run_id":WRITER,"repository":REPO,
        "items":[{"key":ITEM,"revision":"r1"}],"time":"2026-12-26T12:00:00Z","attempt":1,
        "state":"accepted","head":HEAD,"basis":{"head":HEAD,"base":BASE,"diff_base":BASE},"writer_families":["anthropic"],
        "seats":[{"computer":HOST,"run_id":RUN,"served_family":"openai","served_model":MODEL,
            "from":BASE,"through":HEAD,"verdict":"ACCEPT","high":0,"med":0,"low":0,"guarded_paths":""}],
        "waiting":[],"witnesses":{(RUN):"witnessed"}});
    let request = json!({"runs_dir":state.join("runs"),"runs":[RUN],"key":ITEM,"head":HEAD,
        "seat_only":true});
    (review, vote, request)
}

/// Store local files so the request follows the same ownership and chain lookup as Keeper.
fn save(runs: &Path, run: &str, file: &str, row: &Value) {
    let path = runs.join(run).join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, row.to_string()).unwrap();
}

/// Read the stored vote through the production request entry point.
fn read(runs: &Path, review: &Value, vote: &Value, request: &Value) -> io::Result<Value> {
    save(runs, RUN, "record.json", review);
    std::fs::create_dir_all(runs.join(RUN).join("chain")).unwrap();
    save(
        runs,
        WRITER,
        "record.json",
        &json!({"run_id":WRITER,"role":"implement","final_head":HEAD}),
    );
    save(runs, WRITER, "chain/vote.json", vote);
    serde_json::from_value::<Request>(request.clone())
        .unwrap()
        .read()
}

/// Both Keeper paths enforce every repeated fact and the ordinary reader's optional fields.
#[test]
fn chain_review_facts_agree_on_merge_close_and_train_replay() {
    let root = tempfile::tempdir().unwrap();
    let (review, vote, request) = evidence(root.path());
    let runs = root.path().join("runs");
    for train in [false, true] {
        let mut request = request.clone();
        if train {
            request["train_delta"] = json!(["fixture-prompt", []]);
            request["head"] = json!([HEAD, OTHER]);
        }
        let check = |review: &Value, vote: &Value, expected| {
            let result = read(&runs, review, vote, &request);
            assert_eq!(result.is_ok_and(|rows| rows[0]["run_id"] == RUN), expected);
        };
        check(&review, &vote, true);
        let mut rendered = review.clone();
        rendered["rendered_review_answer"] = review["stdout_tail"].clone();
        check(&rendered, &vote, true);
        for answer in [
            "TEST-GAMING: no\nVERDICT: REQUEST_CHANGES".into(),
            "HIGH: unresolved finding\nTEST-GAMING: no\nVERDICT: ACCEPT".into(),
            format!("HEAD: {OTHER}\nTEST-GAMING: no\nVERDICT: ACCEPT"),
            "FAMILY: anthropic\nTEST-GAMING: no\nVERDICT: ACCEPT".into(),
            "TEST-GAMING: no".into(),
        ] {
            rendered["rendered_review_answer"] = json!(answer);
            check(&rendered, &vote, false);
        }
        let mut unbound = review.clone();
        unbound.as_object_mut().unwrap().remove("review_binding");
        unbound["completion"]
            .as_object_mut()
            .unwrap()
            .remove("review_binding");
        check(&unbound, &vote, true);
        let mut wrong_base = review.clone();
        wrong_base["review_binding"]["base_sha"] = json!(OTHER);
        wrong_base["completion"]["review_binding"]["base_sha"] = json!(OTHER);
        assert!(read(&runs, &wrong_base, &vote, &request).is_err());
        let mut wrong_range = vote.clone();
        wrong_range["basis"]["diff_base"] = json!(OTHER);
        assert!(read(&runs, &review, &wrong_range, &request).is_err());
        let mut no_leg = review.clone();
        no_leg["chosen_leg"] = Value::Null;
        no_leg["completion"]["leg"] = Value::Null;
        no_leg["attempts"][0]["leg"] = Value::Null;
        assert!(read(&runs, &no_leg, &vote, &request).is_err());
        for (path, contradiction, optional) in [
            ("/head_sha", json!(OTHER), false),
            ("/completion/head_sha", json!(OTHER), false),
            ("/review_base", json!(OTHER), true),
            ("/review_binding", json!({}), false),
            ("/completion/review_binding", json!({}), false),
            ("/completion/review_binding/base_sha", json!(OTHER), false),
            (
                "/completion/review_binding/diff_sha256",
                json!("d".repeat(64)),
                false,
            ),
            ("/completion/run_id", json!("run-other"), true),
            ("/completion/event_id", json!("run-other:completion"), true),
            (
                "/completion/idempotency_key",
                json!("run-reader:failed"),
                true,
            ),
            ("/run_id", json!("run-other"), false),
            ("/native_writer_run", json!("run-other"), false),
            ("/item_key", json!("demo:OTHER"), true),
            ("/item_keys", json!([ITEM, "demo:OTHER"]), true),
            ("/completion/item", json!("demo:OTHER"), true),
            ("/repository", json!("demo/other"), true),
            ("/checked_review_repository", json!(false), true),
            ("/host", json!("fixture-other"), false),
            (
                "/request/verdict_binding/seat_run",
                json!("run-other"),
                false,
            ),
            ("/request/verdict_binding/key", json!("demo:OTHER"), false),
            ("/request/verdict_binding/head", json!(OTHER), false),
            ("/completion/leg", json!("other-leg"), true),
            ("/chosen_leg/id", json!("other-leg"), true),
            ("/attempts/0/leg/id", json!("other-leg"), true),
            ("/served_model", json!("claude-sonnet-5-6"), false),
            (
                "/attempts/0/served_model",
                json!("claude-sonnet-5-6"),
                false,
            ),
            ("/served_family", json!("anthropic"), true),
            ("/attempts/0/served_family", json!("anthropic"), true),
            ("/status", json!("failed"), false),
            ("/completion/event", json!("FAILED"), true),
            ("/completion/status", json!("failed"), true),
            ("/attempts/0/status", json!("failed"), false),
            ("/exit_code", json!(1), false),
            ("/completion/rc", json!(1), true),
            ("/attempts/0/exit_code", json!(1), true),
            ("/verdict", json!("unknown"), true),
            (
                "/attempts/0/stdout_tail",
                json!("TEST-GAMING: no\nVERDICT: FIX"),
                true,
            ),
            (
                "/stdout_tail",
                json!(format!("HEAD: {OTHER}\nTEST-GAMING: no\nVERDICT: ACCEPT")),
                false,
            ),
            ("/witness_kind", json!("cli_reported"), false),
            ("/attempts/0/witness_kind", json!("cli_reported"), !train),
            ("/attempts/0/finish_reason", json!("end_turn"), true),
            ("/test_gaming", json!(true), true),
        ] {
            let source = if path == "/head_sha" {
                &unbound
            } else {
                &review
            };
            let mut damaged = source.clone();
            *damaged.pointer_mut(path).unwrap() = contradiction;
            let result = read(&runs, &damaged, &vote, &request);
            assert!(
                result.is_err(),
                "train={train}, contradictory {path}: {result:?}"
            );
            let mut damaged = source.clone();
            let (parent, key) = path.rsplit_once('/').unwrap();
            damaged
                .pointer_mut(parent)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove(key);
            let result = read(&runs, &damaged, &vote, &request);
            assert_eq!(
                result.as_ref().is_ok_and(|rows| rows[0]["run_id"] == RUN),
                optional,
                "train={train}, missing {path}: {result:?}"
            );
        }
        for (path, wrong) in [
            ("/head", json!(OTHER)),
            ("/basis/base", json!(OTHER)),
            ("/items/0/key", json!("demo:OTHER")),
            ("/repository", json!("demo/other")),
            ("/seats/0/run_id", json!("run-other")),
            ("/seats/0/verdict", json!("REQUEST_CHANGES")),
            ("/state", json!("waiting")),
        ] {
            let mut damaged = vote.clone();
            *damaged.pointer_mut(path).unwrap() = wrong;
            assert!(
                read(&runs, &review, &damaged, &request).is_err(),
                "train={train}, vote {path}"
            );
            let mut damaged = vote.clone();
            let (parent, key) = path.rsplit_once('/').unwrap();
            damaged
                .pointer_mut(parent)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove(key);
            assert!(
                read(&runs, &review, &damaged, &request).is_err(),
                "train={train}, missing vote {path}"
            );
        }
    }
}

#[test]
fn every_stored_answer_must_pass_the_keeper_seat_checks() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs");
    let (mut review, vote, mut request) = evidence(root.path());
    request["required_seat_legs"] = json!(["fixture-leg"]);
    let receipt: chain_record::Receipt<chain_record::Vote> =
        serde_json::from_value(vote.clone()).unwrap();
    let seat = &receipt.detail.seats[0];
    let witness = chain_record::Witness::from_source(&review["witness_kind"]).unwrap();
    let judge: Request = serde_json::from_value(request.clone()).unwrap();
    let good = review["stdout_tail"].as_str().unwrap().to_owned();
    review["rendered_review_answer"] = json!(good);
    assert!(read(&runs, &review, &vote, &request).is_ok());
    assert!(judge.check_witness(&review, seat, witness).is_ok());
    for copy in [
        "/stdout_tail",
        "/attempts/0/stdout_tail",
        "/rendered_review_answer",
    ] {
        for (field, bad) in [
            ("verdict", json!(good.replace("ACCEPT", "REJECT"))),
            ("HIGH", json!(format!("HIGH: missed guard\n{good}"))),
            ("head", json!(good.replace(HEAD, OTHER))),
            ("family", json!(format!("FAMILY: anthropic\n{good}"))),
            (
                "test gaming",
                json!(good.replace("GAMING: no", "GAMING: yes")),
            ),
            (
                "files read",
                json!(good.replace("FILES READ: src/lib.rs\n", "")),
            ),
            ("scope", json!(format!("Could not read the diff\n{good}"))),
            ("footer", json!(format!("{good}\nMore text"))),
            ("unreadable", json!({})),
            ("empty", json!("")),
        ] {
            let mut damaged = review.clone();
            *damaged.pointer_mut(copy).unwrap() = bad;
            assert!(
                judge.check_witness(&damaged, seat, witness).is_err(),
                "{copy}: {field}"
            );
        }
    }
}

/// A sibling `runs` directory may contain another record for the same run ID.
#[test]
fn keeper_reads_only_the_configured_runs_directory() {
    let root = tempfile::tempdir().unwrap();
    let (review, vote, mut request) = evidence(root.path());
    let sibling = root.path().join("runs");
    let mut other = review.clone();
    other["status"] = json!("failed");
    assert!(read(&sibling, &other, &vote, &request).is_err());
    let configured = root.path().join("keeper-records");
    request["state"] = json!(root.path());
    request["runs_dir"] = json!(configured);
    let seats = read(&configured, &review, &vote, &request).unwrap();
    assert_eq!(seats[0]["run_id"], RUN);
}

/// A quota fallback needs the actual serving attempt's answer.
#[test]
fn stored_review_rule_keeper_requires_the_serving_answer() {
    let root = tempfile::tempdir().unwrap();
    let (mut review, vote, request) = evidence(root.path());
    let serving = review["attempts"][0].clone();
    review["attempts"] = json!([
        {"status":"limited","served_model":"another-model","stderr_tail":"HTTP 429"},
        serving
    ]);
    let runs = root.path().join("runs");
    assert_eq!(
        read(&runs, &review, &vote, &request).unwrap()[0]["run_id"],
        RUN
    );
    review["attempts"][1]
        .as_object_mut()
        .unwrap()
        .remove("stdout_tail");
    assert!(read(&runs, &review, &vote, &request).is_err());
}
