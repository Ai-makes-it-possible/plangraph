//! Filter the original ready projection against one committed graph and spec observation.

use super::definitions::qualified;
use super::{
    callback, kw_method, lookup, prepare_before, refuse, resolve, Bound, MethodDef, Object, Policy,
    Python, Raw, Result, PREFLIGHT_BUDGET,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};

static GROUPS: MethodDef = kw_method(c"native_spec_ready_groups", groups);
static TEXT: MethodDef = kw_method(c"native_spec_ready_text", text);

pub(super) const HOOKS: [(&str, &MethodDef); 2] =
    [("_ready_groups", &GROUPS), ("_ready_text", &TEXT)];

/// Apply the limit to eligible rows after filtering the original full ranking.
unsafe extern "C" fn groups(payload: Raw, args: Raw, kwargs: Raw) -> Raw {
    callback(payload, args, kwargs, |call| {
        let py = call.py;
        let store = call.get("self")?;
        let limit = call.get("n")?;
        let none = py.module("builtins")?.attr("None")?;
        call.put("n", &none)?;
        let project: Option<String> = call.get("project")?.decode_json()?;
        let owner: Option<String> = call.get("owner")?.decode_json()?;
        let candidates: Vec<Value> = store.method("_all_items", &[])?.decode_json()?;
        let mut keys: BTreeSet<_> = candidates
            .iter()
            .filter(|row| {
                row["state"] == "open"
                    && project
                        .as_ref()
                        .is_none_or(|name| row["project"] == name.as_str())
                    && owner
                        .as_ref()
                        .is_none_or(|name| row["owner"] == name.as_str())
            })
            .filter_map(lane_key)
            .map(str::to_owned)
            .collect();
        let deadline = Instant::now() + PREFLIGHT_BUDGET;
        let mut retried = false;
        let (prepared, base, items) = loop {
            let prepared = prepare_before(py, &store, &keys, deadline)?;
            let Some(base) = call.forward()? else {
                return Ok(None);
            };
            let items: Vec<Value> = lookup(py, &base, "items")?.decode_json()?;
            let missing: Vec<_> = items
                .iter()
                .filter_map(lane_key)
                .filter(|key| !prepared.policies.contains_key(*key))
                .collect();
            if missing.is_empty() {
                break (prepared, base, items);
            }
            // A writer can expose more lanes while preflight has released the lock.
            // Re-rank after covering them so the edges and aliases match the ranked view.
            if retried || Instant::now() >= deadline {
                return refuse(
                    py,
                    "conflict",
                    "ready candidates changed during spec preflight; retry ready",
                );
            }
            keys.extend(missing.into_iter().map(str::to_owned));
            retried = true;
        };
        let graph: Vec<Value> = store.method("_all_items", &[])?.decode_json()?;
        let states = graph
            .iter()
            .filter_map(|row| Some((row["key"].as_str()?, row["state"].as_str()?)))
            .collect::<BTreeMap<_, _>>();
        let current = prepared.pins_current();
        let mut blocked = Vec::new();
        let mut eligible = Vec::new();
        for row in items {
            let reasons = if let Some(key) = lane_key(&row) {
                let policy = if current {
                    prepared.policy(key, row["design_ref"].as_str())
                } else {
                    Policy::Unverified
                };
                reasons(py, &store, &row, key, policy, &states)?
            } else {
                Vec::new()
            };
            if reasons.is_empty() {
                eligible.push(row);
            } else {
                blocked.push(json!({"key": row["key"], "reasons": reasons}));
            }
        }
        blocked.sort_by(|a, b| a["key"].as_str().cmp(&b["key"].as_str()));
        if limit.value != none.value {
            let builtins = py.module("builtins")?;
            let limit = builtins.method("int", &[&limit])?;
            let limit = builtins.method("max", &[&py.int(0)?, &limit])?;
            let bound = py.json(&eligible.len())?;
            let limit = builtins.method("min", &[&limit, &bound])?;
            eligible.truncate(limit.decode_json::<usize>()?);
        }
        for (key, rows) in [("items", eligible), ("spec_blocked", blocked)] {
            base.method("__setitem__", &[&py.text(key)?, &py.json(&rows)?])?;
        }
        Ok(Some(base))
    })
}

