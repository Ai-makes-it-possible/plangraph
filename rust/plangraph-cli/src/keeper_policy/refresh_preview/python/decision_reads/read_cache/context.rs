//! Queue cold diagnostic work indexes and use the existing warm cache.
use super::{state_at, storage, Object, Python, Raw, Result, REQUEST};
use crate::keeper_policy::refresh_preview::python::batch::{invoke, method};
use pyo3::{prelude::*, types::PyDict};
use std::{
    collections::BTreeMap,
    ptr,
    sync::{mpsc, Arc, Mutex},
    thread,
};

const COLLECTOR: &str = "_native_cold_work_index_collector";
const STATE: &std::ffi::CStr = c"keeper.cold-work-index-collector";
const PENDING: &str = "work index first refresh pending";
const FIRST_REFRESH: &str = "first_refresh_pending";
type Key = (String, String);
static READY_ITEMS: super::MethodDef =
    super::head::keywords(c"native_read_ready_items", ready_items);

#[derive(Clone)]
enum FirstLook {
    Complete,
    Queued(String),
    Failed(String),
}

struct Job {
    key: Key,
    git: Py<PyAny>,
    project: Py<PyAny>,
}

struct Collector {
    looks: Arc<Mutex<BTreeMap<Key, FirstLook>>>,
    send: mpsc::Sender<Job>,
}

impl Collector {
    /// Keep each repository pending until an index refresh completes without problems.
    fn start() -> std::io::Result<Self> {
        let (send, jobs) = mpsc::channel::<Job>();
        let looks = Arc::new(Mutex::new(BTreeMap::new()));
        let pending = Arc::clone(&looks);
        thread::Builder::new()
            .name("keeper-cold-work-index".into())
            .spawn(move || {
                for Job { key, git, project } in jobs {
                    pyo3::Python::attach(|py| {
                        let git = git.into_bound(py);
                        let project = project.into_bound(py);
                        let result = (|| -> PyResult<FirstLook> {
                            let sources = py.import("plangraph.keeper.context_sources")?;
                            let options = PyDict::new(py);
                            options.set_item("fresh", true)?;
                            let index = sources
                                .getattr("work_index")?
                                .call((git, project), Some(&options))?;
                            if index.is_none() {
                                return Ok(FirstLook::Failed(
                                    "repository index unavailable".into(),
                                ));
                            }
                            if index.get_item("stale")?.is_truthy()? {
                                return Ok(FirstLook::Failed(index.get_item("reason")?.extract()?));
                            }
                            Ok(FirstLook::Complete)
                        })();
                        let outcome = result.unwrap_or_else(|_| {
                            eprintln!("keeper: cold work index refresh failed");
                            FirstLook::Failed("repository index refresh failed".into())
                        });
                        pending.lock().unwrap().insert(key, outcome);
                    });
                }
            })?;
        Ok(Self { looks, send })
    }

    /// Keep the last failure visible while the next refresh is queued.
    fn queue(&self, job: Job) -> Option<String> {
        let mut looks = self.looks.lock().unwrap();
        let mut reason = match looks.get(&job.key) {
            Some(FirstLook::Complete) => return None,
            Some(FirstLook::Queued(reason)) => return Some(reason.clone()),
            Some(FirstLook::Failed(reason)) => reason.clone(),
            None => "refresh queued".into(),
        };
        let key = job.key.clone();
        let status = if self.send.send(job).is_ok() {
            FirstLook::Queued(reason.clone())
        } else {
            reason = "could not queue repository index refresh".into();
            FirstLook::Failed(reason.clone())
        };
        looks.insert(key, status);
        Some(reason)
    }

    /// Honor a queued or failed first scan even if another path populated the cache.
    fn pending(
        &self,
        git: &Object<'_>,
        project: &Object<'_>,
        key: Key,
        cached_complete: bool,
        has_origin: impl FnOnce() -> Result<bool>,
    ) -> Result<Option<String>> {
        let look = self.looks.lock().unwrap().get(&key).cloned();
        match look {
            Some(FirstLook::Complete) => return Ok(None),
            Some(FirstLook::Queued(reason)) => return Ok(Some(reason)),
            None if cached_complete => {
                self.looks.lock().unwrap().insert(key, FirstLook::Complete);
                return Ok(None);
            }
            None if !has_origin()? => return Ok(None),
            _ => {}
        }
        Ok(pyo3::Python::attach(|attached| {
            self.queue(Job {
                key,
                git: git.to_bound(attached).unbind(),
                project: project.to_bound(attached).unbind(),
            })
        }))
    }
}

/// Bind the cold index collector and propagate its pending sources to ready rows.
pub(super) fn install(py: &Python) -> Result<()> {
    static INDEX: super::MethodDef = method(c"native_read_work_index", index);
    static INDEXES: super::MethodDef = super::head::keywords(c"native_read_work_indexes", indexes);
    let sources = py.module("plangraph.keeper.context_sources")?;
    sources.set(
        "work_index_cached",
        &py.scoped_callable(&INDEX, &sources.attr("work_index_cached")?)?,
    )?;
    let context = py
        .module("plangraph.keeper.store_context")?
        .attr("ContextMixin")?;
    super::wrap(py, &context, "_work_indexes", &INDEXES)?;
    super::wrap(py, &context, "_ready_items", &READY_ITEMS)
}

