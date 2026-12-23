//! Write the missing done points of a landed part into its item's note.
//!
//! The Store notes each merged part of an open item. This wrapper adds, in a second idempotent
//! write, the points that the part's proof file marks as missing.

use super::{
    batch::{invoke, method},
    MethodDef, Object, Python, Raw, Result,
};
use pg_worker_core::done_proofs;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::Path;

static NOTE: MethodDef = method(c"note_missing_points", note);
const NAME: &str = "_note_merged_parts";

#[derive(Deserialize)]
struct Part {
    key: String,
    project: String,
    pr: Option<u64>,
    merge_sha: String,
}

/// Wrap the Store class once, so the live store and every detached close view add the points.
pub(super) fn install(py: &Python) -> Result<()> {
    let store = py.module("plangraph.keeper.store")?.attr("Store")?;
    if store
        .attr("__dict__")?
        .method("__contains__", &[&py.text(NAME)?])?
        .truth()?
    {
        return Ok(());
    }
    let wrapper = py.scoped_callable(&NOTE, &store.attr(NAME)?)?;
    let descriptor = py
        .module("functools")?
        .method("partialmethod", &[&wrapper])?;
    store.set(NAME, &descriptor)
}

/// Arguments: store, principal, item, parts, indexes, now.
unsafe extern "C" fn note(original: Raw, arguments: Raw) -> Raw {
    invoke(original, arguments, |py, original, args| {
        let Some(done) = original.forward_preserving_error(&args, || Ok(()))? else {
            return Ok(None);
        };
        let lines = missing_lines(py, &args.tuple_at(0)?, &args.tuple_at(3)?)?;
        if !lines.is_empty() {
            let store = args.tuple_at(0)?;
            if transaction(py, &store, || write(py, &args, &lines))?.is_none() {
                return Ok(None);
            }
        }
        Ok(Some(done))
    })
}

/// One line per missing point of each part's proof file at its merge.
fn missing_lines(py: &Python, store: &Object<'_>, parts: &Object<'_>) -> Result<Vec<String>> {
    let parts: Vec<Part> = parts.decode_json()?;
    let git = store.method("_adapter", &[&py.text("git")?])?;
    let mut lines = Vec::new();
    for part in parts {
        let repo = git.method("repo_path", &[&py.text(&part.project)?])?;
        let repo = py.decode(&py.module("builtins")?.method("str", &[&repo])?)?;
        let pr = part.pr.map_or("?".to_owned(), |pr| pr.to_string());
        lines.extend(
            done_proofs::missing(Path::new(&repo), &part.merge_sha, &part.key)
                .into_iter()
                .map(|point| format!("Missing after PR #{pr}: {point}")),
        );
    }
    Ok(lines)
}

/// Run `work` in one Store write transaction; `None` leaves a Python refusal set.
pub(super) fn transaction<'py>(
    py: &'py Python,
    store: &Object<'py>,
    work: impl FnOnce() -> Result<Option<()>>,
) -> Result<Option<()>> {
    let none = py.module("builtins")?.attr("None")?;
    let abort = py.module("builtins")?.attr("RuntimeError")?;
    let fallback = py.arguments(&[&abort, &abort.call(&[], &[])?, &none])?;
    let transaction = store.method("_write", &[])?;
    let exit = transaction.attr("__exit__")?;
    if transaction
        .attr("__enter__")?
        .call_preserving_error(&[], || Ok(()))?
        .is_none()
    {
        return Ok(None);
    }
    match work() {
        Ok(Some(())) => Ok(exit
            .call_preserving_error(&[&none, &none, &none], || Ok(()))?
            .map(|_| ())),
        Ok(None) => py.unwind_error(&exit, &fallback).map(|_| None),
        Err(error) => {
            py.rollback(&exit, &fallback);
            Err(error)
        }
    }
}

/// Append the lines that the item's note does not hold yet, guarded on its state and epoch.
pub(super) fn append_note<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    item: &Value,
    lines: &[String],
    now: &Object<'py>,
) -> Result<Option<()>> {
    let existing = item["note"].as_str().unwrap_or_default().trim_end();
    let added: Vec<&str> = lines
        .iter()
        .map(String::as_str)
        .filter(|line| !existing.lines().any(|held| held == *line))
        .collect();
    if added.is_empty() {
        return Ok(Some(()));
    }
    let note = [existing]
        .into_iter()
        .chain(added)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    let key = item["key"].as_str().ok_or("item note without a key")?;
    let key_object = py.text(key)?;
    let updated: Value = store.method("_iso", &[now])?.decode_json()?;
    let sql =
        py.text("UPDATE items SET note=?, updated_at=? WHERE key=? AND epoch=? AND state=?")?;
    let values = py.json(&json!([note, updated, key, item["epoch"], item["state"]]))?;
    let cursor = store.attr("conn")?.method("execute", &[&sql, &values])?;
    let state = py.json(&item["state"])?;
    let epoch = py.json(&item["epoch"])?;
    if store
        .attr("_race_guard")?
        .call_preserving_error(&[&cursor, &key_object, &state, &epoch], || Ok(()))?
        .is_none()
    {
        return Ok(None);
    }
    let action = py.text("item_defined")?;
    let change = py.json(&json!({"note":note}))?;
    Ok(store
        .attr("_append")?
        .call_preserving_error(&[principal, &key_object, &action, &change, now], || Ok(()))?
        .map(|_| ()))
}