/// Preserve the existing text formatter and add details from that same ready projection.
unsafe extern "C" fn text(payload: Raw, args: Raw, kwargs: Raw) -> Raw {
    callback(payload, args, kwargs, |call| {
        let store = call.get("self")?;
        let args = [
            call.get("project")?,
            call.get("n")?,
            call.get("owner")?,
            call.get("agent")?,
        ];
        let Some(projection) = store
            .attr("_ready_groups")?
            .call_preserving_error(&[&args[0], &args[1], &args[2], &args[3]], || Ok(()))?
        else {
            return Ok(None);
        };
        render_text(&call, &store, &projection).map(Some)
    })
}

/// Format all original groups and then append each safe blocker with its key.
fn render_text<'py>(
    call: &Bound<'py>,
    store: &Object<'py>,
    projection: &Object<'py>,
) -> Result<Object<'py>> {
    use std::fmt::Write as _;
    let py = call.py;
    let items = lookup(py, projection, "items")?;
    let graph = store.method("_all_items", &[])?;
    let unblocks = py
        .module("plangraph.views")?
        .method("unblocks", &[&graph])?;
    let yes = py.module("builtins")?.attr("True")?;
    let mut kw = vec![("unblocks", unblocks), ("server_items", yes)];
    for name in [
        "needs_reconcile",
        "in_progress",
        "unknown",
        "warnings",
        "merged_count",
    ] {
        kw.push((name, lookup(py, projection, name)?));
    }
    let kwargs = kw
        .iter()
        .map(|(key, value)| (*key, value))
        .collect::<Vec<_>>();
    let original = py
        .module("plangraph.keeper.fmt")?
        .attr("ready_text")?
        .call(&[&items], &kwargs)?;
    let blocked: Vec<Value> = lookup(py, projection, "spec_blocked")?.decode_json()?;
    if blocked.is_empty() {
        return Ok(original);
    }
    let mut text = py.decode(&original)?;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    for entry in blocked {
        for reason in entry["reasons"].as_array().into_iter().flatten() {
            let key = entry["key"].as_str().unwrap_or_default();
            let code = reason["code"].as_str().unwrap_or_default();
            write!(text, "Spec blocked {key}: {code}").unwrap();
            for field in ["prerequisite", "state", "id"] {
                if let Some(detail) = reason[field].as_str() {
                    write!(text, " {detail}").unwrap();
                }
            }
            text.push('\n');
        }
    }
    py.text(&text)
}

/// Keep other Keeper kinds outside the spec dispatch policy.
fn lane_key(row: &Value) -> Option<&str> {
    row["key"].as_str().filter(|_| row["kind"] == "lane")
}

/// Test every prerequisite against committed edges and canonical done state.
fn reasons<'py>(
    py: &'py Python,
    store: &Object<'py>,
    row: &Value,
    key: &str,
    policy: Policy,
    states: &BTreeMap<&str, &str>,
) -> Result<Vec<Value>> {
    let req = match policy {
        Policy::Absent => return Ok(Vec::new()),
        Policy::Legacy => return Ok(vec![json!({"code": "legacy_classification_needed"})]),
        Policy::Unverified => return Ok(vec![json!({"code": "unverified_packet"})]),
        Policy::Verified(req) => req,
    };
    let canonical = |raw: &str| resolve(py, store, raw);
    let edges = qualified(
        py,
        store,
        row["project"].as_str().unwrap_or_default(),
        row["depends_on"].as_array().map_or(&[][..], Vec::as_slice),
    )?;
    let required = req
        .items
        .iter()
        .map(|raw| canonical(raw))
        .collect::<Result<BTreeSet<_>>>()?;
    let mut reasons = Vec::new();
    for dep in required {
        let state = states.get(dep.as_str()).copied().unwrap_or("unknown");
        if !edges.contains(&dep) {
            reasons.push(json!({"code": "missing_edge", "prerequisite": dep, "state": state}));
        }
        if dep == key || state != "done" {
            reasons
                .push(json!({"code": "unmet_prerequisite", "prerequisite": dep, "state": state}));
        }
    }
    reasons.extend(
        req.questions
            .iter()
            .map(|id| json!({"code": "open_question", "id": id})),
    );
    if req.held {
        reasons.push(json!({"code": "held_at_dispatch"}));
    }
    Ok(reasons)
}

