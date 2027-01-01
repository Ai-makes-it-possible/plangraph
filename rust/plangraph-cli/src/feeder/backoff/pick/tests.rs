use super::*;
use pg_worker_core::run::chain_record_pick::{Sealed, Spec};
use serde_json::{json, Value};
use std::{cell::RefCell, fs, time::Duration};

const ID: &str = "run-pick";
const RUN: &str = "run-budget";
const KEY: &str = "demo:ONE";

#[derive(Default)]
struct Keeper {
    calls: RefCell<Vec<Value>>,
    peer_spent: bool,
    stop_on_reserve: Option<std::path::PathBuf>,
}

impl Transport for Keeper {
    fn call(&self, verb: &str, body: Option<Value>) -> Result<Value, String> {
        assert_eq!(verb, "feeder_backoff?fmt=json");
        let body = body.unwrap();
        let reply = match body["op"].as_str().unwrap() {
            "reserve" if self.peer_spent => {
                json!({"granted":false,"refusals":[{"item_key":KEY,"reason":"feeder_hour_limit"}]})
            }
            "reserve" => {
                if let Some(home) = &self.stop_on_reserve {
                    fs::write(home.join(".config/plangraph/feeder.off"), "").unwrap();
                }
                json!({"granted":true})
            }
            "dispatch" => json!({"dispatch":true}),
            "settle" => json!({"settled":true}),
            _ => panic!("{body}"),
        };
        self.calls.borrow_mut().push(body);
        Ok(reply)
    }
}

/// Create a journaled booking at native entry and its separately acknowledged Keeper claim.
fn fixture(home: &Path) -> (Receipt<Admission>, Item) {
    fs::create_dir_all(home.join(".config/plangraph")).unwrap();
    fs::write(
        home.join(".config/plangraph/feeder-live.toml"),
        "live=false\nstarts_per_hour=1\nwriters=1\nprojects=[]\n",
    )
    .unwrap();
    let state = booking::state(home);
    let now = chrono::Utc::now();
    let _batch = booking::lock_batch(home, ID).unwrap();
    let item = |epoch, revision: &str| Item {
        key: KEY.into(),
        epoch,
        revision: revision.into(),
    };
    let mut booked = Booking {
        sealed: Sealed::new(
            now,
            Ok(Pick {
                id: ID.into(),
                made: now.timestamp(),
                valid_until: now.timestamp() + 60,
                items: vec![item(10, "selection")],
                spec: Spec {
                    path: "spec.md".into(),
                    digest: "fixture".into(),
                    commit: "1".repeat(40),
                },
                wish: "demo:WISH".into(),
                card: json!({"batch_id":ID,"item_keys":[KEY],"batch_steps":{}}),
                brief: "fixture".into(),
            }),
        ),
        run: RUN.into(),
        status: booking::status_path(home, RUN).unwrap(),
        pins: vec![booking::Pin {
            epoch: 10,
            revision: "selection".into(),
            definition: "fixture".into(),
        }],
        refused: false,
        unsent: false,
    };
    booked
        .save_dispatch(&state, BookingDispatch::Armed)
        .unwrap();
    fs::write(
        state.join("starts.jsonl"),
        json!({"event":"start","pick_id":ID,
        "run_id":RUN,"status_path":booked.status})
        .to_string(),
    )
    .unwrap();
    Booking::enter_registration(&state, &booked.card()).unwrap();
    let grant = serde_json::from_value(json!({"schema":1,"batch_id":ID,"writer_run_id":RUN,
        "repository":"demo/project","items":[{"key":KEY,"revision":"granted"}],"time":now,
        "attempt":1,"state":"admitted","claimant":"fixture","epochs":{(KEY):11},
        "launch_claimed":[KEY],"computer":"fixture","branch":"refs/heads/lane/fixture",
        "base_commit":"1".repeat(40)}))
    .unwrap();
    (grant, item(11, "granted"))
}

