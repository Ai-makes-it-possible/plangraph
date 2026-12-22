//! Bind the spec claim gate to the frozen Store's claim, ready, show and write-route seams.
mod access;
mod route;
#[cfg(test)]
mod tests;

use access::{epoch, text, tree_for, unlocked, write, DbLedger};

use super::{get, put};
use crate::keeper_policy::project_spec_gate::{
    store::{self, Request},
    Tree,
};
use serde_json::{json, Value};
use std::{cell::RefCell, collections::BTreeMap, path::Path, ptr, sync::OnceLock};

use super::super::{
    batch::{invoke, method},
    MethodCall, MethodDef, Object, Python, Raw, Result,
};

static BATCH: MethodDef = method(c"native_spec_claim_batch", batch);
static PREPARE: MethodDef = method(c"native_spec_prepare_claim", prepare);
static COMMIT: MethodDef = method(c"native_spec_commit_claim", commit);
static ROUTE: MethodDef = method(c"native_spec_gate_route", route::dispatch);
static READY: MethodDef = MethodDef {
    name: c"native_spec_ready".as_ptr(),
    call: MethodCall { keywords: ready },
    flags: 0x0001 | 0x0002, // METH_VARARGS | METH_KEYWORDS
    doc: ptr::null(),
};
/// The protected project settings; unset until the daemon installs the gate.
static SETTINGS: OnceLock<Value> = OnceLock::new();

thread_local! {
    /// The keys of the claim call this request thread is serving.
    static KEYS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// What the unlocked preflight admitted, rechecked by the commit.
    static ADMITTED: RefCell<BTreeMap<String, Admitted>> = const { RefCell::new(BTreeMap::new()) };
}

struct Admitted {
    tree: Option<Tree>,
    continuation: bool,
    notice: Option<String>,
}

impl Python {
    /// Wrap the Store before the daemon serves, with the `spec_gate` settings of its config file.
    pub(in super::super::super) fn bind_spec_gate(&self, config: &Path) -> Result<()> {
        let text = std::fs::read(config).map_err(|_| "cannot read Keeper config")?;
        let config: Value =
            serde_json::from_slice(&text).map_err(|_| "invalid Keeper config JSON")?;
        let settings = config.get("spec_gate").cloned().unwrap_or(json!({}));
        let valid = settings.as_object().is_some_and(|projects| {
            projects
                .values()
                .all(|mode| mode == "enforce" || mode == "notice")
        });
        if !valid {
            return Err("spec_gate must map projects to \"enforce\" or \"notice\"".into());
        }
        SETTINGS
            .set(settings)
            .map_err(|_| "the spec gate is already installed")?;
        let none = self.module("builtins")?.attr("None")?;
        let descriptor = self.module("functools")?.attr("partialmethod")?;
        let verbs = self
            .module("plangraph.keeper.store_verbs")?
            .attr("VerbsMixin")?;
        let context = self
            .module("plangraph.keeper.store_context")?
            .attr("ContextMixin")?;
        for (class, name, callback) in [
            (&verbs, "_claim_batch", &BATCH),
            (&verbs, "_prepare_claim", &PREPARE),
            (&verbs, "_commit_claim", &COMMIT),
            (&context, "_ready_groups", &READY),
        ] {
            let original = get(self, &class.attr("__dict__")?, name)?;
            let native = self.scoped_callable(callback, &original)?;
            class.set(name, &descriptor.call(&[&native], &[])?)?;
        }
        let routes = self.module("plangraph.keeper.api_routes")?;
        let name = self.text("spec_gate")?;
        routes.attr("WRITE_VERBS")?.method("add", &[&name])?;
        let route = self.scoped_callable(&ROUTE, &none)?;
        routes
            .attr("ROUTER_VERBS")?
            .method("__setitem__", &[&name, &route])?;
        for code in ["needs_spec", "spec_stale", "spec_gate_unavailable"] {
            routes
                .attr("STATUS")?
                .method("__setitem__", &[&self.text(code)?, &self.int(409)?])?;
        }
        Ok(())
    }

    /// Require the gate's relation and mark the claims that are live at activation.
    pub(in super::super::super) fn spec_gate_ready(&self, store: &Object<'_>) -> Result<()> {
        if SETTINGS.get().is_none() {
            return Ok(());
        }
        let db = DbLedger::new(self, store)?;
        // The connection refuses DDL; only the protected migration path creates the relation.
        if db.query("SELECT to_regclass('spec_gate_rows')::text", &[], 1)?[0][0].is_empty() {
            return Err("spec_gate_rows is missing; run plangraph keeper-restart".into());
        }
        write(self, store, || cutover(store, &db))
    }
}

