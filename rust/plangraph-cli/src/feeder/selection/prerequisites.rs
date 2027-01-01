//! Structured Keeper prerequisites at every feeder admission boundary.
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub(in crate::feeder) struct Prerequisites<'a> {
    rows: BTreeMap<&'a str, &'a Value>,
    reviewed_contract: bool,
}

impl<'a> Prerequisites<'a> {
    /// Index the committed Keeper snapshot and detect a published structured contract.
    pub(in crate::feeder) fn read(snapshot: &'a Value) -> Result<Self, String> {
        let items = snapshot["items"]
            .as_array()
            .ok_or("Keeper snapshot missing items")?;
        let rows: BTreeMap<_, _> = items
            .iter()
            .filter_map(|row| row["key"].as_str().map(|key| (key, row)))
            .collect();
        if rows.len() != items.len() {
            return Err("Keeper snapshot has missing or duplicate item keys".into());
        }
        let reviewed_contract = rows
            .values()
            .any(|row| row.get("prerequisites_reviewed").is_some());
        Ok(Self {
            rows,
            reviewed_contract,
        })
    }

    /// Find a member's authoritative row for a live or explicit batch check.
    pub(in crate::feeder) fn member(&self, key: &str) -> Option<&'a Value> {
        self.rows.get(key).copied()
    }

    /// Report each missing input using the committed owner and input identifiers.
    pub(in crate::feeder) fn parked(&self, item: &Value) -> Vec<Value> {
        let key = &item["key"];
        let park = |input: &Value, owner: &Value, reason: &str| json!({"item_key":key,"input_id":input,"owner":owner,"reason":reason});
        let authority = || park(key, &Value::Null, "prerequisite_authority_missing");
        if keeper_parked(item) {
            return vec![park(key, &item["owner"], "keeper_parked")];
        }
        let mut blocked = Vec::new();
        if let Some(deps) = item.get("depends_on") {
            if let Some(deps) = deps.as_array() {
                for input in deps {
                    let dependency = input.as_str().and_then(|id| self.member(id));
                    match dependency {
                        Some(row) if row["state"] == "done" => (),
                        // An open or claimed predecessor is a plain open dependency, owner or not.
                        Some(row) => {
                            blocked.push(park(input, &row["owner"], "dependency_open"));
                        }
                        None => blocked.push(park(
                            input,
                            &Value::Null,
                            "prerequisite_authority_missing",
                        )),
                    }
                }
            } else {
                blocked.push(authority());
            }
        }
        if self.reviewed_contract
            || item.get("prerequisites_reviewed").is_some()
            || item.get("prerequisites").is_some()
        {
            if let (true, Some(inputs)) = (
                item["prerequisites_reviewed"] == true,
                item["prerequisites"].as_array(),
            ) {
                for input in inputs {
                    if !matches!(
                        input["kind"].as_str(),
                        Some("owner_data" | "decision" | "dependency")
                    ) || !nonempty(&input["input_id"])
                        || !nonempty(&input["owner"])
                        || input.get("resolution").is_none()
                    {
                        blocked.push(authority());
                    } else if !nonempty(&input["resolution"]) {
                        blocked.push(park(
                            &input["input_id"],
                            &input["owner"],
                            "prerequisite_unresolved",
                        ));
                    }
                }
            } else {
                blocked.push(authority());
            }
        }
        blocked
    }

    /// Use the snapshot revision for selection and expose rows that Keeper already filtered out.
    pub(in crate::feeder) fn filter(&self, ready: &mut Value, project: &str) -> Vec<Value> {
        let Some(items) = ready["items"].as_array_mut() else {
            return Vec::new();
        };
        let mut parked = Vec::new();
        let ready_keys: std::collections::BTreeSet<_> = items
            .iter()
            .filter_map(|row| row["key"].as_str().map(str::to_owned))
            .collect();
        items.retain(|row| {
            let snapshot = row["key"].as_str().and_then(|key| self.member(key));
            let mut missing = if self.reviewed_contract
                && snapshot.is_none_or(|snapshot| {
                    !nonempty(&row["updated_at"])
                        || snapshot["updated_at"] != row["updated_at"]
                        || snapshot["prerequisites_reviewed"] != row["prerequisites_reviewed"]
                        || snapshot["prerequisites"] != row["prerequisites"]
                }) {
                vec![
                    json!({"item_key":row["key"],"input_id":row["key"],"owner":null,
                    "reason":"prerequisite_revision_unavailable"}),
                ]
            } else {
                self.parked(snapshot.unwrap_or(row))
            };
            let keep = missing.is_empty();
            parked.append(&mut missing);
            keep
        });
        for (key, row) in &self.rows {
            if key
                .split_once(':')
                .is_some_and(|(scope, _)| scope == project)
                && !ready_keys.contains(*key)
                && (row["state"] == "open" || keeper_parked(row))
            {
                parked.extend(self.parked(row));
            }
        }
        parked
    }
}

/// Recognize authoritative parked states and older explicit hold markers.
fn keeper_parked(row: &Value) -> bool {
    matches!(row["state"].as_str(), Some("parked" | "needs_input"))
        || row["exit_class"] == "needs_input"
}

/// Test whether the authoritative record has a usable identifier.
fn nonempty(value: &Value) -> bool {
    value.as_str().is_some_and(|text| !text.trim().is_empty())
}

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

/// A predecessor without an owner field is an open dependency, not a missing authority.
#[test]
fn open_predecessor_without_owner_is_a_dependency_not_missing_authority() {
    let snapshot = json!({"items":[
        {"key":"demo:A","state":"open","depends_on":["demo:OPEN","demo:CLAIMED","demo:GONE"]},
        {"key":"demo:OPEN","state":"open"},
        {"key":"demo:CLAIMED","state":"claimed","owner":""}]});
    let parked = super::Prerequisites::read(&snapshot)
        .unwrap()
        .parked(&snapshot["items"][0]);
    let reasons: Vec<_> = parked
        .iter()
        .map(|p| p["reason"].as_str().unwrap())
        .collect();
    assert_eq!(
        reasons,
        [
            "dependency_open",
            "dependency_open",
            "prerequisite_authority_missing"
        ]
    );
    assert!(parked[0]["owner"].is_null());
}
