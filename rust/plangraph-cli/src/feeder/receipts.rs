use super::adapters::{release_claim, Transport};
use super::sources::read_json;
pub(super) use pg_worker_core::feeder::receipts::*;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub(super) fn write_admission(
    path: &Path,
    run: &Value,
    claims: &BTreeMap<String, u64>,
) -> std::io::Result<()> {
    let mut receipt = run.clone();
    receipt["claim_epochs"] = json!(claims);
    crate::atomic::write(path, receipt.to_string().as_bytes())
}

/// Decide whether a terminal run's association can be pruned. A failed Keeper request
/// leaves that claim in the receipt for the next tick.
fn terminal_settled(path: &Path, receipt: &Value, run: &Value, keeper: &impl Transport) -> bool {
    let Some(epochs) = receipt.get("claim_epochs") else {
        // Legacy receipts identify the run but do not authorize any epoch release.
        return true;
    };
    if run["status"] != "failed"
        || !run["reason"]
            .as_str()
            .is_some_and(|reason| reason.starts_with("no_commit:"))
    {
        return true;
    }
    if run["role"] != "implement" || !run["ended"].is_number() || run["exit_code"] != 7 {
        return false;
    }

    let Ok(mut claims) = serde_json::from_value::<BTreeMap<String, u64>>(epochs.clone()) else {
        eprintln!("feeder claim cleanup: invalid epochs for {}", run["run_id"]);
        return false;
    };
    let total = claims.len();
    claims.retain(|key, epoch| {
        match release_claim(keeper, key, *epoch) {
            Ok(()) => false,
            // A replay after a release or a new claim has no effect on the new owner.
            Err(error)
                if matches!(
                    error.as_str(),
                    "item_refused:bad_state" | "item_refused:epoch_stale"
                ) =>
            {
                false
            }
            Err(error) => {
                eprintln!("feeder claim cleanup: {} {key}: {error}", run["run_id"]);
                true
            }
        }
    });
    if claims.is_empty() {
        return true;
    }
    if claims.len() < total && write_admission(path, receipt, &claims).is_err() {
        eprintln!(
            "feeder claim cleanup: could not save progress for {}",
            run["run_id"]
        );
    }
    false
}

/// The receipt files of the launches `state` holds.
pub(super) fn receipt_paths(state: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = match fs::read_dir(state) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err("cannot read launch associations".into()),
    };
    let mut paths = Vec::new();
    for e in entries {
        let e = e.map_err(|_| "cannot read launch association")?;
        if e.file_name().to_string_lossy().starts_with("launch-") {
            paths.push(e.path().join("receipt.json"));
        }
    }
    Ok(paths)
}

pub(super) fn associations(
    state: &Path,
    runs: &[Value],
    read_only: bool,
    keeper: &impl Transport,
) -> Result<Vec<Value>, String> {
    let mut found = vec![];
    for path in receipt_paths(state)? {
        let Ok(receipt) = read_json(&path) else {
            continue;
        };
        let terminal = receipt["run_id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .and_then(|id| {
                runs.iter().find(|run| {
                    run["run_id"] == id
                        && run["status"]
                            .as_str()
                            .is_some_and(pg_worker_core::run::record::releases_ownership)
                })
            });
        if let Some(run) = terminal {
            if !read_only && terminal_settled(&path, &receipt, run, keeper) {
                let _ = fs::remove_file(&path);
            }
        } else {
            found.push(receipt);
        }
    }
    Ok(found)
}

