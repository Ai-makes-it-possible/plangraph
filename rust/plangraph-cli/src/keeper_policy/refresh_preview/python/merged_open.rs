//! List when each merged, unclosed item reached main, for the oversight alarm.
use super::{
    delivery::{delivers, landing_classes},
    Object, Python, Result,
};
use crate::keeper_policy::merge_refresh::CloseScan;
use chrono::{DateTime, FixedOffset};
use serde_json::{json, Value};

/// The earliest landing of one item: its time, pull request and the time as written.
type Landing = (DateTime<FixedOffset>, Option<u64>, String);

/// Add `merged_open` and `merged_open_unread` to a watched preview, from its pinned index.
pub(in crate::keeper_policy::refresh_preview) fn annotate<'py>(
    py: &'py Python,
    view: &Object<'py>,
    reply: &Object<'py>,
) -> Result<()> {
    let mut rows = Vec::new();
    // A repository the report could not read hides its items: its name is a gap too.
    let mut unread: Vec<String> = reply
        .method(
            "get",
            &[&py.text("unread_projects")?, &py.json(&json!([]))?],
        )?
        .decode_json()?;
    for list in ["would_close", "listed"] {
        let entries = reply.method("__getitem__", &[&py.text(list)?])?;
        for row in entries.decode_json::<Vec<Value>>()? {
            let key = row["key"].as_str().ok_or("Keeper preview row has no key")?;
            match landing(py, view, key) {
                Ok(Some((_, pr, at))) => {
                    rows.push(json!({"key":key, "pr":pr, "merged_at":at}));
                }
                Ok(None) => {}
                Err(_) => unread.push(key.to_owned()),
            }
        }
    }
    for (name, value) in [
        ("merged_open", json!(rows)),
        ("merged_open_unread", json!(unread)),
    ] {
        reply.method("__setitem__", &[&py.text(name)?, &py.json(&value)?])?;
    }
    Ok(())
}

/// The first landing on main that delivers `key` whole; unread evidence is an error.
fn landing<'py>(py: &'py Python, view: &Object<'py>, key: &str) -> Result<Option<Landing>> {
    let builtins = py.module("builtins")?;
    let none = builtins.attr("None")?;
    let yes = builtins.attr("True")?;
    let name = py.text(key)?;
    let item = view.method("_get_or_refuse", &[&name])?;
    let home = py.decode(&item.method("__getitem__", &[&py.text("project")?])?)?;
    let projects = repositories(py, view, &item, &home)?;
    let warmed = view.attr("_warmed")?;
    let indexed = py
        .module("plangraph.keeper.context_sources")?
        .attr("indexed_work")?;
    let mut first: Option<Landing> = None;
    for project in projects {
        let local = project == home;
        let project = py.text(&project)?;
        if !warmed.method("__contains__", &[&project])?.truth()? {
            return Err("repository is not warm".into());
        }
        let index = warmed.method("get", &[&project])?;
        if !index.truth()? {
            continue;
        }
        let work = indexed.call(
            &[&index, &name],
            &[("limit", &none), ("trailers_only", &yes)],
        )?;
        let commits = work.method("__getitem__", &[&py.text("commits")?])?;
        if commits.value == none.value {
            return Err("merge index is stale".into());
        }
        let classes = landing_classes(py, &index)?;
        let count = commits.method("__len__", &[])?.decode_json::<usize>()?;
        for position in 0..count {
            let commit = commits.method("__getitem__", &[&py.int(position as _)?])?;
            match delivers(py, &classes, &commit.decode_json()?, key, local)? {
                Some(true) => {}
                Some(false) => continue,
                None => return Err("landing diff is unread".into()),
            }
            let proof = view.method("_commit_landing", &[&project, &commit])?;
            let at: String = proof.tuple_at(2)?.decode_json()?;
            let time = DateTime::parse_from_rfc3339(&at).map_err(|error| error.to_string())?;
            if first.as_ref().is_none_or(|(prior, ..)| time < *prior) {
                first = Some((time, proof.tuple_at(0)?.decode_json()?, at));
            }
        }
    }
    Ok(first)
}

/// The repositories the close reads: the item's `Merge-Repo`, else its scan list.
fn repositories<'py>(
    py: &'py Python,
    view: &Object<'py>,
    item: &Object<'py>,
    home: &str,
) -> Result<Vec<String>> {
    let selected = view.method("_merge_repository", &[item])?;
    let hinted = py.decode(&selected.tuple_at(0)?)?;
    if hinted != home || selected.tuple_at(1)?.truth()? {
        return Ok(vec![hinted]);
    }
    let projects = view.method("_scan_projects", &[item])?;
    let projects = py.module("builtins")?.method("list", &[&projects])?;
    let errors: Value = view
        .attr_or_none("_merge_scan_errors")?
        .decode_json::<Option<Value>>()?
        .unwrap_or_else(|| json!({}));
    let scan: CloseScan = serde_json::from_value(json!({
        "home": home,
        "projects": projects.decode_json::<Vec<String>>()?,
        "scan_errors": errors,
    }))
    .map_err(|error| error.to_string())?;
    Ok(scan.projects())
}
