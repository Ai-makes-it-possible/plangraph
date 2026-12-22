//! Derive bounded, immutable HTTP views from one captured graph.
use chrono::DateTime;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Condvar, Mutex},
};

const ENTRIES: usize = 64;
const BYTES: usize = 64 * 1024 * 1024;

type Body = Arc<[u8]>;
#[derive(Default)]
pub(in crate::keeper_policy) struct Encode {
    result: Mutex<Option<Result<Body, String>>>,
    changed: Condvar,
}

impl Encode {
    /// Wait for one encoder within the caller's remaining budget.
    pub(in crate::keeper_policy) fn wait(&self, deadline: Instant) -> Option<Result<Body, String>> {
        self.changed
            .wait_timeout_while(
                self.result.lock().unwrap(),
                deadline.saturating_duration_since(Instant::now()),
                |result| result.is_none(),
            )
            .unwrap()
            .0
            .clone()
    }

    /// Wake every follower with this encode's result.
    fn complete(&self, result: Result<Body, String>) {
        *self.result.lock().unwrap() = Some(result);
        self.changed.notify_all();
    }
}

#[derive(Default)]
pub(in crate::keeper_policy) struct Views(Mutex<State>);

#[derive(Default)]
struct State {
    bodies: VecDeque<(String, Body)>,
    bytes: usize,
    pending: HashMap<String, Arc<Encode>>,
}

pub(in crate::keeper_policy) enum View {
    Hit(Body),
    Wait(Arc<Encode>),
    Build(Arc<Encode>),
}

impl Views {
    /// Reuse an encoded body or elect one builder for this canonical key.
    pub(in crate::keeper_policy) fn get(&self, key: &str) -> View {
        let mut state = self.0.lock().unwrap();
        if let Some(index) = state.bodies.iter().position(|(name, _)| name == key) {
            let entry = state.bodies.remove(index).unwrap();
            let body = Arc::clone(&entry.1);
            state.bodies.push_back(entry);
            return View::Hit(body);
        }
        if let Some(work) = state.pending.get(key) {
            return View::Wait(Arc::clone(work));
        }
        let work = Arc::new(Encode::default());
        state.pending.insert(key.to_owned(), Arc::clone(&work));
        View::Build(work)
    }

    /// Publish the body to followers and retain it only within both cache budgets.
    pub(in crate::keeper_policy) fn finish(
        &self,
        key: String,
        work: Arc<Encode>,
        result: Result<Body, String>,
    ) -> Result<Body, String> {
        let mut state = self.0.lock().unwrap();
        if let Ok(body) = &result {
            if body.len() <= BYTES {
                while state.bodies.len() >= ENTRIES || state.bytes + body.len() > BYTES {
                    state.bytes -= state.bodies.pop_front().unwrap().1.len();
                }
                state.bytes += body.len();
                state.bodies.push_back((key.clone(), Arc::clone(body)));
            }
        }
        work.complete(result.clone());
        state.pending.remove(&key);
        result
    }
}

