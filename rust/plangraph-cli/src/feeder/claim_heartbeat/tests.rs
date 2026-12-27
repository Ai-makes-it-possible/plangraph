use super::*;
use std::cell::RefCell;

/// A Keeper that answers from fixtures and records every renewal it is sent.
struct Fake {
    items: Vec<Value>,
    sent: RefCell<Vec<Vec<(String, u64)>>>,
    sent_run_ids: RefCell<Vec<Value>>,
    role: &'static str,
    refuse: &'static str,
    /// The renewal call with this index gets no reply.
    lose: Option<usize>,
    /// Result rows that replace the computed ones.
    answer: Option<Value>,
}

impl Fake {
    fn new(items: Vec<Value>) -> Self {
        Self {
            items,
            sent: RefCell::default(),
            sent_run_ids: RefCell::default(),
            role: "l1",
            refuse: "",
            lose: None,
            answer: None,
        }
    }
}

impl Transport for Fake {
    fn call(&self, verb: &str, body: Option<Value>) -> Result<Value, String> {
        match verb {
            "whoami?fmt=json" => Ok(json!({"name":"plan-order","role":self.role})),
            "snapshot?fmt=json" => Ok(json!({"items":self.items})),
            "heartbeat_batch" => {
                let body = body.unwrap();
                self.sent_run_ids.borrow_mut().push(body["run_id"].clone());
                let claims: Vec<(String, u64)> = body["claims"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|c| {
                        (
                            c["key"].as_str().unwrap().into(),
                            c["epoch"].as_u64().unwrap(),
                        )
                    })
                    .collect();
                let call = self.sent.borrow().len();
                self.sent.borrow_mut().push(claims.clone());
                if self.lose == Some(call) {
                    return Err("keeper request timed out".into());
                }
                if let Some(rows) = &self.answer {
                    return Ok(json!({ "results": rows }));
                }
                Ok(json!({"results":claims.iter().map(|(key, epoch)| {
                    if key == self.refuse {
                        json!({"key":key,"error":"stale_epoch","msg":"m"})
                    } else {
                        json!({"key":key,"epoch":epoch,"lease_until":LEASE})
                    }
                }).collect::<Vec<_>>()}))
            }
            other => panic!("unexpected call {other}"),
        }
    }
}

/// PID-less fleet writers prove liveness through their live sessions.
#[test]
fn claim_heartbeat_renews_a_respawned_fleet_claim_for_the_original_run() {
    let root = tempfile::tempdir().unwrap();
    let env = Env::from([("PATH".into(), root.path().display().to_string())]);
    let sessions = lanes::sessions_dir(root.path(), &env);
    std::fs::create_dir_all(&sessions).unwrap();
    pg_worker_core::executable_test_support::write_ready_script(
        root.path(),
        "claude",
        "#!/bin/sh\nprintf '%s' '[{\"sessionId\":\"live\",\"state\":\"working\"}]'\n",
    );
    for (role, batch_admitted) in [
        ("writer", false),
        ("implement", false),
        ("fix", false),
        ("repair", true),
    ] {
        let mut keeper = Fake::new(vec![claim("demo:A", 1, "plan-order", LEASE)]);
        keeper.role = "spawner";
        let mut proof = Proof::default();
        let mut replacement = run_row("run-replacement", "demo:A", "running");
        replacement["run_kind"] = json!("fleet-session");
        replacement["role"] = json!(role);
        replacement["item_keys"] = json!(["demo:A"]);
        replacement["keeper_owned_epochs"] = json!({"demo:A":1});
        replacement["keeper_claim_run_id"] = json!("run-original");
        std::fs::write(
            sessions.join("replacement.json"),
            json!({"name":role,"session_name":format!("{role}-0001"),"host":"fixture","batch_admitted":batch_admitted,
                "session_id":"live","run_id":"run-replacement"})
            .to_string(),
        )
        .unwrap();
        hand_runs(root.path(), &env, &mut proof);
        listed_runs(Ok(json!({"runs":[replacement]})), &mut proof);
        let (report, code) = tick(&keeper, proof, &allowed(), now());
        assert_eq!(code, 0, "{role}: {report}");
        assert_eq!(
            *keeper.sent_run_ids.borrow(),
            [json!("run-original")],
            "{role}"
        );
        assert_eq!(report["items"][0]["outcome"], "renewed", "{role}");
    }
}

