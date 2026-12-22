//! Settle a terminal blocked reply through Keeper's epoch-fenced worker park.
use super::{release_claim, Transport};
use crate::feeder::{selection::Prerequisites, sources::read_json};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

/// Ensure the observed terminal run matches the local admission and validate the blocked subset.
pub(super) fn settle(
    path: &Path,
    receipt: &Value,
    run: &Value,
    keeper: &impl Transport,
) -> Result<(), String> {
    let run_id = run["run_id"].as_str().ok_or("blocked run has no ID")?;
    if !pg_worker_core::run::record::valid_run_id(run_id)
        || run["role"] != "implement"
        || run["status"] != "failed"
        || run["result"] != "BLOCKED"
        || run["exit_code"] != 7
        || !run["ended"].is_number()
        || run["final_head"] != run["base_sha"]
        || !run["base_sha"].is_string()
    {
        return Err("blocked outcome is incomplete".into());
    }
    let card = read_json(&path.with_file_name("card.json"))?;
    let status = card["writer_status_path"]
        .as_str()
        .ok_or("blocked admission has no status identity")?;
    if run["writer_status_path"] != status && run["card"]["writer_status_path"] != status {
        return Err("blocked run does not own the reserved status artifact".into());
    }
    let claims: BTreeMap<String, u64> = serde_json::from_value(receipt["claim_epochs"].clone())
        .map_err(|_| "blocked admission has invalid epochs")?;
    let roster = crate::feeder::shadow::item_keys(&card);
    if claims.is_empty() || roster.iter().ne(claims.keys()) {
        return Err("blocked run roster does not match its claim epochs".into());
    }
    let inputs = run["blocked_inputs"]
        .as_array()
        .filter(|rows| !rows.is_empty())
        .ok_or("blocked run has no validated inputs")?;
    let snapshot = keeper.call("snapshot?fmt=json", None)?;
    let prerequisites = Prerequisites::read(&snapshot)?;
    let binding = &receipt["feeder_exec"];
    if binding["run_id"] != run_id {
        return Err("blocked run has no matching execution binding".into());
    }
    let workflow = binding["workflow_id"]
        .as_str()
        .filter(|text| !text.is_empty())
        .ok_or("blocked run has no authenticated workflow identity")?;
    let attempt = binding["attempt"]
        .as_u64()
        .filter(|attempt| *attempt > 0)
        .ok_or("blocked run has no authenticated attempt number")?;
    let tier = binding["tier"]
        .as_str()
        .filter(|text| !text.is_empty())
        .ok_or("blocked run has no admission tier")?;
    let mut blocked = BTreeSet::new();
    let mut requests = Vec::new();
    for input in inputs {
        let key = input["item_key"]
            .as_str()
            .ok_or("blocked run item missing")?;
        let epoch = claims
            .get(key)
            .ok_or("blocked item outside admitted roster")?;
        let row = prerequisites
            .member(key)
            .ok_or("blocked item missing from Keeper")?;
        if !blocked.insert(key) || row["epoch"] != *epoch {
            return Err("blocked item has a duplicate or stale epoch".into());
        }
        let owned = |row: &Value| {
            row["exec_workflow_id"] == workflow
                && row["exec_run_id"] == run_id
                && row["exec_attempt"] == attempt
        };
        if row["state"] == "parked" && owned(row) {
            continue;
        }
        if row["state"] != "claimed"
            || (!row["exec_run_id"].is_null() && !owned(row))
            || !prerequisites.parked(row).iter().any(|proof| {
                proof["reason"] != "keeper_parked"
                    && proof["owner"].is_string()
                    && proof["owner"] == input["owner"]
                    && proof["input_id"].is_string()
                    && proof["input_id"] == input["input_id"]
            })
        {
            return Err("blocked intervention is not confirmed by Keeper".into());
        }
        let tail = format!(
            "{} needs {}",
            input["owner"].as_str().unwrap_or_default(),
            input["input_id"].as_str().unwrap_or_default()
        );
        requests.push((
            key,
            json!({"card":key,"tier":tier,"exit_class":"needs_input","epoch":epoch,
            "workflow_id":workflow,"run_id":run_id,"attempt":attempt,"expected_state":"claimed",
                "check_tail":tail.chars().take(500).collect::<String>()}),
        ));
    }
    let evidence = json!({"run_id":run_id,"items":inputs});
    crate::atomic::write(
        &path.with_file_name("parked.json"),
        evidence.to_string().as_bytes(),
    )
    .map_err(|_| "cannot record blocked input evidence")?;
    for (key, request) in requests {
        keeper.call("park", Some(request.clone()))?;
        let snapshot = keeper.call("snapshot?fmt=json", None)?;
        let current = Prerequisites::read(&snapshot)?;
        if !current.member(key).is_some_and(|row| {
            row["state"] == "parked"
                && row["epoch"] == request["epoch"]
                && row["exec_workflow_id"] == request["workflow_id"]
                && row["exec_run_id"] == request["run_id"]
                && row["exec_attempt"] == request["attempt"]
        }) {
            return Err("Keeper did not confirm the parked item".into());
        }
    }
    for (key, epoch) in &claims {
        if !blocked.contains(key.as_str()) {
            match release_claim(keeper, key, *epoch) {
                Ok(()) => (),
                Err(error)
                    if matches!(
                        error.as_str(),
                        "item_refused:bad_state" | "item_refused:epoch_stale"
                    ) =>
                {
                    ()
                }
                Err(error) => return Err(error),
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[derive(Default)]
    struct Keeper {
        parked: Cell<bool>,
        epoch: Cell<u64>,
        requests: RefCell<Vec<Value>>,
    }

    impl Transport for Keeper {
        fn call(&self, verb: &str, body: Option<Value>) -> Result<Value, String> {
            match verb {
                "snapshot?fmt=json" => Ok(json!({"items":[{
                    "key":"demo:A","epoch":self.epoch.get(),
                    "state":if self.parked.get() { "parked" } else { "claimed" },
                    "prerequisites_reviewed":true,"prerequisites":[{
                        "kind":"owner_data","input_id":"measurements","owner":"fixture-owner","resolution":null
                    }],
                    "exec_workflow_id":self.parked.get().then_some("plangraph-feeder"),
                    "exec_run_id":self.parked.get().then_some("run-fixture"),
                    "exec_attempt":self.parked.get().then_some(1)
                }]})),
                "park" => {
                    self.requests.borrow_mut().push(body.unwrap());
                    self.parked.set(true);
                    Err("response lost after Keeper committed".into())
                }
                _ => panic!("unexpected request {verb}"),
            }
        }
    }

    /// Preserve the original execution fence across lost responses and later claims.
    #[test]
    fn blocked_no_diff_replays_against_the_original_park_and_never_releases_a_new_epoch() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("receipt.json");
        let status = root.path().join("status.txt");
        let keeper = Keeper::default();
        keeper.epoch.set(41);
        let card = json!({"item_key":"demo:A","writer_status_path":status});
        std::fs::write(root.path().join("card.json"), card.to_string()).unwrap();
        let receipt = json!({"run_id":"run-fixture","claim_epochs":{"demo:A":41},"feeder_exec":{
            "workflow_id":"plangraph-feeder","run_id":"run-fixture","attempt":1,"tier":"native-codex"
        }});
        let run = json!({"run_id":"run-fixture","role":"implement","status":"failed","result":"BLOCKED",
            "exit_code":7,"ended":10,"base_sha":"same-head","final_head":"same-head",
            "writer_status_path":status,"blocked_inputs":[{"item_key":"demo:A",
                "owner":"fixture-owner","input_id":"measurements"}]});
        assert_eq!(
            settle(&path, &receipt, &run, &keeper).unwrap_err(),
            "response lost after Keeper committed"
        );
        settle(&path, &receipt, &run, &keeper).unwrap();
        assert_eq!(
            keeper.requests.borrow().as_slice(),
            [json!({"card":"demo:A","epoch":41,
                "tier":"native-codex","exit_class":"needs_input","expected_state":"claimed",
                "workflow_id":"plangraph-feeder","run_id":"run-fixture","attempt":1,
                "check_tail":"fixture-owner needs measurements"
            })]
        );
        assert!(root.path().join("parked.json").is_file());
        keeper.epoch.set(42);
        assert!(settle(&path, &receipt, &run, &keeper)
            .unwrap_err()
            .contains("stale epoch"));
        assert_eq!(keeper.requests.borrow().len(), 1);
    }
}