/// Schedule the first origin fetch off the diagnostic request thread.
unsafe extern "C" fn index(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        if !REQUEST.with_borrow(Option::is_some) {
            return original.forward_keywords(&args, ptr::null_mut());
        }
        let git = args.tuple_at(0)?;
        let project = args.tuple_at(1)?;
        let sources = py.module("plangraph.keeper.context_sources")?;
        let key = sources.method("_repo_ref", &[&git, &project])?;
        let repo = key.tuple_at(0)?;
        if !repo.truth()? {
            return original.forward_keywords(&args, ptr::null_mut());
        }
        let cache = git.attr_or_none("_context_work_index")?;
        let none = py.module("builtins")?.attr("None")?;
        let hit = if cache.truth()? {
            cache.method("get", &[&key])?
        } else {
            none.owned()
        };
        let cached_complete = hit.value != none.value
            && !hit
                .tuple_at(1)?
                .method("__getitem__", &[&py.text("stale")?])?
                .truth()?;
        let capsule = storage(&git, COLLECTOR, STATE, || {
            Collector::start().map_err(|_| "cannot start work index collector".into())
        })?;
        // This capsule name is used only for Collector.
        let collector = unsafe { state_at::<Collector>(&capsule, STATE)? };
        let has_origin = || {
            sources
                .method(
                    "_ok",
                    &[&git, &repo, &py.json(&["remote", "get-url", "origin"])?],
                )?
                .truth()
        };
        let Some(reason) = collector.pending(
            &git,
            &project,
            key.decode_json()?,
            cached_complete,
            has_origin,
        )?
        else {
            return original.forward_keywords(&args, ptr::null_mut());
        };
        REQUEST.with_borrow_mut(|request| request.as_mut().unwrap().work_index_pending = true);
        py.json(&serde_json::json!({
            "origin_stale": true,
            "stale": true,
            FIRST_REFRESH: true,
            "reason": reason,
        }))
        .map(Some)
    })
}

/// Mark all home projects uncertain while a scanned source could still reveal a delivery.
unsafe extern "C" fn indexes(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let indexes = original.forward_keywords(&args, kwargs)?;
        if let Some(indexes) = indexes.as_ref().filter(|_| {
            REQUEST.with_borrow(|request| request.as_ref().is_some_and(|r| r.work_index_pending))
        }) {
            if let Err(err) = pyo3::Python::attach(|py| mark_pending(&indexes.to_bound(py))) {
                pyo3::Python::attach(|py| err.restore(py));
                return Err(py.error("mark pending Keeper delivery sources"));
            }
        }
        Ok(indexes)
    })
}

/// Preserve known delivery facts, and annotate only request-local copies of the indexes.
fn mark_pending(indexes: &Bound<'_, PyAny>) -> PyResult<()> {
    let indexes = indexes.cast::<PyDict>()?;
    let mut pending = Vec::new();
    for (name, index) in indexes.iter() {
        if let Ok(index) = index.cast::<PyDict>() {
            if index
                .get_item(FIRST_REFRESH)?
                .map(|pending| pending.is_truthy())
                .transpose()?
                .unwrap_or_default()
            {
                let name = name.extract::<String>()?;
                let reason: String = index.get_item("reason")?.unwrap().extract()?;
                pending.push(format!("{name} ({reason})"));
            }
        }
    }
    if pending.is_empty() {
        return Ok(());
    }
    let reason = format!("{PENDING}: {}", pending.join(", "));
    let original = indexes.copy()?;
    for (name, index) in original.iter() {
        let copy = if index.is_none() {
            let copy = PyDict::new(index.py());
            copy.set_item("origin_stale", true)?;
            copy
        } else {
            index.cast::<PyDict>()?.copy()?
        };
        copy.set_item("stale", true)?;
        copy.set_item("reason", &reason)?;
        indexes.set_item(name, copy)?;
    }
    Ok(())
}

/// Surface a failed decision look before ready groups and formats the candidate rows.
unsafe extern "C" fn ready_items(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let rows = original.forward_keywords(&args, kwargs)?;
        let cause = REQUEST.with_borrow(|request| {
            let view = request.as_ref()?.decisions.as_ref()?;
            view.commit.is_none().then_some(view.failed).flatten()
        });
        if let (Some(rows), Some(cause)) = (&rows, cause) {
            if let Err(err) =
                pyo3::Python::attach(|py| mark_decisions_unknown(&rows.to_bound(py), cause))
            {
                pyo3::Python::attach(|py| err.restore(py));
                return Err(py.error("mark missing Keeper decisions"));
            }
        }
        Ok(rows)
    })
}

/// Keep verified delivery and reconciliation facts while marking the decision facts unknown.
fn mark_decisions_unknown(rows: &Bound<'_, PyAny>, cause: &str) -> PyResult<()> {
    let status = PyDict::new(rows.py());
    status.set_item("status", "unknown")?;
    status.set_item("cause", cause)?;
    let reason = format!("decisions unknown: {cause}");
    for row in rows.try_iter()? {
        let row = row?;
        row.set_item("decisions_status", &status)?;
        if row.get_item("ready_status")?.eq("ready")? {
            row.set_item("ready_status", "unknown")?;
        }
        let context = row.get_item("context")?;
        let stale = context.get_item("stale")?.extract::<Option<String>>()?;
        context.set_item(
            "stale",
            stale.map_or_else(|| reason.clone(), |stale| format!("{stale} | {reason}")),
        )?;
    }
    Ok(())
}
