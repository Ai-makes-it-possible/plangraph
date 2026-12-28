//! Derive bounded, immutable HTTP views from one captured graph.
use serde_json::Value;
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Condvar, Mutex, OnceLock},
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
pub(in crate::keeper_policy) struct Views {
    derived: Mutex<State>,
    full_gzip: OnceLock<Result<Body, String>>,
}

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
    /// Keep the full compressed representation for the lifetime of the canonical generation.
    fn full_gzip(&self, body: &[u8], elapsed: &mut Duration) -> Result<Body, String> {
        self.full_gzip
            .get_or_init(|| {
                let started = Instant::now();
                let result = super::gzip::encode(body).map(Arc::from);
                *elapsed += started.elapsed();
                result
            })
            .clone()
    }

    /// Reuse an encoded body or elect one builder for this canonical key.
    pub(in crate::keeper_policy) fn get(&self, key: &str) -> View {
        let mut state = self.derived.lock().unwrap();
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
        let mut state = self.derived.lock().unwrap();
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

use super::{
    bridge::{Exception, SnapshotResult},
    cache::{bytes, Generation, Head},
    refuse,
    timing::{measured, Costs},
    Object, Python, Result as BridgeResult,
};
use std::time::{Duration, Instant};

pub(super) struct Selectors {
    filters: Option<Value>,
    pub text: bool,
    /// How old a kept generation this reader takes without a wait.
    pub max_age: Option<Duration>,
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
    let mut max_age = None;
    for field in [
        "open", "closed", "since", "fields", "blocks", "fmt", "max_age",
    ] {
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
        if field == "max_age" {
            let seconds = value.parse::<u64>().ok().filter(|seconds| {
                (1..=600).contains(seconds) && value.bytes().all(|byte| byte.is_ascii_digit())
            });
            let Some(seconds) = seconds else {
                refuse(py, "validation", field)?;
                return Ok(None);
            };
            max_age = Some(Duration::from_secs(seconds));
            continue;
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
    Ok(Some(Selectors {
        filters,
        text,
        max_age,
    }))
}

/// Encode a derived view once and copy canonical hits directly into the HTTP bytes object.
pub(super) fn encode<'py>(
    py: &'py Python,
    generation: &Generation,
    selectors: &Selectors,
    gzip: bool,
    costs: &mut Costs,
) -> BridgeResult<Option<Object<'py>>> {
    if !selectors.text && selectors.filters.is_none() {
        if gzip {
            let body = py.native(|| {
                generation
                    .views
                    .full_gzip(&generation.body, &mut costs.encode)
            })?;
            return bytes(py, &body).map(Some);
        }
        return bytes(py, &generation.body).map(Some);
    }
    let key = selectors
        .filters
        .as_ref()
        .map_or_else(|| "text".into(), Value::to_string);
    let body = if gzip {
        let gzip_key = format!("gzip:{key}");
        // Resolve identity first so a timed-out follower never leaves a gzip flight pending.
        let Some(body) = derived(py, generation, selectors, key, costs)? else {
            return Ok(None);
        };
        cached(py, &generation.views, gzip_key, costs, || {
            py.native(|| super::gzip::encode(&body)).map(Arc::from)
        })?
    } else {
        derived(py, generation, selectors, key, costs)?
    };
    body.map(|body| bytes(py, &body)).transpose()
}

/// Reuse the canonical filtered JSON or text view independently of its wire encoding.
fn derived(
    py: &Python,
    generation: &Generation,
    selectors: &Selectors,
    key: String,
    costs: &mut Costs,
) -> BridgeResult<Option<Body>> {
    cached(py, &generation.views, key, costs, || {
        if let Some(filters) = &selectors.filters {
            super::projection::encode(py, &generation.body, filters).map(Arc::from)
        } else {
            text_body(py, &generation.body)
        }
    })
}

/// Use the bounded derived cache and let one encoder serve all waiting callers.
fn cached(
    py: &Python,
    views: &Views,
    key: String,
    costs: &mut Costs,
    build: impl FnOnce() -> BridgeResult<Body>,
) -> BridgeResult<Option<Body>> {
    let body = match views.get(&key) {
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
            let result = build();
            costs.encode += started.elapsed();
            views.finish(key, work, result)?
        }
    };
    Ok(Some(body))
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
pub(super) fn prepare<'py>(
    py: &'py Python,
    server: &Object<'py>,
    publication: &Object<'py>,
    head: Head,
    captured: super::reads::Captured<'py>,
    costs: &mut Costs,
) -> SnapshotResult<'py, Generation> {
    let super::reads::Captured {
        graph,
        hosts,
        reads,
    } = captured;
    let io = py.module("plangraph.keeper.snapshot_io")?;
    let decorated = graph.method("copy", &[])?;
    let proxy = py.module("types")?.method("SimpleNamespace", &[])?;
    proxy.set("fleet", &publication.attr("fleet")?)?;
    let none = py.module("builtins")?.attr("None")?;
    proxy.set(
        "publish",
        &py.scoped_callable(&super::super::CONSTANT, &none)?,
    )?;
    io.method("_write", &[server, &decorated, &proxy, &none, &hosts])?;

    let started = Instant::now();
    let json = py.module("json")?;
    let body = py.decode(&json.method("dumps", &[&graph])?)?.into_bytes();
    let dumps_file = measured(&json.attr("dumps")?, "encode_ms")?;
    let file = py
        .decode(&Exception::call(&dumps_file, &[&decorated], &[])?)?
        .into_bytes();
    costs.encode += started.elapsed();
    let key = server.attr("config")?.attr_or_none("signing_key")?;
    let signature = if key.truth()? {
        let signer = py.module("plangraph.keeper.snapshot_sign")?;
        let sign = measured(&signer.attr("sign")?, "sign_ms")?;
        let signed = Exception::call(&sign, &[&bytes(py, &file)?, &key], &[])?;
        Some(py.decode(&signed)?.into_bytes())
    } else {
        None
    };
    Ok(Generation {
        head,
        reader_start: costs.reader_start,
        body,
        file,
        signature,
        views: Views::default(),
        reads,
    })
}

#[cfg(test)]
#[path = "views_tests.rs"]
mod tests;