/// Note the lines on the scanned item, unless it moved on since the scan.
fn write<'py>(py: &'py Python, args: &Object<'py>, lines: &[String]) -> Result<Option<()>> {
    let store = args.tuple_at(0)?;
    let scanned: Value = args.tuple_at(2)?.decode_json()?;
    let key = scanned["key"].as_str().ok_or("part note without a key")?;
    let Some(item) = store
        .attr("_get_or_refuse")?
        .call_preserving_error(&[&py.text(key)?], || Ok(()))?
    else {
        return Ok(None);
    };
    let item: Value = item.decode_json()?;
    let states: Vec<String> = store.attr("AUTO_STATES")?.decode_json()?;
    let open = states
        .iter()
        .any(|state| item["state"].as_str() == Some(state));
    if !open || item["epoch"] != scanned["epoch"] {
        return Ok(Some(()));
    }
    append_note(
        py,
        &store,
        &args.tuple_at(1)?,
        &item,
        lines,
        &args.tuple_at(5)?,
    )
}

/// Drive the Store's own part note on the server that `ready` has wrapped.
#[cfg(test)]
pub(in super::super) fn exercise_missing_points(py: &Python) {
    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let output = pg_worker_core::git_test_support::command(dir.path())
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-qb", "main"]);
    std::fs::create_dir(dir.path().join("done.d")).unwrap();
    std::fs::write(
        dir.path().join("done.d/P.toml"),
        "item = \"demo:P\"\n\
         [[point]]\ntext = \"first holds\"\nstate = \"proved\"\nproof = \"a.rs::t\"\n\
         [[point]]\ntext = \"second holds\"\nstate = \"missing\"\n",
    )
    .unwrap();
    git(&["add", "done.d"]);
    git(&["commit", "-qm", "part"]);
    let sha = git(&["rev-parse", "HEAD"]);

    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    fn returns<'py>(mock: &Object<'py>, value: &Object<'py>) -> Object<'py> {
        mock.call(&[], &[("return_value", value)]).unwrap()
    }
    let class = py
        .module("plangraph.keeper.store")
        .unwrap()
        .attr("Store")
        .unwrap();
    let store = py
        .module("builtins")
        .unwrap()
        .attr("object")
        .unwrap()
        .method("__new__", &[&class])
        .unwrap();
    let adapter = mock.call(&[], &[]).unwrap();
    let repo = py.text(dir.path().to_str().unwrap()).unwrap();
    adapter.set("repo_path", &returns(&mock, &repo)).unwrap();
    adapter
        .set("ref_commit", &returns(&mock, &py.text(&sha).unwrap()))
        .unwrap();
    let context = py
        .module("contextlib")
        .unwrap()
        .attr("nullcontext")
        .unwrap();
    let item = py
        .json(&json!({"key":"demo:P","epoch":1,"state":"open","note":""}))
        .unwrap();
    let append = mock.call(&[], &[]).unwrap();
    for (name, value) in [
        ("_adapter", returns(&mock, &adapter)),
        ("_write", context),
        ("_get_or_refuse", returns(&mock, &item)),
        ("_assert_unlocked", mock.call(&[], &[]).unwrap()),
        ("conn", mock.call(&[], &[]).unwrap()),
        ("_race_guard", mock.call(&[], &[]).unwrap()),
        ("_iso", returns(&mock, &py.text("now").unwrap())),
    ] {
        store.set(name, &value).unwrap();
    }
    store.set("_append", &append).unwrap();
    let parts = py
        .json(&json!([{"key":"demo:P","project":"demo","pr":7,"merge_sha":sha}]))
        .unwrap();
    let indexes = py
        .json(&json!({"demo":{"ref":"main","target":sha}}))
        .unwrap();
    let principal = py.text("system").unwrap();
    store
        .method(
            NAME,
            &[&principal, &item, &parts, &indexes, &py.int(0).unwrap()],
        )
        .unwrap();
    let last = append
        .attr("call_args")
        .unwrap()
        .attr("args")
        .unwrap()
        .tuple_at(3)
        .unwrap()
        .decode_json::<Value>()
        .unwrap();
    assert_eq!(last["note"], "Missing after PR #7: second holds", "{last}");
    assert_eq!(
        append
            .attr("call_count")
            .unwrap()
            .decode_json::<u64>()
            .unwrap(),
        2
    );
}
