//! Present the feeder's project findings in the existing Now view.
mod sources;

use crate::feeder::no_progress::{record, Alarm};
use crate::feeder::Env;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub(crate) const FILE: &str = "project-progress.json";

/// Sample the existing page inputs and update the private no-progress record.
pub(crate) fn publish(state: &Path, env: &Env, files: &mut BTreeMap<String, Vec<u8>>) {
    let now = chrono::Utc::now().timestamp();
    let decode = |name| {
        files
            .get(name)
            .and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok())
    };
    let plan = decode("plan.json");
    let groups = decode("groups.json");
    let agents = decode("agents.json");
    let sources::Projects {
        readings,
        inventory_readable,
        mut unread,
        unread_projects,
        unknown_writer_projects,
    } = sources::read(env, plan.as_ref(), groups.as_ref(), agents.as_ref(), now);
    // Only a readable plan and group list can show that a project has left the page.
    let mut alarms = if inventory_readable {
        record(state, now, &readings).unwrap_or_else(|_| {
            unread.insert("project standstill record".into());
            Vec::new()
        })
    } else {
        Vec::new()
    };
    if unknown_writer_projects > 0 {
        alarms.retain(|alarm| alarm.cause != crate::feeder::no_progress::Cause::NoSession);
        unread.insert(format!(
            "Active writers with project not known: {unknown_writer_projects}"
        ));
    }
    write_data(files, &alarms, &unread, &unread_projects);
}

/// Publish the findings and their reading failures without editing the shared HTML.
fn write_data(
    files: &mut BTreeMap<String, Vec<u8>>,
    alarms: &[Alarm],
    unread: &BTreeSet<String>,
    unread_projects: &BTreeSet<(String, &'static str)>,
) {
    let findings: Vec<Value> = alarms.iter().map(|alarm| {
        json!({"project": alarm.project, "since": alarm.since, "cause": alarm.cause.words()})
    }).collect();
    let unread_projects: Vec<Value> = unread_projects
        .iter()
        .map(|(project, source)| json!({"project": project, "source": source}))
        .collect();
    let data = json!({"findings": findings, "unread": unread_projects, "sources": unread});
    files.insert(FILE.into(), data.to_string().into_bytes());
}

#[cfg(test)]
mod tests;
