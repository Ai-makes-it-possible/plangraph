//! The data files of each reader, cut down to the projects given.
//! Only the fields named here are copied, so a new field of the plan reaches no reader unasked.

use super::{web_release::Files, web_source};
use crate::owner_web::{check_readers, progress};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::{collections::BTreeMap, path::Path};

const ITEM: &[&str] = &[
    "key",
    "project",
    "id",
    "title",
    "description",
    "state",
    "track",
    "priority",
    "done_criteria",
    "waits_on_operator",
    "role",
    "kind",
    "wait",
    "claimed_by",
    "operator",
    "answer",
    "note",
    "reviews",
    "created_at",
    "updated_at",
    "done_at",
];
const CHOICES: &[&str] = &["options", "default", "deadline", "blocks", "multiple"];
const EVIDENCE: &[&str] = &["kind", "at", "verified"];

type Readers = BTreeMap<String, Vec<String>>;

/// The table `[readers]` of `owner-web.toml` or of a file that holds only that table.
fn readers(path: &Path) -> Option<Readers> {
    #[derive(Deserialize)]
    struct Settings {
        #[serde(default)]
        readers: Readers,
    }
    let bytes = web_source::file(path, "readers").ok()??;
    let settings: Settings = toml::from_str(std::str::from_utf8(&bytes).ok()?).ok()?;
    check_readers(&settings.readers).ok()?;
    Some(settings.readers)
}

fn only(value: &Value, names: &[&str]) -> Map<String, Value> {
    let fields = value.as_object().into_iter().flatten();
    fields
        .filter(|(name, _)| names.contains(&name.as_str()))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

/// The entries of the list `name` that `keep` takes.
fn kept<'a>(
    file: &'a Value,
    name: &str,
    keep: impl Fn(&Value) -> bool + 'a,
) -> impl Iterator<Item = &'a Value> {
    let entries = file[name].as_array().into_iter().flatten();
    entries.filter(move |entry| keep(entry))
}

/// Whether `key` names an item of one of the projects.
fn of_item(key: &Value, given: &[String]) -> bool {
    let project = key.as_str().and_then(|key| key.split_once(':'));
    project.is_some_and(|(project, _)| given.iter().any(|one| one == project))
}

fn of_project(entry: &Value, given: &[String]) -> bool {
    given.iter().any(|one| entry["project"] == one.as_str())
}

fn item(item: &Value, given: &[String]) -> Value {
    let mut shown = only(item, ITEM);
    let on = kept(item, "depends_on", |key| of_item(key, given));
    shown.insert("depends_on".into(), on.cloned().collect());
    if item["choices"].is_object() {
        shown.insert("choices".into(), only(&item["choices"], CHOICES).into());
    }
    let evidence = kept(item, "evidence", |_| true);
    let evidence = evidence.map(|entry| Value::from(only(entry, EVIDENCE)));
    shown.insert("evidence".into(), evidence.collect());
    shown.into()
}

/// No fleet, agents, decision texts or repositories: they name other projects and hosts.
fn plan(plan: &Value, given: &[String]) -> Value {
    let items = kept(plan, "items", |item| of_project(item, given));
    let items: Vec<Value> = items.map(|one| item(one, given)).collect();
    let mut shown = only(plan, &["generated", "keeper_read_at", "head_seq"]);
    shown.insert("items".into(), items.into());
    shown.into()
}

fn groups(file: &Value, given: &[String]) -> Value {
    let copy = |name: &str, fields: &[&str], keep: &dyn Fn(&Value) -> bool| -> Vec<Value> {
        let entries = file[name].as_array().into_iter().flatten();
        entries
            .filter(|entry| keep(entry))
            .map(|entry| only(entry, fields).into())
            .collect()
    };
    let project = |entry: &Value| of_project(entry, given);
    let phases = copy(
        "phases",
        &["project", "phase", "group", "title", "same_as"],
        &project,
    );
    let used = |group: &Value| phases.iter().any(|phase| phase["group"] == group["id"]);
    json!({
        "schema": file["schema"],
        "groups": copy("groups", &["id", "name", "long_name", "order"], &used),
        "items": copy("items", &["key", "phase", "shown"], &|entry| of_item(&entry["key"], given)),
        "projects": copy(
            "projects",
            &["project", "order", "name", "hidden", "finished", "paused"],
            &project,
        ),
        "phases": phases,
    })
}

/// Copy only granted findings and project-scoped failures, with a generic shared-source failure.
fn project_progress(file: &Value, given: &[String]) -> Value {
    let findings: Vec<Value> = kept(file, "findings", |row| of_project(row, given))
        .map(|row| only(row, &["project", "since", "cause"]).into())
        .collect();
    let unread: Vec<Value> = kept(file, "unread", |row| of_project(row, given))
        .map(|row| only(row, &["project", "source"]).into())
        .collect();
    let sources = file["sources"]
        .as_array()
        .is_some_and(|sources| !sources.is_empty())
        .then_some("Project progress sources")
        .into_iter()
        .collect::<Vec<_>>();
    json!({"findings": findings, "unread": unread, "sources": sources})
}

/// Add `readers/<login>/…` for every reader of the file `path`. Returns why none was added.
pub(super) fn add(path: &Path, files: &mut Files) -> Option<&'static str> {
    let Some(readers) = readers(path) else {
        return Some("readers: no reader has data files, their settings cannot be used");
    };
    let read = |name: &str| serde_json::from_slice::<Value>(files.get(name)?).ok();
    let (whole, sorted) = (read("plan.json"), read("groups.json"));
    let progress = read(progress::FILE);
    for (login, given) in &readers {
        let mut add = |name: &str, value: Value| {
            let name = format!("readers/{login}/{name}");
            files.insert(name, value.to_string().into_bytes());
        };
        if let Some(whole) = &whole {
            add("plan.json", plan(whole, given));
        }
        if let Some(sorted) = &sorted {
            add("groups.json", groups(sorted, given));
        }
        if let Some(report) = &progress {
            add(progress::FILE, project_progress(report, given));
        }
    }
    None
}

#[cfg(test)]
#[path = "web_readers_tests.rs"]
mod tests;
