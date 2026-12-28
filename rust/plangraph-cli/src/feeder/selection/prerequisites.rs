//! Shared Keeper prerequisite rules and feeder selection coverage.
pub(in crate::feeder) use pg_worker_core::feeder::prerequisites::Prerequisites;
#[cfg(test)]
use serde_json::json;

/// Selection retains only free items and reports both owner and dependency holds.
#[test]
fn prepare_ready_parks_owner_input_and_open_dependency() {
    let mut ready = json!({"items":[
        {"key":"demo:A","updated_at":"current","prerequisites_reviewed":true,"prerequisites":[]},
        {"key":"demo:B","updated_at":"current","prerequisites_reviewed":true,"prerequisites":[
            {"kind":"owner_data","input_id":"measurements","owner":"input-owner","resolution":null}]},
        {"key":"demo:C","updated_at":"current","prerequisites_reviewed":true,"prerequisites":[]}
    ]});
    let mut snapshot = ready.clone();
    snapshot["items"][0]["depends_on"] = json!(["demo:OWNER"]);
    snapshot["items"]
        .as_array_mut()
        .unwrap()
        .push(json!({"key":"demo:OWNER","state":"open","operator":true,"owner":"decision-owner"}));
    let parked = super::prepare_prerequisites(&mut ready, &snapshot, "demo").unwrap();
    assert_eq!(ready["items"].as_array().unwrap().len(), 1);
    assert_eq!(ready["items"][0]["key"], "demo:C");
    assert_eq!(parked[0]["input_id"], "demo:OWNER");
    assert_eq!(parked[0]["owner"], "decision-owner");
    assert_eq!(parked[1]["input_id"], "measurements");
    assert_eq!(parked[1]["owner"], "input-owner");
    snapshot["items"][3]["state"] = json!("done");
    snapshot["items"][1]["prerequisites"][0]["resolution"] = json!("verified-record");
    let mut ready = snapshot.clone();
    ready["items"].as_array_mut().unwrap().pop();
    assert!(super::prepare_prerequisites(&mut ready, &snapshot, "demo")
        .unwrap()
        .is_empty());
    snapshot["items"].as_array_mut().unwrap().pop();
    let parked = super::prepare_prerequisites(&mut ready, &snapshot, "demo").unwrap();
    assert_eq!(parked[0]["reason"], "prerequisite_authority_missing");
    assert!(parked[0]["owner"].is_null());
}

/// Keeper keeps needs-input items out of ready, so the feeder must report them from snapshot.
#[test]
fn needs_input_from_snapshot_is_still_reported_as_parked() {
    let mut ready = json!({"items":[{"key":"demo:FREE","state":"open"}]});
    let snapshot = json!({"items":[{"key":"demo:FREE","state":"open"},
        {"key":"demo:WAIT","state":"needs_input","owner":"fixture-owner"}]});
    let parked = super::prepare_prerequisites(&mut ready, &snapshot, "demo").unwrap();
    assert_eq!(ready["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        parked,
        vec![json!({"item_key":"demo:WAIT",
        "input_id":"demo:WAIT","owner":"fixture-owner","reason":"keeper_parked"})]
    );
}