/// Exercise the ready callback when candidates change or ranking advances the ref.
#[cfg(test)]
pub(super) fn check_ready_races(py: &Python, namespace: &Object<'_>) -> Result<()> {
    use super::super::batch::{invoke, method};
    use pg_worker_core::git_test_support;

    /// Return the ranked projection after applying an optional ref update.
    unsafe extern "C" fn rank(payload: Raw, args: Raw) -> Raw {
        invoke(payload, args, |_, payload, _| {
            let update: Option<(String, String)> = payload.tuple_at(1)?.decode_json()?;
            if let Some((path, commit)) = update {
                std::fs::write(path, format!("{commit}\n")).unwrap();
            }
            Ok(Some(payload.tuple_at(0)?.method("__next__", &[])?))
        })
    }

    static RANK: MethodDef = method(c"fixture_spec_ready_rank", rank);
    let root = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let out = git_test_support::command(root.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-qb", "main"]);
    git(&["commit", "--allow-empty", "-qm", "first"]);
    let first = git(&["rev-parse", "HEAD"]);
    git(&["commit", "--allow-empty", "-qm", "second"]);
    let second = git(&["rev-parse", "HEAD"]);
    git(&["update-ref", "refs/heads/main", &first]);

    let builtins = py.module("builtins")?;
    let iterator = py.module("itertools")?;
    let partial = py.module("functools")?.attr("partial")?;
    let mixin = py
        .module("plangraph.keeper.store_context")?
        .attr("ContextMixin")?;
    let signature = py
        .module("inspect")?
        .method("signature", &[&mixin.attr("_ready_groups")?])?;
    let git = py
        .module("plangraph.keeper.evidence_git")?
        .attr("GitAdapter")?
        .call(
            &[&py.json(&json!({"demo": {"path":root.path(),"ref":"refs/heads/main"}}))?],
            &[],
        )?;
    let cache = py.dict()?;
    let cache_key = py.arguments(&[&py.json(&root.path())?, &py.text("refs/heads/main")?])?;
    let clock = py.module("time")?.method("monotonic", &[])?;
    let cached = py.arguments(&[
        &clock,
        &py.json(&json!({"ref":"refs/heads/main","origin_stale":false}))?,
    ])?;
    cache.method("__setitem__", &[&cache_key, &cached])?;
    git.set("_context_work_index", &cache)?;
    let none = builtins.attr("None")?;
    let row = json!({"key":"demo:LANE","project":"demo","state":"open","kind":"lane"});
    let graph = py.json(&json!([row]))?;
    let run = |advance_ref: bool,
               rankings: &[Value]|
     -> Result<std::result::Result<Value, String>> {
        let adapter = py.dict()?;
        adapter.method(
            "__setitem__",
            &[&py.text("git")?, if advance_ref { &git } else { &none }],
        )?;
        let head = if advance_ref {
            py.json(&json!([]))?
        } else {
            py.json(&json!([[]]))?
        };
        let rows = iterator.method("chain", &[&head, &iterator.method("repeat", &[&graph])?])?;
        let all_items = partial.call(&[&builtins.attr("next")?, &rows], &[])?;
        let store = namespace.call(
            &[],
            &[
                ("_adapter", &adapter.attr("get")?),
                ("_all_items", &all_items),
            ],
        )?;
        let update = advance_ref.then(|| (root.path().join(".git/refs/heads/main"), &second));
        let ranked = builtins.method("iter", &[&py.json(&rankings)?])?;
        let original = py.scoped_callable(&RANK, &py.arguments(&[&ranked, &py.json(&update)?])?)?;
        let group = py.scoped_callable(&GROUPS, &py.arguments(&[&original, &signature])?)?;
        let result = match group.call_preserving_error(&[&store], || Ok(()))? {
            Some(result) => Ok(result.decode_json()?),
            None => Err(py.exception_summary()?),
        };
        let remaining = builtins.method("next", &[&ranked, &none])?;
        assert_eq!(
            remaining.value, none.value,
            "ready did not rank every supplied view"
        );
        Ok(result)
    };
    let initial = json!({"items":[row]});
    let late = run(false, &[initial.clone(), initial.clone()])?.unwrap();
    let moved = run(true, std::slice::from_ref(&initial))?.unwrap();
    assert_eq!(
        (late, moved),
        (
            json!({"items":[row],"spec_blocked":[]}),
            json!({"items":[],"spec_blocked":[{"key":"demo:LANE","reasons":[{"code":"unverified_packet"}]}]})
        )
    );
    let mut additional = row;
    additional["key"] = json!("demo:ANOTHER");
    let conflict = run(
        false,
        &[
            initial.clone(),
            json!({"items":[initial["items"][0], additional]}),
        ],
    )?;
    assert_eq!(
        conflict,
        Err("conflict: ready candidates changed during spec preflight; retry ready".into())
    );
    Ok(())
}
