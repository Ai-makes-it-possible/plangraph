use super::tests::fixture::{refusals, Admission, Fixture, ITEM, SLUG};

#[path = "handover_repair_tests.rs"]
mod repair;
use serde_json::{json, Value};
use std::{fs, path::PathBuf};

const WRITER: &str = "run-batchwriter";
const SEAT: &str = "run-batchseat";
const GROUP: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn run_dir(fixture: &Fixture, run: &str) -> PathBuf {
    fixture.home().join(".local/state/plangraph/runs").join(run)
}

fn batch(fixture: &mut Fixture, number: u64) -> (String, PathBuf) {
    let head = fixture.pull(number, &[("src/batch.txt", "batch\n")]);
    let chain = bind(fixture, number, &head);
    (head, chain)
}

fn bind(fixture: &Fixture, number: u64, head: &str) -> PathBuf {
    let writer = run_dir(fixture, WRITER);
    let chain = writer.join("chain");
    let seat = run_dir(fixture, SEAT);
    fs::create_dir_all(&chain).unwrap();
    fs::create_dir_all(&seat).unwrap();
    save(
        &writer.join("record.json"),
        json!({
            "run_id": WRITER, "role": "implement", "host": "fixture", "final_head": head,
            "batch_steps_file": "fixture", "status": "completed"
        }),
    );
    save(
        &seat.join("record.json"),
        json!({
            "run_id": SEAT, "role": "review", "host": "fixture", "native_writer_run": WRITER,
            "status": "completed", "exit_code": 0, "head_sha": head, "served_family": "openai",
            "review_base": fixture.tip,
            "stdout_tail": format!("Reviewed head {head}\nVERDICT: PASS\n")
        }),
    );
    let common = |state: &str| {
        json!({
            "schema": 1, "writer_run_id": WRITER, "repository": SLUG, "batch_id": "sample",
            "items": [{"key": ITEM, "revision": "1"}], "time": "2026-01-01T00:00:00Z",
            "attempt": 1, "state": state
        })
    };
    let mut admitted = common("admitted");
    admitted["claimant"] = json!("fixture");
    admitted["computer"] = json!("fixture");
    admitted["epochs"] = json!({(ITEM): 1});
    admitted["branch"] = json!("refs/heads/topic");
    admitted["base_commit"] = json!(fixture.tip);
    save(&chain.join("admission.json"), admitted);
    let mut landing = common("handed over");
    landing["number"] = json!(number);
    landing["reviewed_head"] = json!(head);
    landing["since"] = landing["time"].clone();
    save(&chain.join("landing.json"), landing);
    let mut vote = common("accepted");
    vote["head"] = json!(head);
    vote["basis"] = json!({"base": fixture.tip, "head": head});
    vote["waiting"] = json!([]);
    vote["seats"] = json!([{
        "computer": "fixture", "run_id": SEAT, "served_family": "openai",
        "from": fixture.tip, "through": head, "verdict": "ACCEPT", "high": 0,
        "med": 0, "low": 0, "guarded_paths": ""
    }]);
    save(&chain.join("vote.json"), vote);
    chain
}

fn save(path: &std::path::Path, row: Value) {
    fs::write(path, row.to_string()).unwrap();
}

fn change(path: PathBuf, field: &str, value: Value) {
    let mut row: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    row[field] = value;
    save(&path, row);
}

#[test]
fn a_batch_cannot_fall_back_to_an_unbound_vote() {
    let mut fixture = Fixture::new();
    let (head, chain) = batch(&mut fixture, 1);
    fixture.review(&head, "openai", "VERDICT: PASS\n");
    change(chain.join("vote.json"), "batch_id", json!("other-batch"));

    let tick = fixture.run(true).unwrap();
    assert!(refusals(&tick, 1).contains(&"handover".into()), "{tick}");
    assert!(fixture.asked().is_empty());
}

