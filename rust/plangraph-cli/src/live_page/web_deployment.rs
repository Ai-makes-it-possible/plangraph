//! Publish the Keeper's deployment dispositions and their scoped totals.

use super::web_release::Files;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
enum Disposition {
    Pending,
    Deployed,
    NothingToDeploy,
    Unknown,
}

impl Disposition {
    /// Decode only the Keeper's versioned disposition. An older snapshot may omit it.
    fn read(value: &Value) -> Self {
        if value["version"].as_u64() != Some(1) {
            return Self::Unknown;
        }
        match value["disposition"].as_str() {
            Some("pending") => Self::Pending,
            Some("deployed") => Self::Deployed,
            Some("nothing_to_deploy") => Self::NothingToDeploy,
            _ => Self::Unknown,
        }
    }

    /// The public scalar excludes the Keeper's underlying duties and reason.
    fn name(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Deployed => "deployed",
            Self::NothingToDeploy => "nothing_to_deploy",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Default, Serialize)]
struct Counts {
    done: usize,
    merged: usize,
    deployed: usize,
    nothing_to_deploy: usize,
    unknown: usize,
}

impl Counts {
    /// Each done item belongs to exactly one disposition.
    fn count(&mut self, status: Disposition) {
        self.done += 1;
        match status {
            Disposition::Pending => self.merged += 1,
            Disposition::Deployed => self.deployed += 1,
            Disposition::NothingToDeploy => self.nothing_to_deploy += 1,
            Disposition::Unknown => self.unknown += 1,
        }
    }
}

#[derive(Default, Serialize)]
struct Project {
    total: Counts,
    phases: BTreeMap<String, Counts>,
}

/// Join against the same Keeper snapshot the renderer sourced. Use scoped plan rows as
/// the membership list, so other projects and private deployment details cannot enter it.
pub(super) fn add(files: &mut Files) {
    let Some(source) = files.get("plan.json").and_then(|bytes| parse(bytes)) else {
        return;
    };
    let Some(items) = source["items"].as_array() else {
        return;
    };
    let statuses: BTreeMap<_, _> = items
        .iter()
        .filter(|row| readable_state(row))
        .filter_map(|row| Some((identity(row)?, Disposition::read(&row["deployment"]))))
        .collect();
    for (name, bytes) in files.iter_mut() {
        if name != "plan.json"
            && !name.strip_prefix("readers/").is_some_and(|path| {
                path.split_once('/')
                    .is_some_and(|(_, file)| file == "plan.json")
            })
        {
            continue;
        }
        if let Some(updated) = parse(bytes).and_then(|plan| project(plan, &statuses)) {
            *bytes = updated;
        }
    }
}

/// Read a JSON data file already selected by the publisher.
fn parse(bytes: &[u8]) -> Option<Value> {
    serde_json::from_slice(bytes).ok()
}

/// Both fields must match before a source item can contribute to a reader's plan.
fn identity(row: &Value) -> Option<(&str, &str)> {
    Some((
        row["project"].as_str().filter(|name| !name.is_empty())?,
        row["key"].as_str().filter(|key| !key.is_empty())?,
    ))
}

/// Match the states the plan UI can read before choosing the last row of a key.
fn readable_state(row: &Value) -> bool {
    matches!(
        row["state"].as_str(),
        Some("open" | "claimed" | "in_review" | "done" | "cancelled")
    )
}

/// Project the dispositions onto the rows this reader actually has, one item per key.
fn project(mut plan: Value, statuses: &BTreeMap<(&str, &str), Disposition>) -> Option<Vec<u8>> {
    let rows = plan.get_mut("items")?.as_array_mut()?;
    let mut projects = BTreeMap::<String, Project>::new();
    let mut seen = std::collections::BTreeSet::new();
    for row in rows.iter_mut().rev() {
        let Some((name, key)) = identity(row) else {
            continue;
        };
        if !readable_state(row) || !seen.insert(key.to_owned()) {
            continue;
        }
        let project = projects.entry(name.to_owned()).or_default();
        let phase = row["track"]
            .as_str()
            .filter(|name| !name.is_empty())
            .unwrap_or("no phase");
        let phase = project.phases.entry(phase.to_owned()).or_default();
        if row["state"] != "done" {
            continue;
        }
        let status = statuses
            .get(&(name, key))
            .copied()
            .unwrap_or(Disposition::Unknown);
        project.total.count(status);
        phase.count(status);
        row["deployment_status"] = Value::String(status.name().into());
    }
    if projects.is_empty() {
        return None;
    }
    plan["deployment_progress"] = serde_json::to_value(projects).ok()?;
    serde_json::to_vec(&plan).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    /// The four dispositions partition done items, and reader output is computed within its plan.
    #[test]
    fn scoped_deployment_progress_partitions_done() {
        let row = |id: &str, state: &str, disposition: &str| {
            json!({"key": format!("orchard:{id}"), "project":"orchard", "track":"PLAN",
                "state": state, "deployment": {"version":1,"disposition":disposition,"close_seq":9,
                "duties":[{"host":"internal-fixture"}]}})
        };
        let owner = json!({"items":[
            row("A", "done", "pending"), row("B", "done", "deployed"),
            row("C", "done", "nothing_to_deploy"), row("D", "done", "unknown"),
            row("E", "claimed", "deployed"),
            {"key":"garden:X","project":"garden","track":null,"state":"done"},
            {"key":"garden:Y","project":"garden","track":null,"state":"cancelled"},
        ]});
        let mut files = Files::from([("plan.json".into(), owner.to_string().into_bytes())]);
        let root = tempfile::tempdir().unwrap();
        let readers = root.path().join("readers.toml");
        std::fs::write(&readers, "[readers]\nfixture = [\"orchard\"]\n").unwrap();
        assert_eq!(super::super::web_readers::add(&readers, &mut files), None);
        add(&mut files);
        let read = |name: &str| serde_json::from_slice::<Value>(&files[name]).unwrap();
        let owner = read("plan.json");
        let reader = read("readers/fixture/plan.json");
        let expected = json!({"done":4,"merged":1,"deployed":1,"nothing_to_deploy":1,"unknown":1});
        for plan in [&owner, &reader] {
            let orchard = &plan["deployment_progress"]["orchard"];
            assert_eq!(orchard["total"], expected);
            assert_eq!(orchard["phases"]["PLAN"], expected);
            assert_eq!(plan["items"][0]["deployment_status"], "pending");
            assert_eq!(plan["items"][1]["deployment_status"], "deployed");
            assert_eq!(plan["items"][2]["deployment_status"], "nothing_to_deploy");
            assert_eq!(plan["items"][3]["deployment_status"], "unknown");
            assert!(plan["items"][4].get("deployment_status").is_none());
            let counts = orchard["total"].as_object().unwrap();
            assert_eq!(
                counts["done"].as_u64().unwrap(),
                ["merged", "deployed", "nothing_to_deploy", "unknown"]
                    .iter()
                    .map(|name| counts[*name].as_u64().unwrap())
                    .sum::<u64>()
            );
        }
        let absent = json!({"done":1,"merged":0,"deployed":0,"nothing_to_deploy":0,"unknown":1});
        assert_eq!(
            owner["deployment_progress"]["garden"]["phases"]["no phase"],
            absent
        );
        assert!(reader["deployment_progress"].get("garden").is_none());
        assert!(!reader.to_string().contains("internal-fixture"));
    }
}