/// Filter a previously validated full snapshot using the S1 response shape.
pub(in crate::keeper_policy) fn project(graph: &Value, filters: &Value) -> Value {
    let since = instant(&filters["since"]);
    let fields = filters["fields"].as_array();
    let selected: Vec<_> = graph["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| {
            let terminal = matches!(item["state"].as_str(), Some("done" | "cancelled"));
            !(terminal && !filters["open"].is_null() || !terminal && !filters["closed"].is_null())
                && since.is_none_or(|since| {
                    instant(&item["updated_at"])
                        .max(instant(&item["done_at"]))
                        .is_some_and(|stamp| stamp >= since)
                })
        })
        .collect();
    let wanted: HashSet<_> = selected
        .iter()
        .flat_map(|item| item["evidence"].as_array().into_iter().flatten())
        .filter(|record| record["kind"] == "decision")
        .filter_map(|record| record["ref"]["id"].as_str())
        .collect();
    let mut result = serde_json::Map::new();
    let mut returned = 0;
    for (name, block) in graph.as_object().unwrap() {
        if matches!(
            name.as_str(),
            "items" | "aliases" | "activity" | "decision_text" | "progress"
        ) && filters["blocks"]
            .as_array()
            .is_some_and(|names| !names.iter().any(|field| field == name))
        {
            continue;
        }
        let block = match name.as_str() {
            "items" => {
                returned = selected.len();
                Value::Array(
                    selected
                        .iter()
                        .map(|item| select_fields(item, fields))
                        .collect(),
                )
            }
            "activity" if since.is_some() => Value::Array(
                block
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|entry| instant(&entry["ts"]) >= since)
                    .cloned()
                    .collect(),
            ),
            "decision_text" => Value::Object(
                block
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter(|(id, _)| wanted.contains(id.as_str()))
                    .map(|(id, value)| (id.clone(), value.clone()))
                    .collect(),
            ),
            _ => block.clone(),
        };
        result.insert(name.clone(), block);
    }
    let mut echo = filters.clone();
    echo["total"] = json!(selected.len());
    echo["returned"] = json!(returned);
    result.insert("filter".into(), echo);
    Value::Object(result)
}

/// Keep selected fields plus the item identity.
fn select_fields(item: &Value, fields: Option<&Vec<Value>>) -> Value {
    let Some(fields) = fields else {
        return item.clone();
    };
    let mut projected = serde_json::Map::new();
    projected.insert("key".into(), item["key"].clone());
    for name in fields.iter().filter_map(Value::as_str) {
        if let Some(value) = item.get(name) {
            projected.insert(name.into(), value.clone());
        } else if name == "merged_on_default" {
            projected.insert(name.into(), Value::Bool(false));
        }
    }
    Value::Object(projected)
}

/// Decode the S1 UTC timestamp as an instant for inclusive comparisons.
fn instant(value: &Value) -> Option<i64> {
    DateTime::parse_from_rfc3339(value.as_str()?)
        .ok()
        .map(|stamp| stamp.timestamp_micros())
}

use super::{
    cache::{bytes, Generation, Head},
    refuse,
    timing::Costs,
    Object, Python, Result as BridgeResult,
};
use std::time::Instant;

pub(super) struct Selectors {
    filters: Option<Value>,
    pub text: bool,
}

impl Selectors {
    /// Identify the effective wire view without exposing query data.
    pub(super) fn label(&self) -> &'static str {
        if self.text {
            "text"
        } else if self.filters.is_some() {
            "filtered"
        } else {
            "full"
        }
    }
}

/// Apply the parked adapter's blank, repeat, selector and format rules.
pub(super) fn selectors(py: &Python, query: &Object<'_>) -> BridgeResult<Option<Selectors>> {
    let validate = py
        .module("plangraph.keeper.snapshot_filter")?
        .attr("_validate")?;
    let filters = py.dict()?;
    let list = py.module("builtins")?.method("list", &[])?;
    let mut text = false;
    for field in ["open", "closed", "since", "fields", "blocks", "fmt"] {
        let name = py.text(field)?;
        let values: Vec<String> = query.method("get", &[&name, &list])?.decode_json()?;
        let mut values = values.iter().filter(|value| !value.is_empty());
        let Some(value) = values.next() else {
            continue;
        };
        if values.next().is_some() {
            refuse(py, "validation", field)?;
            return Ok(None);
        }
        if field == "fmt" {
            text = value == "text";
            continue;
        }
        let one = py.dict()?;
        let value = py.text(value)?;
        one.method("__setitem__", &[&name, &value])?;
        if validate
            .call_preserving_error(&[&one], || Ok(()))?
            .is_none()
        {
            py.clear_exception();
            refuse(py, "validation", field)?;
            return Ok(None);
        }
        filters.method("__setitem__", &[&name, &value])?;
    }
    let raw: Value = filters.decode_json()?;
    if !raw["open"].is_null() && !raw["closed"].is_null() {
        refuse(py, "validation", "open closed")?;
        return Ok(None);
    }
    let filters = if filters.truth()? {
        if text {
            refuse(py, "validation", "fmt")?;
            return Ok(None);
        }
        Some(validate.call(&[&filters], &[])?.decode_json()?)
    } else {
        None
    };
    Ok(Some(Selectors { filters, text }))
}