#[test]
fn incomplete_or_untrusted_batch_evidence_waits() {
    for case in [
        "landing",
        "vote",
        "writer",
        "seat",
        "origin",
        "other-run",
        "other-pr",
        "other-review-base",
        "other-admission-revision",
        "new-head",
    ] {
        let mut fixture = Fixture::new();
        let (head, chain) = batch(&mut fixture, 1);
        fixture.review(&head, "openai", "VERDICT: PASS\n");
        match case {
            "landing" | "vote" => fs::remove_file(chain.join(format!("{case}.json"))).unwrap(),
            "writer" => fs::remove_file(run_dir(&fixture, WRITER).join("record.json")).unwrap(),
            "seat" => fs::remove_file(run_dir(&fixture, SEAT).join("record.json")).unwrap(),
            "origin" => change(
                chain.join("landing.json"),
                "fetched_from",
                json!("untrusted"),
            ),
            "other-run" => change(
                run_dir(&fixture, SEAT).join("record.json"),
                "native_writer_run",
                json!("run-other"),
            ),
            "other-pr" => change(chain.join("landing.json"), "number", json!(2)),
            "other-review-base" => change(
                run_dir(&fixture, SEAT).join("record.json"),
                "review_base",
                json!(&head),
            ),
            "other-admission-revision" => change(
                chain.join("admission.json"),
                "items",
                json!([{"key": ITEM, "revision": "2"}]),
            ),
            "new-head" => {
                fixture.forge.pulls.clear();
                let head = fixture.pull(1, &[("changed.txt", "changed\n")]);
                fixture.review(&head, "openai", "VERDICT: PASS\n");
            }
            _ => unreachable!(),
        }
        let tick = fixture.run(true).unwrap();
        assert!(
            refusals(&tick, 1).contains(&"handover".into()),
            "{case}: {tick}"
        );
        assert!(fixture.asked().is_empty(), "{case}: {tick}");
    }
}

fn open(head: &str, group: Value) -> Value {
    json!({"number": 1, "state": "OPEN", "baseRefName": "main", "headRefOid": head,
        "isCrossRepository": false, "isDraft": false, "mergeQueueEntry": group,
        "mergeCommit": null, "mergedAt": null})
}

#[test]
fn the_send_hook_refuses_a_vote_changed_during_admission() {
    let mut fixture = Fixture::new();
    let (head, chain) = batch(&mut fixture, 1);
    fixture.forge.exact_pull = Some(open(&head, Value::Null));
    fixture.before_admit = Some(Box::new(move || {
        change(chain.join("vote.json"), "batch_id", json!("replacement"));
    }));
    let tick = fixture.run(true).unwrap();
    assert_eq!(refusals(&tick, 1), ["handover"], "{tick}");
    let receipts: Value = fs::read_to_string(fixture.state("queued.json"))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(receipts[0]["state"], "checking");
}

#[test]
fn an_exact_handover_still_needs_an_outside_family_and_green_ci() {
    let mut fixture = Fixture::new();
    let (head, chain) = batch(&mut fixture, 1);
    fixture.forge.exact_pull = Some(open(&head, Value::Null));
    let path = chain.join("vote.json");
    let mut vote: Value = fs::read_to_string(&path).unwrap().parse().unwrap();
    vote["seats"][0]["served_family"] = json!("anthropic");
    save(&path, vote);
    change(
        run_dir(&fixture, SEAT).join("record.json"),
        "served_family",
        json!("anthropic"),
    );
    let tick = fixture.run(true).unwrap();
    assert_eq!(refusals(&tick, 1), ["no-vote"], "{tick}");
    assert!(fixture.asked().is_empty());

    let mut fixture = Fixture::new();
    let (head, _) = batch(&mut fixture, 1);
    fixture.forge.exact_pull = Some(open(&head, Value::Null));
    fixture.forge.checks.insert(head, "failure".into());
    let tick = fixture.run(true).unwrap();
    assert_eq!(refusals(&tick, 1), ["ci"], "{tick}");
    assert!(fixture.asked().is_empty());
}

fn run(id: u64, sha: &str, conclusion: &str) -> Value {
    json!({"id": id, "head_sha": sha, "event": "merge_group", "status": "completed",
        "path": ".github/workflows/tests.yml", "conclusion": conclusion, "run_attempt": 1})
}