/// Renew only epochs from the original live run and group writes by that run.
#[test]
fn claim_heartbeat_renews_spawner_claims_with_the_owning_run() {
    let mut keeper = Fake::new(vec![
        claim("demo:A", 1, "plan-order", LEASE),
        claim("demo:B", 2, "plan-order", LEASE),
        claim("demo:C", 3, "plan-order", LEASE),
    ]);
    keeper.role = "spawner";
    let mut proof = Proof::default();
    for (id, key, epoch) in [
        ("run-wrong", "demo:A", 2),
        ("run-alpha", "demo:A", 1),
        ("run-beta", "demo:B", 2),
        ("run-stale", "demo:C", 4),
    ] {
        let mut row = run_row(id, key, "running");
        row["keeper_owned_epochs"][key] = json!(epoch);
        add_runs(vec![row], &mut proof);
    }
    let (report, code) = tick(&keeper, proof, &allowed(), now());
    assert_eq!(code, 0, "{report}");
    assert_eq!(
        *keeper.sent_run_ids.borrow(),
        [json!("run-alpha"), json!("run-beta")]
    );
    assert_eq!(
        *keeper.sent.borrow(),
        [vec![("demo:A".into(), 1)], vec![("demo:B".into(), 2)]]
    );
    assert_eq!(outcomes(&report)["demo:C"], "inactive");
}

const LEASE: &str = "2027-01-15T10:00:00Z";

fn now() -> DateTime<Utc> {
    DateTime::from_timestamp(1_800_000_000, 0).unwrap()
}

fn claim(key: &str, epoch: u64, owner: &str, lease: &str) -> Value {
    json!({"key":key,"project":"fixture","state":"claimed","claimed_by":owner,"epoch":epoch,
        "lease_until":lease})
}

fn allowed() -> BTreeSet<String> {
    BTreeSet::from(["fixture".to_owned()])
}

fn run_row(id: &str, key: &str, status: &str) -> Value {
    json!({"run_id":id,"item_key":key,"status":status,"host":"h","role":"implement"})
}

fn outcomes(report: &Value) -> BTreeMap<String, String> {
    report["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            let text = |v: &Value| v.as_str().unwrap().to_owned();
            (text(&i["key"]), text(&i["outcome"]))
        })
        .collect()
}

#[test]
fn claim_heartbeat_renews_only_live_lanes_owned_by_the_profile() {
    let keys = [
        "batch", "done", "fleet", "idle", "lapsed", "mirror", "queued", "run", "stale",
    ];
    let mut items: Vec<Value> = keys
        .iter()
        .map(|k| {
            let lease = if *k == "lapsed" {
                "2027-01-15T07:00:00Z"
            } else {
                LEASE
            };
            claim(&format!("plangraph:{k}"), 3, "plan-order", lease)
        })
        .collect();
    items.push(claim("plangraph:foreign", 1, "someone-else", LEASE));
    items.push(json!({"key":"plangraph:open","state":"ready","epoch":1}));
    let mut elsewhere = claim("plangraph:elsewhere", 1, "plan-order", LEASE);
    elsewhere["project"] = json!("other-project");
    items.push(elsewhere);
    let with = |mut row: Value, field: &str, value: Value| {
        row[field] = value;
        row
    };
    let listing = json!({"runs":[
        run_row("r1", "plangraph:run", "running"),
        with(run_row("r2", "plangraph:batch-head", "running"), "item_keys", json!(["plangraph:batch"])),
        run_row("r3", "plangraph:queued", "queued"),
        run_row("r4", "plangraph:done", "completed"),
        with(run_row("r5", "plangraph:stale", "running"), "stale", json!(true)),
        with(run_row("r6", "plangraph:mirror", "running"), "overflow_remote", json!(true)),
        with(run_row("r7", "plangraph:fleet", "running"), "run_kind", json!("fleet-session")),
        run_row("r8", "plangraph:lapsed", "running"),
        run_row("r9", "plangraph:foreign", "running"),
        run_row("r10", "plangraph:elsewhere", "running"),
    ]});
    let mut proof = Proof::default();
    listed_runs(Ok(listing), &mut proof);
    let keeper = Fake::new(items);
    let (report, code) = tick(&keeper, proof, &allowed(), now());
    assert_eq!(code, 0, "{report}");
    let sent: Vec<String> = ["plangraph:batch", "plangraph:queued", "plangraph:run"]
        .map(str::to_owned)
        .into();
    let keys: Vec<String> = keeper.sent.borrow()[0]
        .iter()
        .map(|c| c.0.clone())
        .collect();
    assert_eq!((keeper.sent.borrow().len(), keys), (1, sent));
    let got = outcomes(&report);
    assert_eq!(got.len(), 9);
    for (key, outcome) in [
        ("run", "renewed"),
        ("lapsed", "lapsed"),
        ("idle", "inactive"),
        ("done", "inactive"),
        ("stale", "inactive"),
        ("mirror", "inactive"),
        ("fleet", "inactive"),
    ] {
        assert_eq!(got[&format!("plangraph:{key}")], outcome, "{key}");
    }
}

