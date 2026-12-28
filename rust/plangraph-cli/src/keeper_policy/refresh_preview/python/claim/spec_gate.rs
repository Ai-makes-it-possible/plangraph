//! The Keeper's side of the spec gate (PLAN-CLAIM-GATE): every claim of an open lane asks here,
//! and each claim without a packet leaves one record in the audit log. `POST /v1/spec_gate` claims
//! for spec work and reports the records.
mod route;
#[cfg(test)]
mod tests;

use super::super::{
    batch::{invoke, method},
    delivery::refused,
    MethodDef, Object, Python, Raw, Result,
};
use crate::keeper_policy::spec_gate::{self, Answer};
use serde_json::Value;
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    path::Path,
    time::{Duration, Instant},
};

static PREPARE: MethodDef = method(c"native_spec_prepare_claim", prepare);
static COMMIT: MethodDef = method(c"native_spec_commit_claim", commit);
static ROUTE: MethodDef = method(c"native_spec_gate_route", route::route);

thread_local! {
    /// The claims this request's preflight let pass in notice mode; the committed claim records them.
    static PENDING: RefCell<BTreeMap<String, Missing>> = const { RefCell::new(BTreeMap::new()) };
    /// Set while this request claims an item to write or refresh its spec.
    static FOR_SPEC: Cell<bool> = const { Cell::new(false) };
}

/// A claim without a proven packet.
struct Missing {
    word: &'static str,
    detail: String,
    refuse: bool,
}

impl Python {
    /// Wrap the claim of the Store class and register the gate's route, before the Keeper serves a
    /// request. `settings` is the Keeper config, read on every question.
    pub(in super::super::super) fn bind_spec_gate(
        &self,
        class: &Object<'_>,
        settings: &Object<'_>,
    ) -> Result<()> {
        let config: Value = settings.decode_json()?;
        for project in spec_gate::odd_modes(&config) {
            eprintln!("keeper: spec_gate of {project} is not notice or refuse; using notice");
        }
        let descriptor = self.module("functools")?.attr("partialmethod")?;
        for (name, callback) in [("_prepare_claim", &PREPARE), ("_commit_claim", &COMMIT)] {
            let payload = self.arguments(&[&class.attr(name)?, settings])?;
            let native = self.scoped_callable(callback, &payload)?;
            class.set(name, &descriptor.call(&[&native], &[])?)?;
        }
        bind_write_route(self, "spec_gate", &ROUTE, settings)?;
        let routes = self.module("plangraph.keeper.api_routes")?;
        for code in ["needs_spec", "unknown"] {
            routes
                .attr("STATUS")?
                .method("__setitem__", &[&self.text(code)?, &self.int(409)?])?;
        }
        Ok(())
    }
}

/// Bind a native write route that applies its own role and scope checks.
pub(in crate::keeper_policy::refresh_preview::python) fn bind_write_route(
    py: &Python,
    verb: &str,
    callback: &'static MethodDef,
    payload: &Object<'_>,
) -> Result<()> {
    let name = py.text(verb)?;
    let routes = py.module("plangraph.keeper.api_routes")?;
    routes.attr("WRITE_VERBS")?.method("add", &[&name])?;
    let route = py.scoped_callable(callback, payload)?;
    routes
        .attr("ROUTER_VERBS")?
        .method("__setitem__", &[&name, &route])?;
    Ok(())
}

/// Call a method of a Keeper object. `None` leaves its Python exception pending with its type, so
/// a refusal and a lost database connection go the Keeper's normal way.
pub(in crate::keeper_policy::refresh_preview::python) fn keeper<'py>(
    object: &Object<'py>,
    name: &str,
    args: &[&Object<'py>],
) -> Result<Option<Object<'py>>> {
    object.attr(name)?.call_preserving_error(args, || Ok(()))
}

/// The one question of every claim: nothing for an item without a writer, a running item or a
/// whole packet.
fn judge<'py>(
    py: &'py Python,
    store: &Object<'py>,
    key: &str,
    settings: &Object<'py>,
) -> Result<Option<Option<Missing>>> {
    let Some(item) = keeper(store, "_item", &[&py.text(key)?])? else {
        return Ok(None);
    };
    let item: Value = item.decode_json()?;
    if !item.is_null() && (item["kind"] != "lane" || item["state"] != "open") {
        return Ok(Some(None));
    }
    let Some((project, _)) = key.split_once(':') else {
        return Ok(Some(None));
    };
    let answer = read_packet(py, store, project, key)?;
    let Some((word, detail)) = answer.problem() else {
        return Ok(Some(None));
    };
    Ok(Some(Some(Missing {
        word,
        detail: detail.to_owned(),
        refuse: spec_gate::refuses(&settings.decode_json()?, project),
    })))
}

