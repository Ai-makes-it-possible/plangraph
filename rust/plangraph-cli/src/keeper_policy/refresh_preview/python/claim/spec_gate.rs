//! Bind the spec claim gate to the frozen Store's claim, ready, show and write-route seams.
mod access;
mod route;
#[cfg(test)]
mod tests;
mod views;

use access::{call_store, judge, judge_one, text, write, DbLedger, Read};
pub(super) use views::{annotate, item_mode};

use super::{get, put};
use crate::keeper_policy::project_spec_gate::store::{self, Claimed, Request};
use serde_json::{json, Value};
use std::{cell::RefCell, collections::BTreeMap, ffi::CStr, path::Path, ptr, sync::OnceLock};

use super::super::{
    batch::{invoke, method, passing},
    MethodCall, MethodDef, Object, Python, Raw, Result,
};

static BATCH: MethodDef = method(c"native_spec_claim_batch", batch);
static PREPARE: MethodDef = method(c"native_spec_prepare_claim", prepare);
static COMMIT: MethodDef = method(c"native_spec_commit_claim", commit);
static LEASES: MethodDef = method(c"native_spec_commit_lease_batch", leases);
static SNAPSHOT: MethodDef = method(c"native_spec_snapshot", views::snapshot);
static ROUTE: MethodDef = method(c"native_spec_gate_route", route::dispatch);
static READY: MethodDef = keywords(c"native_spec_ready", views::ready);
static SHOW: MethodDef = keywords(c"native_spec_show", views::show);
static SERVE: MethodDef = keywords(c"native_spec_serve", views::serve);
/// The protected project settings; unset until the daemon installs the gate.
static SETTINGS: OnceLock<Value> = OnceLock::new();

const fn keywords(
    name: &'static CStr,
    call: unsafe extern "C" fn(Raw, Raw, Raw) -> Raw,
) -> MethodDef {
    MethodDef {
        name: name.as_ptr(),
        call: MethodCall { keywords: call },
        flags: 0x0001 | 0x0002, // METH_VARARGS | METH_KEYWORDS
        doc: ptr::null(),
    }
}

thread_local! {
    /// The keys of the claim call this request thread is serving.
    static KEYS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// What the unlocked preflight admitted, rechecked by the commit.
    static ADMITTED: RefCell<BTreeMap<String, Admitted>> = const { RefCell::new(BTreeMap::new()) };
}

struct Admitted {
    judged: Read,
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
        let reads = self
            .module("plangraph.keeper.store_read")?
            .attr("ReadMixin")?;
        let api = self.module("plangraph.keeper.api")?;
        let handler = api.attr("KeeperHandler")?;
        for (class, name, callback) in [
            (&verbs, "_claim_batch", &BATCH),
            (&verbs, "_prepare_claim", &PREPARE),
            (&verbs, "_commit_claim", &COMMIT),
            (&verbs, "_commit_lease_batch", &LEASES),
            (&context, "_ready_groups", &READY),
            (&reads, "show", &SHOW),
            (&handler, "_snapshot", &SNAPSHOT),
        ] {
            let original = get(self, &class.attr("__dict__")?, name)?;
            let native = self.scoped_callable(callback, &original)?;
            class.set(name, &descriptor.call(&[&native], &[])?)?;
        }
        let serve = self.scoped_callable(&SERVE, &api.attr("make_server")?)?;
        api.set("make_server", &serve)?;
        let routes = self.module("plangraph.keeper.api_routes")?;
        let name = self.text("spec_gate")?;
        // Phase workers claim lanes, so their protected verb list takes the route.
        let policy = self.module("plangraph.keeper.worker_policy")?;
        let own = self.arguments(&[&name])?;
        let allowed = policy.attr("VERBS")?.method("union", &[&own])?;
        policy.set("VERBS", &allowed)?;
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

/// Whether the lease of the latest claim ended by expiry, and whether Keeper holds a writer run
/// of it.
fn history(db: &DbLedger<'_>, key: &str) -> Result<(bool, bool)> {
    let lapse = db.query(
        "SELECT 1 FROM events WHERE key=? AND type='lease_expired' AND seq > \
         (SELECT COALESCE(max(seq),0) FROM events WHERE key=? AND type='claimed') LIMIT 1",
        &[key, key],
        1,
    )?;
    let ran = db.query(
        "SELECT run_id FROM attempts WHERE COALESCE(item_key,key)=? AND run_id IS NOT NULL \
         AND (role IS NULL OR role IN ('implement','fix')) AND started_at >= \
         (SELECT ts FROM events WHERE key=? AND type='claimed' ORDER BY seq DESC LIMIT 1) LIMIT 1",
        &[key, key],
        1,
    )?;
    Ok((!lapse.is_empty(), !ran.is_empty()))
}

/// Every item row of the Store as JSON.
fn items(store: &Object<'_>) -> Result<Vec<Value>> {
    call_store(store, "_all_items", &[])?.decode_json()
}

/// Mark the live lane claims as started. Keys of one claim call share their claim time.
fn cutover(store: &Object<'_>, db: &DbLedger<'_>) -> Result<()> {
    let mut live = Vec::new();
    for item in items(store)? {
        let (Some(key), Some(holder), Some(epoch)) = (
            item["key"].as_str(),
            item["claimed_by"].as_str(),
            item["epoch"].as_i64(),
        ) else {
            continue;
        };
        if item["kind"] != "lane" || item["state"] != "claimed" {
            continue;
        }
        let at = db.query(
            "SELECT ts FROM events WHERE key=? AND type='claimed' ORDER BY seq DESC LIMIT 1",
            &[key],
            1,
        )?;
        let at = at
            .first()
            .map_or_else(|| key.to_owned(), |row| row[0].clone());
        live.push((key.to_owned(), holder.to_owned(), epoch, at));
    }
    let rows: Vec<_> = live
        .iter()
        .map(|(key, holder, epoch, at)| {
            let batch = live
                .iter()
                .filter(|(_, other, _, time)| other == holder && time == at)
                .map(|(key, ..)| key.clone())
                .collect();
            let row = Claimed {
                holder: holder.clone(),
                epoch: *epoch,
                batch,
                started: true,
            };
            (key.clone(), row)
        })
        .collect();
    store::cutover(db, &rows).map(drop)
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
        ADMITTED.take();
        let result = original.forward_preserving_error(&args, || Ok(()));
        KEYS.set(Vec::new());
        ADMITTED.take();
        result
    })
}

