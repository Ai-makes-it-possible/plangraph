//! The Keeper's side of the spec gate (PLAN-CLAIM-GATE): the claim asks here, every other writer
//! start asks over `POST /v1/spec_gate`, and each start without a packet leaves one record in the
//! audit log.
#[cfg(test)]
mod tests;

use super::super::{
    batch::{invoke, method},
    delivery::refused,
    MethodDef, Object, Python, Raw, Result,
};
use super::direct::pin_default;
use crate::keeper_policy::spec_gate::{self, Answer};
use serde_json::{json, Value};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    path::Path,
};

static PREPARE: MethodDef = method(c"native_spec_prepare_claim", prepare);
static COMMIT: MethodDef = method(c"native_spec_commit_claim", commit);
static ROUTE: MethodDef = method(c"native_spec_gate_route", route);

thread_local! {
    /// The starts this request's preflight let pass in notice mode; the committed claim records them.
    static PENDING: RefCell<BTreeMap<String, Start>> = const { RefCell::new(BTreeMap::new()) };
    /// Set while this request claims an item to write or refresh its spec.
    static FOR_SPEC: Cell<bool> = const { Cell::new(false) };
}

/// A writer start without a proven packet.
struct Start {
    word: &'static str,
    detail: String,
    path: String,
    refuse: bool,
}

impl Python {
    /// Wrap the Store's claim and register the route of the other writer starts. `settings` is the
    /// Keeper config, read on every question.
    pub(in super::super::super) fn bind_spec_gate(
        &self,
        store: &Object<'_>,
        settings: &Object<'_>,
    ) -> Result<()> {
        let config: Value = settings.decode_json()?;
        for (project, entry) in config["repos"].as_object().into_iter().flatten() {
            if !matches!(
                entry["spec_gate"].as_str(),
                None | Some("notice" | "refuse")
            ) {
                eprintln!("keeper: spec_gate of {project} is not notice or refuse; using notice");
            }
        }
        let class = store.attr("__class__")?;
        let claims = self
            .module("builtins")?
            .method("hasattr", &[&class, &self.text("_prepare_claim")?])?
            .truth()?;
        if claims {
            let descriptor = self.module("functools")?.attr("partialmethod")?;
            for (name, callback) in [("_prepare_claim", &PREPARE), ("_commit_claim", &COMMIT)] {
                let payload = self.arguments(&[&class.attr(name)?, settings])?;
                let native = self.scoped_callable(callback, &payload)?;
                class.set(name, &descriptor.call(&[&native], &[])?)?;
            }
        } else {
            eprintln!("keeper: the store has no claim step; claims are not gated on a spec");
        }
        let name = self.text("spec_gate")?;
        let routes = self.module("plangraph.keeper.api_routes")?;
        routes.attr("WRITE_VERBS")?.method("add", &[&name])?;
        let route = self.scoped_callable(&ROUTE, settings)?;
        routes
            .attr("ROUTER_VERBS")?
            .method("__setitem__", &[&name, &route])?;
        for code in ["needs_spec", "unknown"] {
            routes
                .attr("STATUS")?
                .method("__setitem__", &[&self.text(code)?, &self.int(409)?])?;
        }
        Ok(())
    }
}

/// The one question of every writer start: nothing for an item without a writer, a running item
/// or a whole packet.
fn judge<'py>(
    py: &'py Python,
    store: &Object<'py>,
    key: &str,
    settings: &Object<'py>,
    path: &str,
) -> Result<Option<Start>> {
    let item: Value = store.method("_item", &[&py.text(key)?])?.decode_json()?;
    if !item.is_null() && (item["kind"] != "lane" || item["state"] != "open") {
        return Ok(None);
    }
    let Some((project, _)) = key.split_once(':') else {
        return Ok(None);
    };
    let answer = read_packet(py, store, project, key)?;
    let Some((word, detail)) = answer.problem() else {
        return Ok(None);
    };
    Ok(Some(Start {
        word,
        detail: detail.to_owned(),
        path: path.to_owned(),
        refuse: spec_gate::refuses(&settings.decode_json()?, project),
    }))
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
    let manager = timing.method("outside_request_lock", &[])?;
    py.with(&manager, |_| {
        let yes = py.module("builtins")?.attr("True")?;
        let Some(head) = pin_default(&git, &repo, &reference, &yes, py)? else {
            return unknown("main of the project's repository is unreadable");
        };
        let (repo, head) = (py.decode(&repo)?, py.decode(&head)?);
        Ok(py.native(|| spec_gate::packet(Path::new(&repo), &head, key)))
    })
}

/// Keep the one record of a start without a packet; the caller holds the write transaction.
fn record<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    key: &str,
    start: &Start,
) -> Result<()> {
    let mode = if start.refuse { "refuse" } else { "notice" };
    let message = format!("path={} mode={mode} {}", start.path, start.detail);
    store.method(
        "_audit",
        &[
            principal,
            &py.text("spec_gate")?,
            &py.text(key)?,
            &py.module("builtins")?.attr("True")?,
            &py.text(start.word)?,
            &py.text(&message)?,
        ],
    )?;
    Ok(())
}