fn mode(project: &str) -> &'static str {
    let settings = SETTINGS.get().cloned().unwrap_or_default();
    if store::enforced(&settings, project) {
        "enforce"
    } else {
        "notice"
    }
}

/// Whether the lapsed lease ended by expiry, and whether Keeper holds run evidence for it.
fn history(db: &DbLedger<'_>, key: &str) -> Result<(bool, bool)> {
    let lapse = db.query(
        "SELECT type FROM events WHERE key=? AND type IN ('released','lease_expired') \
         ORDER BY seq DESC LIMIT 1",
        &[key],
        1,
    )?;
    let ran = db.query(
        "SELECT run_id FROM attempts WHERE key=? AND started_at >= \
         (SELECT ts FROM events WHERE key=? AND type='claimed' ORDER BY seq DESC LIMIT 1) LIMIT 1",
        &[key, key],
        1,
    )?;
    Ok((
        lapse.first().is_some_and(|row| row[0] == "lease_expired"),
        !ran.is_empty(),
    ))
}

/// Every item row of the Store as JSON.
fn items(store: &Object<'_>) -> Result<Vec<Value>> {
    store.method("_all_items", &[])?.decode_json()
}

fn cutover(store: &Object<'_>, db: &DbLedger<'_>) -> Result<()> {
    let live: Vec<_> = items(store)?
        .iter()
        .filter(|item| item["kind"] == "lane" && item["state"] == "claimed")
        .filter_map(|item| {
            Some((
                item["key"].as_str()?.to_owned(),
                item["claimed_by"].as_str()?.to_owned(),
                item["epoch"].as_i64()?,
            ))
        })
        .collect();
    store::cutover(db, &live).map(drop)
}

/// Raise the Keeper's own refusal type, so the API and audit treat it as one.
fn refuse<'py>(py: &'py Python, code: &str, message: &str) -> Result<Option<Object<'py>>> {
    let class = py.module("plangraph.keeper.errors")?.attr("Refused")?;
    let args = py.arguments(&[&py.text(code)?, &py.text(message)?])?;
    unsafe { (py.0.set_exception)(class.value, args.value) };
    Ok(None)
}

/// Keep the keys of a batch claim for the continuation rule.
unsafe extern "C" fn batch(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |_, original, args| {
        let keys: Vec<String> = args.tuple_at(2)?.decode_json().unwrap_or_default();
        KEYS.set(keys);
        let result = original.forward_preserving_error(&args, || Ok(()));
        KEYS.set(Vec::new());
        result
    })
}

/// Judge an eligible lane outside the writer lock, then record the finding.
unsafe extern "C" fn prepare(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(prepared) = original.forward_preserving_error(&args, || Ok(()))? else {
            return Ok(None);
        };
        if !prepared.truth()? {
            return Ok(Some(prepared));
        }
        let store = args.tuple_at(0)?;
        let principal = args.tuple_at(1)?;
        let key = py.decode(&args.tuple_at(2)?)?;
        let item = prepared.tuple_at(0)?;
        ADMITTED.with_borrow_mut(|admitted| admitted.remove(&key));
        if text(py, &item, "kind")? != "lane" {
            return Ok(Some(prepared));
        }
        let project = text(py, &item, "project")?;
        let tree = unlocked(py, || Ok(tree_for(py, &store, &project)))?;
        let holder = py.decode(&principal.attr("name")?)?;
        let mut batch = KEYS.with_borrow(Clone::clone);
        if batch.is_empty() {
            batch.push(key.clone());
        }
        let now: f64 = store.method("now", &[])?.decode_json()?;
        let db = DbLedger::new(py, &store)?;
        let verdict = write(py, &store, || {
            cutover(&store, &db)?;
            let (lapsed, ran) = history(&db, &key)?;
            let request = Request {
                holder: &holder,
                batch: &batch,
                lapsed,
                ran,
            };
            let tree = tree.as_ref().map_err(String::as_str);
            store::claim(&db, tree, &key, &request, now)
        })?;
        let enforce = mode(&project) == "enforce";
        if let Some(code) = verdict.code.filter(|_| enforce) {
            return refuse(py, code, &format!("{key}: {}", verdict.detail));
        }
        let notice = verdict
            .code
            .map(|code| format!("{code}: {}", verdict.detail));
        if let Some(notice) = &notice {
            eprintln!("keeper: spec notice: {key}: {notice}");
        }
        let admitted = Admitted {
            tree: tree.ok(),
            continuation: verdict.detail == "continuation",
            notice,
        };
        ADMITTED.with_borrow_mut(|all| all.insert(key, admitted));
        Ok(Some(prepared))
    })
}