/// A batch prepares all members before it commits any: read them again on one current main.
unsafe extern "C" fn leases(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        if py.decode(&args.tuple_at(2)?)? == "claim" {
            let store = args.tuple_at(0)?;
            let keys: Vec<String> = ADMITTED.with_borrow(|all| all.keys().cloned().collect());
            let readings = judge(py, &store, &keys)?;
            ADMITTED.with_borrow_mut(|all| {
                for (key, judged) in keys.iter().zip(readings) {
                    if let Some(admitted) = all.get_mut(key) {
                        admitted.judged = judged;
                    }
                }
            });
        }
        original.forward_preserving_error(&args, || Ok(()))
    })
}

/// The claim request of `key` as the continuation rule sees it.
fn batch_keys(key: &str) -> Vec<String> {
    let mut batch = KEYS.with_borrow(Clone::clone);
    if batch.is_empty() {
        batch.push(key.to_owned());
    }
    batch
}

/// Judge an eligible lane outside the writer lock, then record the finding.
unsafe extern "C" fn prepare(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        passing(py, preflight(py, &original, &args))
    })
}

fn preflight<'py>(
    py: &'py Python,
    original: &Object<'py>,
    args: &Object<'py>,
) -> Result<Option<Object<'py>>> {
    let Some(prepared) = original.forward_preserving_error(args, || Ok(()))? else {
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
    let judged = judge_one(py, &store, &key)?;
    let holder = py.decode(&principal.attr("name")?)?;
    let batch = batch_keys(&key);
    let now: f64 = store.method("now", &[])?.decode_json()?;
    let db = DbLedger::new(py, &store)?;
    let verdict = write(py, &store, || {
        let (lapsed, ran) = history(&db, &key)?;
        let request = Request {
            holder: &holder,
            batch: &batch,
            lapsed,
            ran,
        };
        let judged = judged.as_ref().map_err(String::as_str);
        store::claim(&db, judged, &key, &request, now)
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
    ADMITTED.with_borrow_mut(|all| all.insert(key, Admitted { judged, notice }));
    Ok(Some(prepared))
}

/// Recheck the preflight proof under the writer lock and bind the granted epoch.
unsafe extern "C" fn commit(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        passing(py, grant(py, &original, &args))
    })
}

fn grant<'py>(
    py: &'py Python,
    original: &Object<'py>,
    args: &Object<'py>,
) -> Result<Option<Object<'py>>> {
    let store = args.tuple_at(0)?;
    let key = py.decode(&args.tuple_at(2)?)?;
    let admitted = ADMITTED.with_borrow_mut(|all| all.remove(&key));
    let Some(admitted) = admitted else {
        return original.forward_preserving_error(args, || Ok(()));
    };
    let db = DbLedger::new(py, &store)?;
    let now: f64 = args.tuple_at(5)?.decode_json()?;
    let enforce = key
        .split_once(':')
        .is_some_and(|(project, _)| mode(project) == "enforce");
    let holder = py.decode(&args.tuple_at(1)?.attr("name")?)?;
    let batch = batch_keys(&key);
    let (lapsed, ran) = history(&db, &key)?;
    let request = Request {
        holder: &holder,
        batch: &batch,
        lapsed,
        ran,
    };
    let continuation = store::continues(&db, &key, &request)?;
    if enforce && !continuation {
        let judged = admitted.judged.as_ref().map_err(String::as_str);
        let verdict = store::check(&db, judged, &key, now, false)?;
        if let Some(code) = verdict.code {
            return refuse(py, code, &format!("{key}: {}", verdict.detail));
        }
    }
    let Some(result) = original.forward_preserving_error(args, || Ok(()))? else {
        return Ok(None);
    };
    let granted: i64 = get(py, &result, "epoch")?.decode_json()?;
    store::record_claim(&db, &key, &request, granted, continuation)?;
    if let Some(notice) = &admitted.notice {
        put(py, &result, "spec_notice", &py.text(notice)?)?;
    }
    Ok(Some(result))
}