/// `_prepare_claim(self, principal, key, ...)` runs before the write lock for every claim: a
/// refused start stops here.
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
        let Some(start) = judge(py, &store, &key, &payload.tuple_at(1)?, "claim")? else {
            return Ok(Some(found));
        };
        if !start.refuse {
            PENDING.with_borrow_mut(|pending| pending.insert(key, start));
            return Ok(Some(found));
        }
        let principal = args.tuple_at(1)?;
        py.with(&store.method("_write", &[])?, |_| {
            record(py, &store, &principal, &key, &start)
        })?;
        refused(py, start.word, &format!("{key}: {}", start.detail))
    })
}

/// `_commit_claim(self, principal, key, ...)` records a noticed start with the claim it commits.
unsafe extern "C" fn commit(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |py, payload, args| {
        let original = payload.tuple_at(0)?;
        let Some(reply) = original.forward_preserving_error(&args, || Ok(()))? else {
            return Ok(None);
        };
        let key = py.decode(&args.tuple_at(2)?)?;
        if let Some(start) = PENDING.with_borrow_mut(|pending| pending.remove(&key)) {
            record(py, &args.tuple_at(0)?, &args.tuple_at(1)?, &key, &start)?;
        }
        Ok(Some(reply))
    })
}

/// `POST /v1/spec_gate` as `(store, principal, body, need)`: `keys` and `path` ask for a writer
/// start, `claim_for_spec` claims to write a spec, `report_hours` counts the records.
unsafe extern "C" fn route(settings: Raw, args: Raw) -> Raw {
    invoke(settings, args, |py, settings, args| {
        let (store, principal) = (args.tuple_at(0)?, args.tuple_at(1)?);
        let request: Value = args.tuple_at(2)?.decode_json()?;
        let mut roles = vec![principal.owned()];
        for role in ["l1", "worker", "phase-worker", "spawner", "router"] {
            roles.push(py.text(role)?);
        }
        let allowed = store.attr("_require_role")?;
        let roles: Vec<&Object<'_>> = roles.iter().collect();
        if allowed.call_preserving_error(&roles, || Ok(()))?.is_none() {
            return Ok(None);
        }
        if let Some(key) = request["claim_for_spec"].as_str() {
            let claim = store.attr("claim")?;
            let key = store.method("resolve_key", &[&py.text(key)?])?;
            FOR_SPEC.set(true);
            let reply = claim.call_preserving_error(&[&principal, &key], || Ok(()));
            FOR_SPEC.set(false);
            return reply;
        }
        let router = py.decode(&principal.attr("role")?)? == "router";
        if let Some(hours) = request["report_hours"].as_u64() {
            let visible: Vec<String> = principal.attr("projects")?.decode_json()?;
            let mut rows = records(py, &store, hours)?;
            rows.retain(|(key, _)| {
                router
                    || key
                        .split_once(':')
                        .is_some_and(|(project, _)| visible.iter().any(|seen| seen == project))
            });
            return py.json(&spec_gate::report(&rows)).map(Some);
        }
        let keys: Vec<String> = serde_json::from_value(request["keys"].clone())
            .map_err(|_| "spec_gate needs keys, claim_for_spec or report_hours")?;
        let path = request["path"].as_str().unwrap_or("unnamed");
        let mut starts = Vec::new();
        for key in keys {
            let key = py.decode(&store.method("resolve_key", &[&py.text(&key)?])?)?;
            if !router {
                let project = key.split_once(':').map_or("", |(project, _)| project);
                let own = store.attr("_require_project")?;
                if own
                    .call_preserving_error(&[&principal, &py.text(project)?], || Ok(()))?
                    .is_none()
                {
                    return Ok(None);
                }
            }
            if let Some(start) = judge(py, &store, &key, &settings, path)? {
                starts.push((key, start));
            }
        }
        py.with(&store.method("_write", &[])?, |_| {
            starts
                .iter()
                .try_for_each(|(key, start)| record(py, &store, &principal, key, start))
        })?;
        let (refusals, notices): (Vec<_>, Vec<_>) =
            starts.iter().partition(|(_, start)| start.refuse);
        let line =
            |(key, start): &&(String, Start)| format!("{}: {key}: {}", start.word, start.detail);
        let refused = refusals.iter().map(line).collect::<Vec<_>>().join("; ");
        py.json(&json!({
            "refused": (!refused.is_empty()).then_some(refused),
            "notices": notices.iter().map(line).collect::<Vec<_>>(),
        }))
        .map(Some)
    })
}

/// The `(key, word)` of every record of the last `hours`.
fn records<'py>(py: &'py Python, store: &Object<'py>, hours: u64) -> Result<Vec<(String, String)>> {
    let now: f64 = store.method("now", &[])?.decode_json()?;
    let since = now - hours.min(24 * 366) as f64 * 3600.0;
    let since = store.method("_iso", &[&py.json(&since)?])?;
    let sql = "SELECT key || ' ' || code FROM audit_log \
               WHERE action='spec_gate' AND ts>=? ORDER BY id";
    let rows = store
        .attr("conn")?
        .method("execute", &[&py.text(sql)?, &py.arguments(&[&since])?])?
        .method("fetchall", &[])?;
    let first = py
        .module("operator")?
        .method("itemgetter", &[&py.int(0)?])?;
    let builtins = py.module("builtins")?;
    let texts = builtins.method("map", &[&first, &rows])?;
    let texts: Vec<String> = builtins.method("list", &[&texts])?.decode_json()?;
    Ok(texts
        .iter()
        .filter_map(|text| text.rsplit_once(' '))
        .map(|(key, word)| (key.to_owned(), word.to_owned()))
        .collect())
}