#[test]
fn lost_send_is_reconciled_and_only_the_exact_green_merge_is_published() {
    let mut fixture = Fixture::new();
    let (head, chain) = batch(&mut fixture, 1);
    let output = chain.join("landing-queue.json");
    fixture.forge.exact_pull = Some(open(&head, Value::Null));
    let preview = fixture.run(false).unwrap();
    assert_eq!(preview["pulls"][0]["queued"], true, "{preview}");
    assert!(!output.exists() && !fixture.state("queued.json").exists());

    fixture.admission = Admission::DiesAfter;
    let lost = fixture.run(true).unwrap();
    assert_eq!(lost["pulls"][0]["queued"], false, "{lost}");
    assert!(!output.exists());
    fixture.admission = Admission::Queues;
    assert_eq!(refusals(&fixture.run(true).unwrap(), 1), ["queued-before"]);
    assert_eq!(fixture.asked(), [1, 1]); // preview and the single attempted send

    fixture.forge.queue.push(1);
    let group = json!({"headCommit": {"oid": GROUP}});
    fixture.forge.exact_pull = Some(open(&"b".repeat(40), group.clone()));
    let stale = fixture.run(true).unwrap();
    assert!(refusals(&stale, 1).contains(&"handover".into()), "{stale}");
    assert!(!output.exists());

    fixture.forge.exact_pull = Some(open(&head, group));
    let queued = fixture.run(true).unwrap();
    assert_eq!(queued["pulls"][0]["queued"], true, "{queued}");
    assert_eq!(
        fs::read_to_string(&output)
            .unwrap()
            .parse::<Value>()
            .unwrap()["state"],
        "queued"
    );

    fixture.forge.pulls.clear();
    fixture.forge.queue.clear();
    let mut merged = open(&head, Value::Null);
    merged["state"] = json!("MERGED");
    merged["mergedAt"] = json!("2026-01-01T00:05:00Z");
    merged["mergeCommit"] = json!({"oid": "b".repeat(40)});
    fixture.forge.exact_pull = Some(merged.clone());
    fixture.forge.exact_runs = vec![run(2, &"b".repeat(40), "success")];
    assert_eq!(refusals(&fixture.run(true).unwrap(), 1), ["merge-readback"]);

    merged["mergeCommit"] = json!({"oid": GROUP});
    fixture.forge.exact_pull = Some(merged);
    assert_eq!(refusals(&fixture.run(true).unwrap(), 1), ["merge-readback"]);
    fixture.forge.exact_runs = vec![run(1, GROUP, "success"), run(2, GROUP, "failure")];
    assert_eq!(refusals(&fixture.run(true).unwrap(), 1), ["merge-run-red"]);

    let mut rerun = run(3, GROUP, "success");
    rerun["run_attempt"] = json!(2);
    fixture.forge.exact_runs.push(rerun);
    fixture.forge.exact_jobs = vec![json!({"id": 31, "name": "ci-gate", "run_id": 3,
        "run_attempt": 1, "head_sha": GROUP, "status": "completed", "conclusion": "success",
        "completed_at": "2026-01-01T00:04:00Z"})];
    assert_eq!(refusals(&fixture.run(true).unwrap(), 1), ["merge-readback"]);
    fixture.forge.exact_jobs[0]["run_attempt"] = json!(2);
    fixture.forge.exact_jobs[0]["completed_at"] = json!("2026-01-01T00:06:00Z");
    assert_eq!(refusals(&fixture.run(true).unwrap(), 1), ["merge-readback"]);
    fixture.forge.exact_jobs[0]["completed_at"] = json!("2026-01-01T00:04:00Z");
    let landed = fixture.run(true).unwrap();
    assert_eq!(landed["pulls"][0]["merge_commit"], GROUP, "{landed}");
    let bytes = fs::read_to_string(&output).unwrap();
    let receipt = bytes.parse::<Value>().unwrap();
    assert_eq!(receipt["state"], "merged");
    assert_eq!(receipt["merge_run_id"], "run-ci3a2");
    let pending = chain.join("landing-queue.json.notify-pending");
    fs::write(&pending, "").unwrap();
    fixture.now += 60;
    fixture.run(true).unwrap();
    assert_eq!(fs::read_to_string(output).unwrap(), bytes);
    assert!(!pending.exists());
    assert_eq!(fixture.asked(), [1, 1]);
}