/// Read the packet at the tip of main of the repository Keeper has for the project.
fn read_packet<'py>(
    py: &'py Python,
    store: &Object<'py>,
    project: &str,
    key: &str,
) -> Result<Answer> {
    let unknown = |why: &str| Ok(Answer::Unknown(why.to_owned()));
    let git = store.method("_adapter", &[&py.text("git")?])?;
    if !git.truth()? {
        return unknown("the Keeper has no Git adapter");
    }
    let project = py.text(project)?;
    let repo = git.method("repo_path", &[&project])?;
    if !repo.truth()? {
        return unknown("the project has no repository in the Keeper config");
    }
    let reference = git.method("repo_ref", &[&project])?;
    let timing = py.module("plangraph.keeper.timing")?;
    // One point in time for the whole gate: ten seconds from now, or the end of the claim's own
    // budget when that is earlier. Fetch, pin and read each ask it first.
    let left: f64 = timing
        .method("io_timeout", &[&py.json(&10.0)?])?
        .decode_json()?;
    let deadline = Instant::now() + Duration::from_secs_f64(left);
    let unlocked = timing.method("outside_request_lock", &[])?;
    py.with(&unlocked, |_| {
        // Taken with the lock free: the wait for it is not given back to the budget.
        let rest = deadline.saturating_duration_since(Instant::now());
        if rest.is_zero() {
            return Ok(Answer::late());
        }
        // The adapter's Git calls take their time limits from this budget.
        let budget = timing.method("io_budget", &[&py.json(&rest.as_secs_f64())?])?;
        py.with(&budget, |_| {
            // A failed fetch is no failed read: main is pinned from what is here.
            if keeper(&git, "_maybe_fetch", &[&repo])?.is_none() {
                py.clear_exception();
            }
            if Instant::now() >= deadline {
                return Ok(Answer::late());
            }
            let Some(head) = keeper(&git, "ref_commit", &[&repo, &reference])? else {
                py.clear_exception();
                return unknown("main of the project's repository is unreadable");
            };
            let (repo, head) = (py.decode(&repo)?, py.decode(&head)?);
            Ok(py.native(|| spec_gate::packet(Path::new(&repo), &head, key, deadline)))
        })
    })
}

/// Keep the one record of a claim without a packet; the caller holds the write transaction.
fn audit<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    key: &str,
    missing: &Missing,
) -> Result<Option<()>> {
    let mode = if missing.refuse { "refuse" } else { "notice" };
    let message = format!("mode={mode} {}", missing.detail);
    let row = keeper(
        store,
        "_audit",
        &[
            principal,
            &py.text("spec_gate")?,
            &py.text(key)?,
            &py.module("builtins")?.attr("True")?,
            &py.text(missing.word)?,
            &py.text(&message)?,
        ],
    )?;
    Ok(row.map(drop))
}

/// Keep the record of a refused claim in its own write transaction; an exception rolls it back.
fn record<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    key: &str,
    missing: &Missing,
) -> Result<Option<()>> {
    let stack = py.module("contextlib")?.method("ExitStack", &[])?;
    let exit = stack.attr("__exit__")?;
    let builtins = py.module("builtins")?;
    let none = builtins.attr("None")?;
    let abort = builtins.attr("RuntimeError")?;
    let commit = py.arguments(&[&none, &none, &none])?;
    let rollback = py.arguments(&[&abort, &abort.call(&[], &[])?, &none])?;
    let Some(transaction) = keeper(store, "_write", &[])? else {
        return Ok(None);
    };
    if keeper(&stack, "enter_context", &[&transaction])?.is_none() {
        return Ok(None);
    }
    match audit(py, store, principal, key, missing) {
        Ok(Some(())) => {}
        Ok(None) => return py.unwind_error(&exit, &rollback).map(|_| None),
        Err(error) => {
            py.rollback(&exit, &rollback);
            return Err(error);
        }
    }
    Ok(exit.forward_preserving_error(&commit, || Ok(()))?.map(drop))
}

/// `_prepare_claim(self, principal, key, ...)` runs before the write lock for every claim: a
/// refused claim stops here.
unsafe extern "C" fn prepare(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |py, payload, args| {
        let original = payload.tuple_at(0)?;
        let Some(found) = original.forward_preserving_error(&args, || Ok(()))? else {
            return Ok(None);
        };
        let key = py.decode(&args.tuple_at(2)?)?;
        PENDING.with_borrow_mut(|pending| pending.remove(&key));
        // An item that is not open for a claim returns nothing: a live claim is never asked.
        if !found.truth()? || FOR_SPEC.get() {
            return Ok(Some(found));
        }
        let store = args.tuple_at(0)?;
        let Some(judged) = judge(py, &store, &key, &payload.tuple_at(1)?)? else {
            return Ok(None);
        };
        // A claim past its preflight budget answers as the Store does, before any write.
        let timing = py.module("plangraph.keeper.timing")?;
        if keeper(&timing, "check_io_deadline", &[&py.text("spec gate")?])?.is_none() {
            return Ok(None);
        }
        let Some(missing) = judged else {
            return Ok(Some(found));
        };
        if !missing.refuse {
            PENDING.with_borrow_mut(|pending| pending.insert(key, missing));
            return Ok(Some(found));
        }
        if record(py, &store, &args.tuple_at(1)?, &key, &missing)?.is_none() {
            return Ok(None);
        }
        refused(py, missing.word, &format!("{key}: {}", missing.detail))
    })
}

/// `_commit_claim(self, principal, key, ...)` records a noticed claim with the claim it commits.
unsafe extern "C" fn commit(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |py, payload, args| {
        let original = payload.tuple_at(0)?;
        let Some(reply) = original.forward_preserving_error(&args, || Ok(()))? else {
            return Ok(None);
        };
        let key = py.decode(&args.tuple_at(2)?)?;
        if let Some(missing) = PENDING.with_borrow_mut(|pending| pending.remove(&key)) {
            if audit(py, &args.tuple_at(0)?, &args.tuple_at(1)?, &key, &missing)?.is_none() {
                return Ok(None);
            }
        }
        Ok(Some(reply))
    })
}