/// Recheck the preflight proof under the writer lock and bind the granted epoch.
unsafe extern "C" fn commit(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let store = args.tuple_at(0)?;
        let key = py.decode(&args.tuple_at(2)?)?;
        let admitted = ADMITTED.with_borrow_mut(|all| all.remove(&key));
        let Some(admitted) = admitted else {
            return original.forward_preserving_error(&args, || Ok(()));
        };
        let db = DbLedger::new(py, &store)?;
        let now: f64 = args.tuple_at(5)?.decode_json()?;
        let enforce = key
            .split_once(':')
            .is_some_and(|(project, _)| mode(project) == "enforce");
        if enforce && !admitted.continuation {
            let tree = admitted.tree.as_ref().ok_or("no pinned spec tree");
            let verdict = store::check(&db, tree, &key, now, false)?;
            if let Some(code) = verdict.code {
                return refuse(py, code, &format!("{key}: {}", verdict.detail));
            }
        }
        let Some(result) = original.forward_preserving_error(&args, || Ok(()))? else {
            return Ok(None);
        };
        let holder = py.decode(&args.tuple_at(1)?.attr("name")?)?;
        let mut batch = KEYS.with_borrow(Clone::clone);
        if batch.is_empty() {
            batch.push(key.clone());
        }
        let request = Request {
            holder: &holder,
            batch: &batch,
            lapsed: false,
            ran: false,
        };
        let granted: i64 = get(py, &result, "epoch")?.decode_json()?;
        store::record_claim(&db, &key, &request, granted, admitted.continuation)?;
        if let Some(notice) = &admitted.notice {
            put(py, &result, "spec_notice", &py.text(notice)?)?;
        }
        Ok(Some(result))
    })
}

/// The gate's answer for one lane as `show` and `ready` report it; reads only.
fn report(
    py: &Python,
    store: &Object<'_>,
    item: &Object<'_>,
    tree: &std::result::Result<Tree, String>,
) -> Result<Value> {
    let key = text(py, item, "key")?;
    let project = text(py, item, "project")?;
    let db = DbLedger::new(py, store)?;
    let claimed = (text(py, item, "state")? == "claimed")
        .then(|| epoch(py, item))
        .transpose()?;
    let ran = claimed.is_some() && history(&db, &key)?.1;
    let now: f64 = store.method("now", &[])?.decode_json()?;
    let tree = tree.as_ref().map_err(String::as_str);
    let verdict = store::launch(&db, tree, &key, claimed, ran, now)?;
    Ok(
        json!({"mode":mode(&project), "admit":verdict.code.is_none(), "code":verdict.code,
             "detail":verdict.detail}),
    )
}

/// Announce the gate on the `show` of an active lane.
pub(super) fn annotate(
    py: &Python,
    store: &Object<'_>,
    item: &Object<'_>,
    info: &Object<'_>,
) -> Result<()> {
    if SETTINGS.get().is_none()
        || text(py, item, "kind")? != "lane"
        || !matches!(text(py, item, "state")?.as_str(), "open" | "claimed")
    {
        return Ok(());
    }
    let project = text(py, item, "project")?;
    let tree = unlocked(py, || Ok(tree_for(py, store, &project)))?;
    let answer = report(py, store, item, &tree)?;
    put(py, info, "spec_gate", &py.json(&answer)?)
}

/// Keep flagged rows in ready, with the finding appended to their title.
unsafe extern "C" fn ready(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        // CPython passes a null keyword dictionary when there are none.
        let value = unsafe { (py.0.call)(original.value, args.value, kwargs) };
        if value.is_null() {
            return Ok(None);
        }
        let groups = py.object(value, "ready groups")?;
        let store = args.tuple_at(0)?;
        let rows = get(py, &groups, "items")?;
        let count: isize = rows.method("__len__", &[])?.decode_json()?;
        let mut trees = BTreeMap::new();
        for index in 0..count {
            let position = py.int(index as _)?;
            let row = rows.method("__getitem__", &[&position])?;
            if text(py, &row, "kind")? != "lane" {
                continue;
            }
            let project = text(py, &row, "project")?;
            if !trees.contains_key(&project) {
                let tree = unlocked(py, || Ok(tree_for(py, &store, &project)))?;
                trees.insert(project.clone(), tree);
            }
            let answer = report(py, &store, &row, &trees[&project])?;
            let mark = match answer["code"].as_str() {
                Some("needs_spec") => " [needs spec]",
                Some("spec_stale") => " [spec stale]",
                Some(_) => " [spec unreadable]",
                None => continue,
            };
            let marked = row.method("copy", &[])?;
            let title = format!("{}{mark}", text(py, &row, "title")?);
            put(py, &marked, "title", &py.text(&title)?)?;
            put(py, &marked, "spec_gate", &py.json(&answer)?)?;
            rows.method("__setitem__", &[&position, &marked])?;
        }
        Ok(Some(groups))
    })
}