/// Encode a derived view once and copy canonical hits directly into the HTTP bytes object.
pub(super) fn encode<'py>(
    py: &'py Python,
    generation: &Generation,
    selectors: &Selectors,
    costs: &mut Costs,
) -> BridgeResult<Option<Object<'py>>> {
    if !selectors.text && selectors.filters.is_none() {
        return bytes(py, &generation.body).map(Some);
    }
    let key = selectors
        .filters
        .as_ref()
        .map_or_else(|| "text".into(), Value::to_string);
    let body = match generation.views.get(&key) {
        View::Hit(body) => body,
        View::Wait(work) => {
            let deadline =
                super::timing::deadline().unwrap_or_else(|| Instant::now() + super::HTTP_WAIT);
            let Some(result) = py.native(|| work.wait(deadline)) else {
                return Ok(None);
            };
            result?
        }
        View::Build(work) => {
            let started = Instant::now();
            let result = if let Some(filters) = &selectors.filters {
                py.native(|| {
                    serde_json::to_vec(&project(&generation.graph, filters))
                        .map(Arc::from)
                        .map_err(|_| "encode snapshot view".into())
                })
            } else {
                text_body(py, &generation.body)
            };
            costs.encode += started.elapsed();
            generation.views.finish(key, work, result)?
        }
    };
    bytes(py, &body).map(Some)
}

/// Use the installed snapshot formatter for the previous release's text representation.
fn text_body(py: &Python, body: &[u8]) -> BridgeResult<Body> {
    let value = py.module("json")?.method("loads", &[&bytes(py, body)?])?;
    let text = py
        .module("plangraph.keeper.fmt")?
        .method("snapshot_text", &[&value])?;
    py.decode(&text).map(|text| Arc::from(text.into_bytes()))
}

/// Decorate a separate file graph through the existing fleet projection and prepare both entities.
pub(super) fn prepare(
    py: &Python,
    server: &Object<'_>,
    publication: &Object<'_>,
    head: Head,
    graph: &Object<'_>,
    hosts: &Object<'_>,
    costs: &mut Costs,
) -> BridgeResult<Generation> {
    let io = py.module("plangraph.keeper.snapshot_io")?;
    let decorated = graph.method("copy", &[])?;
    let proxy = py.module("types")?.method("SimpleNamespace", &[])?;
    proxy.set("fleet", &publication.attr("fleet")?)?;
    let none = py.module("builtins")?.attr("None")?;
    proxy.set(
        "publish",
        &py.scoped_callable(&super::super::CONSTANT, &none)?,
    )?;
    io.method("_write", &[server, &decorated, &proxy, &none, hosts])?;

    let started = Instant::now();
    let json = py.module("json")?;
    let body = py.decode(&json.method("dumps", &[graph])?)?.into_bytes();
    let file = py
        .decode(&json.method("dumps", &[&decorated])?)?
        .into_bytes();
    costs.encode += started.elapsed();
    let key = server.attr("config")?.attr_or_none("signing_key")?;
    let signature = if key.truth()? {
        let signer = py.module("plangraph.keeper.snapshot_sign")?;
        let Some(signed) = signer
            .attr("sign")?
            .call_preserving_error(&[&bytes(py, &file)?, &key], || Ok(()))?
        else {
            py.clear_exception();
            return Err("snapshot signing failed".into());
        };
        Some(py.decode(&signed)?.into_bytes())
    } else {
        None
    };
    let graph = py
        .native(|| serde_json::from_slice(&body))
        .map_err(|_| "invalid captured snapshot")?;
    Ok(Generation {
        head,
        graph,
        body,
        file,
        signature,
        views: Views::default(),
    })
}