#[test]
fn claim_heartbeat_rechecks_epoch_on_retry_and_reports_partial_failure() {
    let items = |epoch| -> Vec<Value> {
        (0..401)
            .map(|n| claim(&format!("p:{n:03}"), epoch, "plan-order", LEASE))
            .collect()
    };
    let proof = || {
        let mut proof = Proof::default();
        let rows = (0..401)
            .map(|n| run_row(&format!("r{n}"), &format!("p:{n:03}"), "running"))
            .collect::<Vec<_>>();
        listed_runs(Ok(json!({ "runs": rows })), &mut proof);
        proof
    };
    let mut keeper = Fake::new(items(1));
    keeper.refuse = "p:007";
    keeper.lose = Some(1);
    let (report, code) = tick(&keeper, proof(), &allowed(), now());
    assert_eq!(code, 1);
    let sizes: Vec<usize> = keeper.sent.borrow().iter().map(Vec::len).collect();
    assert_eq!(sizes, [200, 200]);
    let got = outcomes(&report);
    assert_eq!(got["p:007"], "stale_epoch");
    assert_eq!(got["p:008"], "renewed");
    assert_eq!(got["p:200"], "unknown");
    assert_eq!(got["p:400"], "unattempted");
    // The next tick reads the claims again: a new epoch is sent, a lost claim is not.
    let mut again = items(2);
    again[0]["claimed_by"] = "replacement".into();
    let keeper = Fake::new(again);
    let (_, code) = tick(&keeper, proof(), &allowed(), now());
    let sent = keeper.sent.borrow();
    assert_eq!(code, 0);
    assert_eq!(sent.iter().map(Vec::len).collect::<Vec<_>>(), [200, 200]);
    assert_eq!(sent[0][0], ("p:001".to_owned(), 2));
    // A source that cannot be read proves nothing and is reported.
    let mut failed = Proof::default();
    listed_runs(Err("adapter returned failure".into()), &mut failed);
    let keeper = Fake::new(vec![claim("p:1", 1, "plan-order", LEASE)]);
    let (report, code) = tick(&keeper, failed, &allowed(), now());
    assert_eq!((code, keeper.sent.borrow().len()), (1, 0));
    assert_eq!(outcomes(&report)["p:1"], "unproven");
    // A listing that is not an object is as unusable as a failed one.
    let mut failed = Proof::default();
    listed_runs(Ok(json!([])), &mut failed);
    assert_eq!(failed.problems, ["spawner listing unavailable"]);
}

/// A row that names neither a refusal nor the renewed lease leaves its whole chunk unknown.
#[test]
fn claim_heartbeat_never_reports_an_unusable_reply_as_renewed() {
    for row in [
        json!({"key":"p:A"}),
        json!({"key":"p:A","epoch":1}),
        json!({"key":"p:A","epoch":2,"lease_until":LEASE}),
        json!({"key":"p:A","epoch":1,"lease_until":""}),
    ] {
        let mut keeper = Fake::new(vec![claim("p:A", 1, "plan-order", LEASE)]);
        keeper.answer = Some(json!([row]));
        let mut proof = Proof::default();
        listed_runs(
            Ok(json!({"runs":[run_row("r", "p:A", "running")]})),
            &mut proof,
        );
        let (report, code) = tick(&keeper, proof, &allowed(), now());
        assert_eq!(
            (code, outcomes(&report)["p:A"].as_str()),
            (1, "unknown"),
            "{report}"
        );
    }
}
