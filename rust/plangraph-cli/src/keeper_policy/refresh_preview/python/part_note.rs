//! Write the unproved done points of a landed part into its item's note.
//!
//! The Store notes each merged part of an open item. This wrapper adds, in the same transaction,
//! the points that the part's merge holds no valid proof for.

use super::super::observations::timeout;
use super::{
    batch::{invoke, method},
    delivery::refused,
    MethodDef, Object, Python, Raw, Result,
};
use pg_worker_core::done_proofs;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    path::Path,
    time::{Duration, Instant},
};

static NOTE: MethodDef = method(c"note_missing_points", note);
static CLOSE: MethodDef = method(c"note_refused_parts", close_run);
const NAME: &str = "_note_merged_parts";
const CLOSE_RUN: &str = "_close_merged_auto_run";
/// The longest one note reads proofs, within what the scan has left.
const PROOF_SECONDS: f64 = 10.0;

#[derive(Deserialize)]
struct Part {
    key: String,
    project: String,
    pr: Option<u64>,
    merge_sha: String,
}

/// Wrap the Store class once, so the live store and every detached close view add the points.
pub(super) fn install(py: &Python) -> Result<()> {
    wrap(py, NAME, &NOTE)?;
    wrap(py, CLOSE_RUN, &CLOSE)
}

/// Replace one method of the Store class by a callback that receives the original, once.
pub(super) fn wrap(py: &Python, name: &str, callback: &'static MethodDef) -> Result<()> {
    let store = py.module("plangraph.keeper.store")?.attr("Store")?;
    if store
        .attr("__dict__")?
        .method("__contains__", &[&py.text(name)?])?
        .truth()?
    {
        return Ok(());
    }
    let wrapper = py.scoped_callable(callback, &store.attr(name)?)?;
    let descriptor = py.module("functools")?.attr("partialmethod")?;
    store.set(name, &descriptor.call(&[&wrapper], &[])?)
}

/// Arguments: store, principal, item, parts, indexes, now.
unsafe extern "C" fn note(original: Raw, arguments: Raw) -> Raw {
    invoke(original, arguments, |py, original, args| {
        let store = args.tuple_at(0)?;
        // Git is read before the transaction, never while it is open.
        let Some(lines) = missing_lines(py, &store, &args.tuple_at(2)?, &args.tuple_at(3)?)? else {
            return Ok(None);
        };
        if lines.is_empty() {
            return original.forward_preserving_error(&args, || Ok(()));
        }
        // The Store's own note and the missing points commit together or not at all.
        if transaction(py, &store, || {
            // A set `_batch` makes the Store's own write block join this transaction.
            let batch = store.attr("_batch")?;
            store.set("_batch", &py.dict()?)?;
            let noted = original.forward_preserving_error(&args, || store.set("_batch", &batch))?;
            match noted {
                Some(_) => write(py, &args, &lines),
                None => Ok(None),
            }
        })?
        .is_none()
        {
            return Ok(None);
        }
        py.module("builtins")?.attr("None").map(Some)
    })
}

/// One line per point that a part's merge holds no valid proof for.
///
/// `None` leaves a refusal set: an unreadable repository is never read as "nothing is missing".
fn missing_lines(
    py: &Python,
    store: &Object<'_>,
    item: &Object<'_>,
    parts: &Object<'_>,
) -> Result<Option<Vec<String>>> {
    let item: Value = item.decode_json()?;
    let done = done_proofs::points(item["done_criteria"].as_str().unwrap_or_default());
    let parts: Vec<Part> = parts.decode_json()?;
    let git = store.method("_adapter", &[&py.text("git")?])?;
    let until = Instant::now() + Duration::from_secs_f64(timeout(py, PROOF_SECONDS)?.max(0.0));
    let mut lines = Vec::new();
    for part in parts {
        let repo = git.method("repo_path", &[&py.text(&part.project)?])?;
        let repo = py.decode(&py.module("builtins")?.method("str", &[&repo])?)?;
        let repo = Path::new(&repo);
        let unproved = py.native(|| -> std::result::Result<Vec<String>, String> {
            if !done_proofs::adopted(repo, &format!("{}^1", part.merge_sha), until)? {
                return Ok(Vec::new());
            }
            Ok(done_proofs::read(repo, &part.merge_sha, &part.key, until)?.unproved(&done))
        });
        let unproved = match unproved {
            Ok(unproved) => unproved,
            Err(error) => {
                let reason = format!("part proof unavailable: {error}");
                return refused(py, "evidence_unverified", &reason).map(|_| None);
            }
        };
        let pr = part.pr.map_or("?".to_owned(), |pr| pr.to_string());
        lines.extend(
            unproved
                .into_iter()
                .map(|point| format!("Missing after PR #{pr}: {point}")),
        );
    }
    Ok(Some(lines))
}