/// Bind both budget writes to the granted epoch, and preserve the first dispatch on replay.
#[test]
fn named_budget_charges_and_settles_the_bound_grant_once() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let (grant, live) = fixture(home);
    let _batch = booking::lock_batch(home, ID).unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    let peer = Keeper {
        peer_spent: true,
        ..Keeper::default()
    };
    assert!(
        dispatch(&peer, home, home, &grant, std::slice::from_ref(&live), end)
            .unwrap_err()
            .contains("feeder_hour_limit")
    );
    assert_eq!(peer.calls.borrow().len(), 1);

    let keeper = Keeper::default();
    dispatch(
        &keeper,
        home,
        home,
        &grant,
        std::slice::from_ref(&live),
        end,
    )
    .unwrap();
    assert!(dispatch(
        &keeper,
        home,
        home,
        &grant,
        std::slice::from_ref(&live),
        end
    )
    .is_err());
    crate::feeder::backoff::reconcile(&keeper, &booking::state(home), &[], None, Some(end));
    assert_eq!(keeper.calls.borrow().len(), 2);
    settle(
        &keeper,
        home,
        RUN,
        ("capacity", "supervisor was not released"),
        end,
    )
    .unwrap();
    let calls = keeper.calls.borrow();
    assert_eq!(
        calls
            .iter()
            .map(|row| row["op"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["reserve", "dispatch", "settle"]
    );
    assert!(calls.iter().all(|row| row["attempt"] == RUN));
    assert_eq!(calls[0]["members"], json!([{"key":KEY,"epoch":11}]));
    assert_eq!(calls[1]["members"], calls[0]["members"]);
    assert_eq!(calls[2]["outcome"], "capacity");
}

/// A named start whose writer ran is settled from the proven end of that run, once, so the item
/// is not left blocked as an unresolved attempt.
#[test]
fn named_budget_settles_from_the_proven_end_of_its_run() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let (grant, live) = fixture(home);
    let _batch = booking::lock_batch(home, ID).unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    let keeper = Keeper::default();
    dispatch(
        &keeper,
        home,
        home,
        &grant,
        std::slice::from_ref(&live),
        end,
    )
    .unwrap();
    let status = booking::status_path(home, RUN).unwrap();
    let run = |state: &str, ended: Value| {
        json!({"run_id":RUN,"role":"implement","status":state,"ended":ended,"exit_code":0,
            "item_key":KEY,"writer_status_path":status})
    };
    let state = booking::state(home);
    let settles = |keeper: &Keeper| {
        keeper
            .calls
            .borrow()
            .iter()
            .filter(|row| row["op"] == "settle")
            .count()
    };
    crate::feeder::backoff::reconcile(
        &keeper,
        &state,
        &[run("running", Value::Null)],
        None,
        Some(end),
    );
    assert_eq!(
        settles(&keeper),
        0,
        "a running writer keeps its reservation"
    );
    crate::feeder::backoff::reconcile(
        &keeper,
        &state,
        &[run("completed", json!(2.0))],
        None,
        Some(end),
    );
    assert_eq!(settles(&keeper), 1);
    let calls = keeper.calls.borrow();
    let row = calls.iter().find(|row| row["op"] == "settle").unwrap();
    assert_eq!(
        (row["attempt"].as_str(), row["outcome"].as_str()),
        (Some(RUN), Some("success"))
    );
    drop(calls);
    crate::feeder::backoff::reconcile(
        &keeper,
        &state,
        &[run("completed", json!(2.0))],
        None,
        Some(end),
    );
    assert_eq!(
        settles(&keeper),
        1,
        "a settled reservation is not settled again"
    );
}

/// Refuse an old epoch or revision and give back a reservation stopped before dispatch.
#[test]
fn named_budget_checks_revision_epoch_and_forced_stop() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let (grant, mut live) = fixture(home);
    let _batch = booking::lock_batch(home, ID).unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    let keeper = Keeper {
        stop_on_reserve: Some(home.into()),
        ..Keeper::default()
    };
    live.revision = "changed".into();
    assert_eq!(
        dispatch(
            &keeper,
            home,
            home,
            &grant,
            std::slice::from_ref(&live),
            end
        )
        .unwrap_err(),
        "item_revision_changed"
    );
    live.revision = "granted".into();
    live.epoch = 10;
    assert_eq!(
        dispatch(
            &keeper,
            home,
            home,
            &grant,
            std::slice::from_ref(&live),
            end
        )
        .unwrap_err(),
        "item_epoch_changed"
    );
    assert!(keeper.calls.borrow().is_empty());
    live.epoch = 11;
    assert_eq!(
        dispatch(
            &keeper,
            home,
            home,
            &grant,
            std::slice::from_ref(&live),
            end
        )
        .unwrap_err(),
        "kill_switch"
    );
    let calls = keeper.calls.borrow();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0]["op"], "reserve");
    assert_eq!(calls[1]["op"], "settle");
    assert_eq!(calls[1]["outcome"], "capacity");
}
