//! Install the per-item feeder start budget on the Keeper: one POST route and one read route.
//! Its records are tagged rows in the Keeper journal, judged by the evaluator in `policy`.
use super::{
    batch::{invoke, method},
    MethodDef, Object, Python, Raw, Result,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::Instant;

mod attempt_filter;
mod input;
mod ops;
mod policy;
use policy::{History, Row};

static WRITE: MethodDef = method(c"native_feeder_backoff_write", write);
static READ: MethodDef = method(c"native_feeder_backoff_read", read);
static TEXT: MethodDef = method(c"native_feeder_backoff_text", text);
const VERB: &str = "feeder_backoff";
/// A frozen ledger kind the replay ignores, so the offline verifier accepts feeder records.
const LEDGER: &str = "apply_revoked";
const ROWS: &str = "SELECT e.seq,e.ts,e.actor,e.key,e.type,e.payload FROM events e";
/// Stands for a Python exception left pending, so its class reaches the HTTP handler.
const RAISED: &str = "feeder_backoff: Python exception pending";

/// Register both routes in the running Keeper.
pub(in super::super) fn install(py: &Python) -> Result<()> {
    let none = py.module("builtins")?.attr("None")?;
    let routes = py.module("plangraph.keeper.api_routes")?;
    let verb = py.text(VERB)?;
    for (table, definition) in [("ROLE_CHECKED_VERBS", &WRITE), ("READ_CALLS", &READ)] {
        let route = py.scoped_callable(definition, &none)?;
        routes
            .attr(table)?
            .method("__setitem__", &[&verb, &route])?;
    }
    for set in ["READ_VERBS", "WRITE_VERBS"] {
        routes.attr(set)?.method("add", &[&verb])?;
    }
    py.module("plangraph.keeper.fmt")?
        .set("feeder_backoff_text", &py.scoped_callable(&TEXT, &none)?)
}

/// Call a Keeper function and keep its refusal or lost-connection error as raised.
fn raising<'py>(target: &Object<'py>, name: &str, args: &[&Object<'py>]) -> Result<Object<'py>> {
    target
        .attr(name)?
        .call_preserving_error(args, || Ok(()))?
        .ok_or_else(|| RAISED.into())
}

/// A domain refusal, decided before anything is appended.
struct Refusal(&'static str, String);
type Answer = Result<std::result::Result<Value, Refusal>>;

fn refuse(code: &'static str, message: impl Into<String>) -> Answer {
    Ok(Err(Refusal(code, message.into())))
}
struct Caller<'a, 'py> {
    py: &'py Python,
    store: &'a Object<'py>,
    principal: &'a Object<'py>,
    name: String,
    role: String,
    projects: Vec<String>,
    now: f64,
    /// When the request's spec reads must be over.
    git_until: Instant,
}

/// A live item row with its claim.
struct Item<'py> {
    row: Object<'py>,
    project: String,
    state: String,
    epoch: u64,
    claimed_by: Option<String>,
}

impl<'a, 'py> Caller<'a, 'py> {
    fn new(py: &'py Python, store: &'a Object<'py>, principal: &'a Object<'py>) -> Result<Self> {
        Ok(Self {
            py,
            store,
            principal,
            name: principal.attr("name")?.decode_json()?,
            role: principal.attr("role")?.decode_json()?,
            projects: principal.attr("projects")?.decode_json()?,
            now: raising(store, "now", &[])?.decode_json()?,
            git_until: Instant::now() + input::GIT_LIMIT,
        })
    }

    fn query(&self, sql: &str, param: Option<&str>) -> Result<Vec<Value>> {
        let py = self.py;
        let params = match param {
            Some(param) => py.arguments(&[&py.text(param)?])?,
            None => py.arguments(&[])?,
        };
        let cursor = raising(
            &self.store.attr("conn")?,
            "execute",
            &[&py.text(sql)?, &params],
        )?;
        let builtins = py.module("builtins")?;
        let rows = builtins.method("map", &[&builtins.attr("dict")?, &cursor])?;
        raising(&builtins, "list", &[&rows])?.decode_json()
    }

    /// Feeder records in sequence order; `filter` is a `WHERE` clause with at most one parameter.
    fn rows(&self, filter: &str, param: Option<&str>) -> Result<Vec<Row>> {
        // An unreleased form used the record kinds as event types; no journal should hold one.
        let types = [
            LEDGER,
            policy::RESERVED,
            policy::DISPATCHED,
            policy::SETTLED,
            policy::STOPPED,
            policy::RELEASED,
        ]
        .map(|kind| format!("'{kind}'"));
        let types = format!("e.type IN ({})", types.join(","));
        let sql = format!("{ROWS} {filter} AND {types} ORDER BY e.seq");
        let mut rows = Vec::new();
        for row in self.query(&sql, param)? {
            if row["type"] != LEDGER {
                let kind = row["type"].as_str().unwrap_or_default();
                let message = format!(
                    "the feeder journal holds a pre-release {kind} record, which is not read"
                );
                super::delivery::refused(self.py, "conflict", &message)?;
                return Err(RAISED.into());
            }
            rows.push(serde_json::from_value(row).map_err(|err| format!("feeder journal: {err}"))?);
        }
        Ok(rows)
    }

    fn history(&self, key: &str) -> Result<History> {
        History::read(&self.rows("WHERE e.key=?", Some(key))?)
    }

    fn item(&self, key: &str) -> Result<Option<Item<'py>>> {
        let row = raising(self.store, "_item", &[&self.py.text(key)?])?;
        if row.value == self.py.module("builtins")?.attr("None")?.value {
            return Ok(None);
        }
        let field = |name: &str| -> Result<Value> {
            row.method("get", &[&self.py.text(name)?])?.decode_json()
        };
        Ok(Some(Item {
            project: field("project")?.as_str().unwrap_or_default().into(),
            state: field("state")?.as_str().unwrap_or_default().into(),
            epoch: field("epoch")?.as_u64().unwrap_or_default(),
            claimed_by: field("claimed_by")?.as_str().map(str::to_owned),
            row,
        }))
    }

    /// The claimant's own project item.
    fn member(&self, key: &str) -> Result<std::result::Result<Item<'py>, Refusal>> {
        if !matches!(self.role.as_str(), "l1" | "worker") {
            return Ok(Err(Refusal(
                "forbidden",
                format!("role {:?} may not start items", self.role),
            )));
        }
        let Some(item) = self.item(key)? else {
            return Ok(Err(Refusal("not_found", format!("no item {key:?}"))));
        };
        if !self.projects.contains(&item.project) {
            return Ok(Err(Refusal(
                "forbidden",
                format!("not scoped to project {:?}", item.project),
            )));
        }
        Ok(Ok(item))
    }

    /// Require this caller's claim at `epoch` and hold the row for the transaction.
    fn hold(&self, key: &str, item: &Item<'_>, epoch: u64) -> Answer {
        if item.state != "claimed" {
            return refuse("bad_state", format!("{key} is {}, not claimed", item.state));
        }
        if item.epoch != epoch {
            return refuse(
                "epoch_stale",
                format!("{key}: claim epoch {epoch} is stale"),
            );
        }
        if item.claimed_by.as_deref() != Some(&self.name) {
            return refuse(
                "forbidden",
                format!("{key} is claimed by another principal"),
            );
        }
        let states = self
            .py
            .module("builtins")?
            .method("tuple", &[&self.py.json(&["claimed"])?])?;
        raising(
            self.store,
            "_guarded_touch",
            &[&self.py.text(key)?, &states, &self.py.json(&epoch)?],
        )?;
        Ok(Ok(Value::Null))
    }

    fn append(&self, key: &str, kind: &str, payload: Value) -> Result<()> {
        raising(
            self.store,
            "_append",
            &[
                self.principal,
                &self.py.text(key)?,
                &self.py.text(kind)?,
                &self.py.json(&payload)?,
                &self.py.json(&self.now)?,
            ],
        )?;
        Ok(())
    }

    /// Journal one feeder record, tagged with its kind.
    fn record(&self, key: &str, kind: &str, mut payload: Value) -> Result<()> {
        payload["kind"] = json!(kind);
        self.append(key, LEDGER, payload)
    }

    /// Every unfinished item with feeder history that the caller may see, under today's input.
    fn view(&self, project: Option<&str>) -> Answer {
        let visible =
            |name: &str| self.role == "router" || self.projects.iter().any(|scoped| scoped == name);
        if project.is_some_and(|name| !visible(name)) {
            return refuse("forbidden", "not scoped to the project");
        }
        let scope = if project.is_some() {
            " AND i.project=?"
        } else {
            ""
        };
        let open =
            format!("JOIN items i ON i.key=e.key WHERE i.state NOT IN ('done','cancelled'){scope}");
        let mut rows: BTreeMap<String, Vec<Row>> = BTreeMap::new();
        for row in self.rows(&open, project)? {
            if visible(row.key.split(':').next().unwrap_or_default()) {
                rows.entry(row.key.clone()).or_default().push(row);
            }
        }
        let mut found = Vec::new();
        for (key, rows) in rows {
            let Some(item) = self.item(&key)? else {
                continue;
            };
            let history = History::read(&rows)?;
            found.push((key, item, history));
        }
        let asked: Vec<_> = found
            .iter()
            .map(|(key, item, _)| (key.as_str(), item))
            .collect();
        let inputs = self.inputs(&asked)?;
        let mut items = serde_json::Map::new();
        for ((key, _, history), (mut input, answered)) in found.iter().zip(inputs) {
            if !answered {
                input.spec = history.last_spec();
            }
            let mut state = history.state(&input, self.now as i64);
            if !answered {
                // Held, spec not readable: the history stands as its last read packet left it.
                state.refusal = Some("feeder_spec_unavailable");
                state.next_eligible = None;
            }
            items.insert(key.clone(), history.view(&state));
        }
        Ok(Ok(
            json!({"now":policy::iso(self.now as i64),"limits":policy::limits(),"items":items}),
        ))
    }
}

