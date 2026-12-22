//! Install the per-item feeder start budget on the Keeper: one POST route and one read route.
//! Its records are typed events in the Keeper journal, judged by the evaluator in `policy`.
use super::{
    batch::{invoke, method},
    MethodDef, Object, Python, Raw, Result,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;

mod input;
mod ops;
mod policy;
use policy::{History, Row};

static WRITE: MethodDef = method(c"native_feeder_backoff_write", write);
static READ: MethodDef = method(c"native_feeder_backoff_read", read);
static TEXT: MethodDef = method(c"native_feeder_backoff_text", text);
const VERB: &str = "feeder_backoff";
const ROWS: &str = "SELECT seq,ts,actor,key,type,payload FROM events";
const TYPES: &str = "type IN ('feeder_reserved','feeder_dispatched','feeder_settled',\
                     'feeder_stopped','feeder_released')";

/// Register the journal types and both routes in the running Keeper.
pub(in super::super) fn install(py: &Python) -> Result<()> {
    let builtins = py.module("builtins")?;
    for name in ["plangraph.keeper.schema", "plangraph.keeper.events"] {
        let module = py.module(name)?;
        let mut types: Vec<String> = module.attr("EVENT_TYPES")?.decode_json()?;
        for kind in policy::TYPES {
            if !types.iter().any(|known| known == kind) {
                types.push(kind.into());
            }
        }
        module.set(
            "EVENT_TYPES",
            &builtins.method("tuple", &[&py.json(&types)?])?,
        )?;
    }
    let none = builtins.attr("None")?;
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
            now: store.method("now", &[])?.decode_json()?,
        })
    }

    fn query(&self, sql: &str, key: Option<&str>) -> Result<Vec<Value>> {
        let py = self.py;
        let params = match key {
            Some(key) => py.arguments(&[&py.text(key)?])?,
            None => py.arguments(&[])?,
        };
        let cursor = self
            .store
            .attr("conn")?
            .method("execute", &[&py.text(sql)?, &params])?;
        let builtins = py.module("builtins")?;
        let rows = builtins.method("map", &[&builtins.attr("dict")?, &cursor])?;
        builtins.method("list", &[&rows])?.decode_json()
    }

    fn rows(&self, key: Option<&str>) -> Result<Vec<Row>> {
        let filter = if key.is_some() { "key=? AND " } else { "" };
        self.query(&format!("{ROWS} WHERE {filter}{TYPES} ORDER BY seq"), key)?
            .into_iter()
            .map(|row| serde_json::from_value(row).map_err(|err| format!("feeder journal: {err}")))
            .collect()
    }

    fn history(&self, key: &str) -> Result<History> {
        History::read(&self.rows(Some(key))?)
    }

    fn item(&self, key: &str) -> Result<Option<Item<'py>>> {
        let row = self.store.method("_item", &[&self.py.text(key)?])?;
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
        self.store.method(
            "_guarded_touch",
            &[&self.py.text(key)?, &states, &self.py.json(&epoch)?],
        )?;
        Ok(Ok(Value::Null))
    }

    fn append(&self, key: &str, kind: &str, payload: Value) -> Result<()> {
        self.store.method(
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

    /// Every item with feeder history that the caller may see, under today's input.
    fn view(&self, project: Option<&str>) -> Answer {
        let visible =
            |name: &str| self.role == "router" || self.projects.iter().any(|scoped| scoped == name);
        if project.is_some_and(|name| !visible(name)) {
            return refuse("forbidden", "not scoped to the project");
        }
        let mut rows: BTreeMap<String, Vec<Row>> = BTreeMap::new();
        for row in self.rows(None)? {
            let name = row.key.split(':').next().unwrap_or_default();
            if visible(name) && project.is_none_or(|wanted| wanted == name) {
                rows.entry(row.key.clone()).or_default().push(row);
            }
        }
        let mut items = serde_json::Map::new();
        for (key, rows) in rows {
            let Some(item) = self.item(&key)? else {
                continue;
            };
            let history = History::read(&rows)?;
            let state = history.state(&self.input(&key, &item)?, self.now as i64);
            items.insert(key, history.view(&state));
        }
        Ok(Ok(
            json!({"now":policy::iso(self.now as i64),"limits":policy::limits(),"items":items}),
        ))
    }
}

/// Leave the store transaction; a failure is thrown in so that it rolls back.
fn leave(py: &Python, manager: &Object<'_>, failed: bool) -> Result<()> {
    let builtins = py.module("builtins")?;
    let none = builtins.attr("None")?;
    if failed {
        let kind = builtins.attr("RuntimeError")?;
        let error = kind.call(&[&py.text("feeder_backoff rollback")?], &[])?;
        manager.method("__exit__", &[&kind, &error, &none])?;
    } else {
        manager.method("__exit__", &[&none, &none, &none])?;
    }
    Ok(())
}

/// POST: `(store, principal, body, need)`; the claimant is checked inside the transaction.
unsafe extern "C" fn write(data: Raw, args: Raw) -> Raw {
    invoke(data, args, |py, _, args| {
        let store = args.tuple_at(0)?;
        let principal = args.tuple_at(1)?;
        let body: Value = args.tuple_at(2)?.decode_json()?;
        let manager = store.method("_write", &[])?;
        manager.method("__enter__", &[])?;
        if store
            .attr("_check_principal")?
            .call_preserving_error(&[&principal], || leave(py, &manager, true))?
            .is_none()
        {
            return Ok(None);
        }
        let answer = Caller::new(py, &store, &principal).and_then(|caller| caller.apply(&body));
        leave(py, &manager, !matches!(answer, Ok(Ok(_))))?;
        match answer? {
            Ok(reply) => py.json(&reply).map(Some),
            Err(Refusal(code, message)) => super::delivery::refused(py, code, &message),
        }
    })
}

/// GET: `(store, principal, project)`; no event, claim, incident or audit row is written.
unsafe extern "C" fn read(data: Raw, args: Raw) -> Raw {
    invoke(data, args, |py, _, args| {
        let store = args.tuple_at(0)?;
        let principal = args.tuple_at(1)?;
        let project: Option<String> = args.tuple_at(2)?.decode_json()?;
        if store
            .attr("_check_principal")?
            .call_preserving_error(&[&principal], || Ok(()))?
            .is_none()
        {
            return Ok(None);
        }
        match Caller::new(py, &store, &principal)?.view(project.as_deref())? {
            Ok(reply) => py.json(&reply).map(Some),
            Err(Refusal(code, message)) => super::delivery::refused(py, code, &message),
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