/// Verify the launcher's claim-backed admission against the immutable pick.
pub(super) fn picked_admission(
    pick: &pg_worker_core::run::chain_record::Receipt<pg_worker_core::run::chain_record::Pick>,
    card: &Value,
    admission: &pg_worker_core::run::chain_record::Receipt<
        pg_worker_core::run::chain_record::Admission,
    >,
    run: &str,
) -> bool {
    use pg_worker_core::run::{
        chain_record::{Step, SCHEMA},
        record::valid_run_id,
    };
    let row = &admission.common;
    row.schema == SCHEMA
        && valid_run_id(run)
        && row.writer_run_id == run
        && row.batch_id == pick.common.batch_id
        && row.repository == pick.common.repository
        && card["base_ref"] == pg_worker_core::run::chain_record::PICK_BASE_REF
        && card["batch_steps"]["base"] == admission.detail.base_commit
        && card["push_ref"] == admission.detail.branch
        && matches!(row.state.as_str(), "admitted" | "released")
        && admission.detail.valid(row)
        && row.items == pick.common.items
        && admission
            .detail
            .launch_claimed
            .as_ref()
            .is_some_and(|claimed| {
                claimed.len() == row.items.len()
                    && row.items.iter().all(|item| claimed.contains(&item.key))
            })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;

    #[derive(Default)]
    struct Keeper {
        outcomes: RefCell<VecDeque<Result<Value, String>>>,
        releases: RefCell<Vec<Value>>,
    }

    impl Transport for Keeper {
        fn call(&self, verb: &str, body: Option<Value>) -> Result<Value, String> {
            assert_eq!(verb, "release?fmt=json");
            self.releases.borrow_mut().push(body.unwrap());
            self.outcomes.borrow_mut().pop_front().unwrap()
        }
    }

    fn receipt_path(state: &Path, name: &str) -> PathBuf {
        let dir = state.join(format!("launch-{name}"));
        fs::create_dir(&dir).unwrap();
        dir.join("receipt.json")
    }

    fn failed(run_id: &str) -> Value {
        json!({"run_id":run_id,"role":"implement","status":"failed","ended":2.0,
            "exit_code":7,"reason":"no_commit: no new commit"})
    }

    #[test]
    fn durable_nonzero_receipts_are_distinct_from_refusals_and_unknown_results() {
        for (status, code) in [("queued", 5), ("unknown", 1), ("running", 0)] {
            let v = json!({"run_id":"run-a","status":status});
            assert_eq!(
                parse_launch(v.to_string().as_bytes(), Some(code)).unwrap(),
                v
            );
        }
        let refused =
            parse_launch(br#"{"run_id":"run-a","status":"refused"}"#, Some(2)).unwrap_err();
        assert!(refused.get_ref().unwrap().is::<DefinitiveRefusal>());
        for raw in [
            "not JSON",
            "parameter refusal",
            r#"{"status":"refused"}"#,
            r#"{"run_id":"run-a","status":"failed","ended":2.0,"error":"refusal_record_unreadable"}"#,
            r#"{"run_id":"run-a","status":"failed","ended":2.0,"survivors":"unreadable"}"#,
            r#"{"run_id":"run-a","status":"failed","ended":2.0,"survivors":[42]}"#,
        ] {
            let err = parse_launch(raw.as_bytes(), Some(2)).unwrap_err();
            assert!(!err.get_ref().unwrap().is::<DefinitiveRefusal>(), "{raw}");
        }
    }

    /// A reported writer block leaves Keeper claims to their leases and adds no local hold.
    #[test]
    fn blocked_outcome_keeps_lease_without_holding_local_scope() {
        let state = tempfile::tempdir().unwrap();
        let path = receipt_path(state.path(), "blocked");
        let run = json!({"run_id":"run-blocked","item_keys":["p:A","p:B"]});
        let claims = BTreeMap::from([("p:A".into(), 17), ("p:B".into(), 25)]);
        write_admission(&path, &run, &claims).unwrap();
        let keeper = Keeper::default();
        let ended = [
            json!({"run_id":"run-blocked","status":"failed","role":"implement","ended":2,
            "exit_code":7,"reason":"blocked_no_diff","terminal_outcome":"blocked_no_diff"}),
        ];
        assert!(associations(state.path(), &ended, true, &keeper)
            .unwrap()
            .is_empty());
        assert!(path.is_file());
        assert!(associations(state.path(), &ended, false, &keeper)
            .unwrap()
            .is_empty());
        assert!(!path.exists());
        assert!(keeper.releases.borrow().is_empty());
    }

    #[test]
    fn no_commit_feeder_release_retries_only_unsettled_claims() {
        let state = tempfile::tempdir().unwrap();
        let path = receipt_path(state.path(), "failed");
        let run = json!({"run_id":"run-failed","item_keys":["p:A","p:B","p:C"]});
        let claims = BTreeMap::from([("p:A".into(), 17), ("p:B".into(), 25), ("p:C".into(), 39)]);
        write_admission(&path, &run, &claims).unwrap();
        assert!(run.get("claim_epochs").is_none());
        let keeper = Keeper {
            outcomes: RefCell::new(VecDeque::from([
                Ok(json!({})),
                Err("keeper unavailable".into()),
                Err("item_refused:epoch_stale".into()),
                Ok(json!({})),
            ])),
            ..Keeper::default()
        };
        let complete = [failed("run-failed")];
        let mut incomplete = complete.clone();
        incomplete[0].as_object_mut().unwrap().remove("ended");
        associations(state.path(), &incomplete, false, &keeper).unwrap();
        associations(state.path(), &complete, true, &keeper).unwrap();
        associations(state.path(), &[failed("run-other")], false, &keeper).unwrap();
        assert!(keeper.releases.borrow().is_empty());
        assert_eq!(read_json(&path).unwrap()["claim_epochs"], json!(claims));

        assert!(associations(state.path(), &complete, false, &keeper)
            .unwrap()
            .is_empty());
        assert_eq!(read_json(&path).unwrap()["claim_epochs"], json!({"p:B":25}));
        assert!(associations(state.path(), &complete, false, &keeper)
            .unwrap()
            .is_empty());
        assert!(!path.exists());
        assert_eq!(
            *keeper.releases.borrow(),
            vec![
                json!({"key":"p:A","epoch":17}),
                json!({"key":"p:B","epoch":25}),
                json!({"key":"p:C","epoch":39}),
                json!({"key":"p:B","epoch":25}),
            ]
        );
    }
}