/// POST: `(store, principal, body, need)`; the claimant is checked inside the transaction.
unsafe extern "C" fn write(data: Raw, args: Raw) -> Raw {
    invoke(data, args, |py, _, args| {
        let store = args.tuple_at(0)?;
        let principal = args.tuple_at(1)?;
        let body: Value = args.tuple_at(2)?.decode_json()?;
        let stack = py.module("contextlib")?.method("ExitStack", &[])?;
        let exit = stack.attr("__exit__")?;
        let builtins = py.module("builtins")?;
        let none = builtins.attr("None")?;
        let abort = builtins.attr("RuntimeError")?;
        // Prepared before the lock is taken, so a bridge failure can still roll back.
        let fallback = py.arguments(&[&abort, &abort.call(&[], &[])?, &none])?;
        let Some(transaction) = store
            .attr("_write")?
            .call_preserving_error(&[], || Ok(()))?
        else {
            return Ok(None);
        };
        if stack
            .attr("enter_context")?
            .call_preserving_error(&[&transaction], || Ok(()))?
            .is_none()
        {
            return Ok(None);
        }
        let answer = raising(&store, "_check_principal", &[&principal])
            .and_then(|_| Caller::new(py, &store, &principal)?.apply(&body));
        match answer {
            Ok(Ok(reply)) => {
                let committed = exit.call_preserving_error(&[&none, &none, &none], || Ok(()))?;
                committed.map(|_| py.json(&reply)).transpose()
            }
            Ok(Err(Refusal(code, message))) => {
                py.rollback(&exit, &fallback);
                super::delivery::refused(py, code, &message)
            }
            Err(error) if error == RAISED => py.unwind_error(&exit, &fallback),
            Err(error) => {
                py.rollback(&exit, &fallback);
                Err(error)
            }
        }
    })
}

/// GET: `(store, principal, project)`; no event, claim, incident or audit row is written.
unsafe extern "C" fn read(data: Raw, args: Raw) -> Raw {
    invoke(data, args, |py, _, args| {
        let store = args.tuple_at(0)?;
        let principal = args.tuple_at(1)?;
        let project: Option<String> = args.tuple_at(2)?.decode_json()?;
        let answer = raising(&store, "_check_principal", &[&principal])
            .and_then(|_| Caller::new(py, &store, &principal)?.view(project.as_deref()));
        match answer {
            Ok(Ok(reply)) => py.json(&reply).map(Some),
            Ok(Err(Refusal(code, message))) => super::delivery::refused(py, code, &message),
            Err(error) if error == RAISED => Ok(None),
            Err(error) => Err(error),
        }
    })
}

/// The text form of the read is its JSON.
unsafe extern "C" fn text(data: Raw, args: Raw) -> Raw {
    invoke(data, args, |py, _, args| {
        py.module("json")?
            .method("dumps", &[&args.tuple_at(0)?])
            .map(Some)
    })
}