/// Arguments: store, principal, project, require_seats, apply, now, repos_only, limit, after.
///
/// The Store notes parts only without a whole delivery. An item whose close was refused stays
/// open, so its later parts are noted here.
unsafe extern "C" fn close_run(original: Raw, arguments: Raw) -> Raw {
    invoke(original, arguments, |py, original, args| {
        let Some(result) = original.forward_preserving_error(&args, || Ok(()))? else {
            return Ok(None);
        };
        if !args.tuple_at(4)?.truth()? {
            return Ok(Some(result));
        }
        let listed = result.method("get", &[&py.text("listed")?, &py.json(&json!([]))?])?;
        for row in listed.decode_json::<Vec<Value>>()? {
            let Some(key) = row["key"].as_str() else {
                continue;
            };
            if note_listed(py, &args, key)?.is_none() {
                return Ok(None);
            }
        }
        Ok(Some(result))
    })
}

/// Note the warmed parts of one item that the close run left open.
fn note_listed(py: &Python, args: &Object<'_>, key: &str) -> Result<Option<()>> {
    let store = args.tuple_at(0)?;
    let Some(item) = store
        .attr("_get_or_refuse")?
        .call_preserving_error(&[&py.text(key)?], || Ok(()))?
    else {
        return Ok(None);
    };
    let warmed = store
        .attr("__dict__")?
        .method("get", &[&py.text("_warmed")?, &py.dict()?])?;
    // A refusal (locked, moved on, unreadable) waits for the next run; anything else goes up.
    // The class is read first: no module is imported while an exception is pending.
    let refusal = py.module("plangraph.keeper.errors")?.attr("Refused")?;
    let waits = || {
        if unsafe { (py.0.error_matches)(refusal.value) } == 0 {
            return None;
        }
        py.clear_exception();
        Some(())
    };
    // As in the close run, a `Merge-Repo` line names the only repository that delivers the item.
    let Some(named) = store
        .attr("_merge_repository")?
        .call_preserving_error(&[&item], || Ok(()))?
    else {
        return Ok(waits());
    };
    let (project, revision): (Value, Value) = named.decode_json()?;
    let own: Value = item.decode_json()?;
    let projects: Vec<String> = match project.as_str() {
        Some(named) if project != own["project"] || !revision.is_null() => vec![named.to_owned()],
        _ => store.method("_scan_projects", &[&item])?.decode_json()?,
    };
    let indexed = py
        .module("plangraph.keeper.context_sources")?
        .attr("indexed_parts")?;
    let mut parts = Vec::new();
    for project in projects {
        let index = warmed.method("get", &[&py.text(&project)?])?;
        if !index.truth()? {
            continue;
        }
        let found: Vec<Value> = indexed
            .call(&[&index, &py.text(key)?], &[])?
            .decode_json()?;
        parts.extend(found.into_iter().map(
            |part| json!({"key":key,"project":project,"pr":part["pr"],"merge_sha":part["sha"]}),
        ));
    }
    if parts.is_empty() {
        return Ok(Some(()));
    }
    let noted = store.attr(NAME)?.call_preserving_error(
        &[
            &args.tuple_at(1)?,
            &item,
            &py.json(&Value::Array(parts))?,
            &warmed,
            &args.tuple_at(5)?,
        ],
        || Ok(()),
    )?;
    Ok(noted.map(|_| ()).or_else(waits))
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
    // An edit of the done text keeps the epoch, so the lines may name points that are gone.
    if item["done_criteria"] != scanned["done_criteria"] {
        return refused(
            py,
            "conflict",
            "the done text changed under the transaction",
        )
        .map(|refusal| refusal.map(|_| ()));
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

/// Drive the Store's own part note and close run on the server that `ready` has wrapped.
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
    // The landing's first parent has adopted the rule, as a real base does.
    std::fs::create_dir_all(dir.path().join("done.d/demo")).unwrap();
    std::fs::write(dir.path().join("done.d/README.md"), "proofs\n").unwrap();
    git(&["add", "done.d"]);
    git(&["commit", "-qm", "base"]);
    std::fs::write(dir.path().join("a.rs"), "fn t() {}\n").unwrap();
    std::fs::write(
        dir.path().join("done.d/demo/P.toml"),
        "item = \"demo:P\"\n\
         [[point]]\ntext = \"first holds\"\nstate = \"proved\"\nproof = \"a.rs::t\"\n\
         [[point]]\ntext = \"second holds\"\nstate = \"missing\"\n\
         [[point]]\ntext = \"fourth holds\"\nstate = \"proved\"\nproof = \"a.rs::gone\"\n",
    )
    .unwrap();
    git(&["add", "a.rs", "done.d"]);
    git(&["commit", "-qm", "part"]);
    let sha = git(&["rev-parse", "HEAD"]);
    let unproved = "Missing after PR #7: second holds\n\
                    Missing after PR #7: third holds\n\
                    Missing after PR #7: fourth holds";

    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    fn returns<'py>(mock: &Object<'py>, value: &Object<'py>) -> Object<'py> {
        mock.call(&[], &[("return_value", value)]).unwrap()
    }
    let builtins = py.module("builtins").unwrap();
    let none = builtins.attr("None").unwrap();
    let class = py
        .module("plangraph.keeper.store")
        .unwrap()
        .attr("Store")
        .unwrap();
    let store = builtins
        .attr("object")
        .unwrap()
        .method("__new__", &[&class])
        .unwrap();
    let adapter = mock.call(&[], &[]).unwrap();
    let repo = py.text(dir.path().to_str().unwrap()).unwrap();
    let tip = py.text(&sha).unwrap();
    adapter.set("repo_path", &returns(&mock, &repo)).unwrap();
    adapter.set("ref_commit", &returns(&mock, &tip)).unwrap();
    adapter
        .set(
            "scan_projects",
            &returns(&mock, &py.json(&json!([])).unwrap()),
        )
        .unwrap();
    let context = py
        .module("contextlib")
        .unwrap()
        .attr("nullcontext")
        .unwrap();
    let item = py
        .json(&json!({
            "key":"demo:P","project":"demo","epoch":1,"state":"open","note":"",
            "done_criteria":"first holds; second holds; third holds; fourth holds",
        }))
        .unwrap();
    let append = mock.call(&[], &[]).unwrap();
    let refusal = py
        .module("plangraph.keeper.errors")
        .unwrap()
        .attr("Refused")
        .unwrap()
        .call(
            &[
                &py.text("evidence_unverified").unwrap(),
                &py.text("x").unwrap(),
            ],
            &[],
        )
        .unwrap();
    // The close run is refused; the note then reads the item's repository.
    let repositories = |project: &str| {
        let answers = builtins.method("list", &[]).unwrap();
        answers.method("append", &[&refusal]).unwrap();
        let named = py.json(&json!([project, null])).unwrap();
        answers.method("append", &[&named]).unwrap();
        mock.call(&[], &[("side_effect", &answers)]).unwrap()
    };
    let unclosable = repositories("demo");
    let warmed = py
        .json(&json!({"demo":{"ref":"main","target":sha,
            "parts":{"demo:P":[{"sha":sha,"pr":7,"subject":"part"}]}}}))
        .unwrap();
    let candidates = builtins.method("list", &[]).unwrap();
    candidates.method("append", &[&item]).unwrap();
    for (name, value) in [
        ("_adapter", returns(&mock, &adapter)),
        ("_write", context),
        ("_batch", builtins.attr("None").unwrap()),
        ("_get_or_refuse", returns(&mock, &item)),
        ("_assert_unlocked", mock.call(&[], &[]).unwrap()),
        ("conn", mock.call(&[], &[]).unwrap()),
        ("_race_guard", mock.call(&[], &[]).unwrap()),
        ("_iso", returns(&mock, &py.text("now").unwrap())),
        ("_require_role", mock.call(&[], &[]).unwrap()),
        ("_seats_required", returns(&mock, &none)),
        ("_auto_merge_candidates", returns(&mock, &candidates)),
        (
            "_close_pending_reasons",
            returns(&mock, &py.dict().unwrap()),
        ),
        ("_merge_repository", unclosable),
        ("_audit", mock.call(&[], &[]).unwrap()),
        (
            "_scan_projects",
            returns(&mock, &py.json(&json!(["demo"])).unwrap()),
        ),
        ("_warmed", warmed.owned()),
    ] {
        store.set(name, &value).unwrap();
    }
    store.set("_append", &append).unwrap();
    let count = || {
        append
            .attr("call_count")
            .unwrap()
            .decode_json::<u64>()
            .unwrap()
    };
    let noted = || {
        append
            .attr("call_args")
            .unwrap()
            .attr("args")
            .unwrap()
            .tuple_at(3)
            .unwrap()
            .decode_json::<Value>()
            .unwrap()["note"]
            .clone()
    };
    let principal = py.text("system").unwrap();
    let note = |merge: &str| {
        let parts = py
            .json(&json!([{"key":"demo:P","project":"demo","pr":7,"merge_sha":merge}]))
            .unwrap();
        store
            .attr(NAME)
            .unwrap()
            .call_preserving_error(
                &[&principal, &item, &parts, &warmed, &py.int(0).unwrap()],
                || Ok(()),
            )
            .unwrap()
            .is_some()
    };
    assert!(note(&sha));
    assert_eq!(noted(), unproved);
    assert_eq!(count(), 2);
    assert!(!store.attr("_batch").unwrap().truth().unwrap());

    // An unreadable merge writes nothing, not even the Store's own line.
    assert!(!note(&"0".repeat(40)));
    let refused = py.exception_summary().unwrap();
    assert!(refused.contains("part proof unavailable"), "{refused}");
    assert_eq!(count(), 2);

    // A refused close leaves the item open, and its landed part is still noted.
    let args = [
        &principal,
        &none,
        &none,
        &builtins.attr("True").unwrap(),
        &py.int(0).unwrap(),
        &builtins.attr("False").unwrap(),
        &none,
        &none,
    ];
    store
        .attr(CLOSE_RUN)
        .unwrap()
        .call_preserving_error(&args, || Ok(()))
        .unwrap()
        .expect("close run");
    assert_eq!(noted(), unproved);
    assert_eq!(count(), 4);

    // A `Merge-Repo` line keeps the parts of another repository off the item.
    store
        .set("_merge_repository", &repositories("peer"))
        .unwrap();
    store
        .attr(CLOSE_RUN)
        .unwrap()
        .call_preserving_error(&args, || Ok(()))
        .unwrap()
        .expect("close run");
    assert_eq!(count(), 4);

    // A done text edited since the scan writes no point of the old one.
    let edited = py
        .json(
            &json!({"key":"demo:P","project":"demo","epoch":1,"state":"open","note":"",
            "done_criteria":"another point"}),
        )
        .unwrap();
    store
        .set("_get_or_refuse", &returns(&mock, &edited))
        .unwrap();
    assert!(!note(&sha));
    let refused = py.exception_summary().unwrap();
    assert!(refused.contains("done text changed"), "{refused}");
}

/// A real Store and merge close: a part leaves its missing points, a complete item closes.
#[cfg(test)]
pub(super) fn exercise_real_part_merge(py: &Python) {
    install(py).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(repo.join("done.d/demo")).unwrap();
    let git = |args: &[&str]| {
        let output = pg_worker_core::git_test_support::command(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    git(&["init", "-qb", "main"]);
    std::fs::create_dir_all(repo.join("done.d")).unwrap();
    std::fs::write(repo.join("done.d/README.md"), "proofs\n").unwrap();
    git(&["add", "done.d/README.md"]);
    git(&["commit", "-qm", "base"]);
    for (number, id, trailer, second) in [
        (7, "PART", "Plan-Item-Part", "state = \"missing\"\n"),
        (
            8,
            "FULL",
            "Plan-Item",
            "state = \"proved\"\nproof = \"FULL.rs::works\"\n",
        ),
    ] {
        git(&["checkout", "-qb", id]);
        let source = format!("{id}.rs");
        std::fs::write(repo.join(&source), "fn works() {}\n").unwrap();
        let proofs = format!("done.d/demo/{id}.toml");
        std::fs::write(
            repo.join(&proofs),
            format!(
                "item = \"demo:{id}\"\n[[point]]\ntext = \"A works\"\nstate = \"proved\"\n\
                 proof = \"{source}::works\"\n[[point]]\ntext = \"B works\"\n{second}"
            ),
        )
        .unwrap();
        git(&["add", &source, &proofs]);
        git(&["commit", "-qm", &format!("work\n\n{trailer}: demo:{id}")]);
        git(&["checkout", "-q", "main"]);
        let message = format!("Merge pull request #{number} from fixture/{id}");
        git(&["merge", "--no-ff", "-qm", &message, id]);
    }

    let util = py.module("keeper_util").unwrap();
    let home = dir.path().join("keeper");
    std::fs::create_dir(&home).unwrap();
    let world = util
        .method("World", &[&py.text(home.to_str().unwrap()).unwrap()])
        .unwrap();
    let store = world.attr("store").unwrap();
    let principal = |name: &str| world.method("p", &[&py.text(name).unwrap()]).unwrap();
    let done = py.text("A works. B works.").unwrap();
    let define = |id: &str| {
        util.attr("defn")
            .unwrap()
            .call(&[&py.text(id).unwrap()], &[("done_criteria", &done)])
            .unwrap()
    };
    let goal = util
        .attr("defn")
        .unwrap()
        .call(
            &[
                &py.text("G").unwrap(),
                &py.json(&json!(["PART", "FULL"])).unwrap(),
            ],
            &[("kind", &py.text("goal").unwrap())],
        )
        .unwrap();
    let items = py.module("builtins").unwrap().method("list", &[]).unwrap();
    for item in [define("PART"), define("FULL"), goal] {
        items.method("append", &[&item]).unwrap();
    }
    store
        .method("create_items", &[&principal("router"), &items])
        .unwrap();
    let adapter = py
        .module("plangraph.keeper.evidence_git")
        .unwrap()
        .method("GitAdapter", &[&py.json(&json!({"demo": repo})).unwrap()])
        .unwrap();
    let ctx = py.dict().unwrap();
    ctx.method("__setitem__", &[&py.text("git").unwrap(), &adapter])
        .unwrap();
    store.set("ctx", &ctx).unwrap();
    let seats = py.module("builtins").unwrap().attr("False").unwrap();
    let closed = store
        .attr("close_merged_auto")
        .unwrap()
        .call(&[&principal("router")], &[("require_seats", &seats)])
        .unwrap()
        .decode_json::<Value>()
        .unwrap();
    let row = |key: &str| {
        store
            .method("_item", &[&py.text(key).unwrap()])
            .unwrap()
            .decode_json::<Value>()
            .unwrap()
    };
    let part = row("demo:PART");
    assert_eq!(part["state"], "open", "{part} {closed}");
    let note = part["note"].as_str().unwrap();
    assert!(note.ends_with("\nMissing after PR #7: B works"), "{note}");
    assert_eq!(row("demo:FULL")["state"], "done", "{closed}");
    world.method("close", &[]).unwrap();
}
