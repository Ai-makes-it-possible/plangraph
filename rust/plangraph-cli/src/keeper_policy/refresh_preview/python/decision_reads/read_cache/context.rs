//! Queue cold diagnostic work indexes and use the existing warm cache.
use super::{state_at, storage, Object, Python, Raw, Result, REQUEST};
use crate::keeper_policy::refresh_preview::python::batch::{invoke, method};
use pyo3::{prelude::*, types::PyDict};
use std::{
    collections::BTreeSet,
    ptr,
    sync::{mpsc, Arc, Mutex},
    thread,
};

const COLLECTOR: &str = "_native_cold_work_index_collector";
const STATE: &std::ffi::CStr = c"keeper.cold-work-index-collector";
const PENDING: &str = "work index first refresh pending";
type Key = (String, String);

struct Job {
    key: Key,
    git: Py<PyAny>,
    project: Py<PyAny>,
}

struct Collector {
    queued: Arc<Mutex<BTreeSet<Key>>>,
    send: mpsc::Sender<Job>,
}

impl Collector {
    fn start() -> std::io::Result<Self> {
        let (send, jobs) = mpsc::channel::<Job>();
        let queued = Arc::new(Mutex::new(BTreeSet::new()));
        let pending = Arc::clone(&queued);
        thread::Builder::new()
            .name("keeper-cold-work-index".into())
            .spawn(move || {
                for Job { key, git, project } in jobs {
                    pyo3::Python::attach(|py| {
                        let git = git.into_bound(py);
                        let project = project.into_bound(py);
                        let result = (|| -> PyResult<()> {
                            let sources = py.import("plangraph.keeper.context_sources")?;
                            let options = pyo3::types::PyDict::new(py);
                            options.set_item("fresh", true)?;
                            sources
                                .getattr("work_index")?
                                .call((git, project), Some(&options))?;
                            Ok(())
                        })();
                        pending.lock().unwrap().remove(&key);
                        if result.is_err() {
                            eprintln!("keeper: cold work index refresh failed");
                        }
                    });
                }
            })?;
        Ok(Self { queued, send })
    }

    fn queue(&self, job: Job) {
        let mut pending = self.queued.lock().unwrap();
        if !pending.insert(job.key.clone()) {
            return;
        }
        if let Err(mpsc::SendError(job)) = self.send.send(job) {
            pending.remove(&job.key);
        }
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
    super::wrap(py, &context, "_work_indexes", &INDEXES)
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
        let cache = git.attr_or_none("_context_work_index")?;
        if !repo.truth()? || (cache.truth()? && cache.method("__contains__", &[&key])?.truth()?) {
            return original.forward_keywords(&args, ptr::null_mut());
        }
        let origin = sources.method(
            "_ok",
            &[&git, &repo, &py.json(&["remote", "get-url", "origin"])?],
        )?;
        if !origin.truth()? {
            return original.forward_keywords(&args, ptr::null_mut());
        }
        if schedule(&git, &project, key.decode_json()?).is_err() {
            eprintln!("keeper: could not queue cold work index refresh");
        }
        REQUEST.with_borrow_mut(|request| request.as_mut().unwrap().work_index_pending = true);
        py.json(&serde_json::json!({
            "origin_stale": true,
            "stale": true,
            "reason": PENDING,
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
                .get_item("reason")?
                .map(|reason| reason.eq(PENDING))
                .transpose()?
                .unwrap_or_default()
            {
                pending.push(name.extract::<String>()?);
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

/// Queue a collector job held by the shared Git adapter.
fn schedule(git: &Object<'_>, project: &Object<'_>, key: Key) -> Result<()> {
    let capsule = storage(git, COLLECTOR, STATE, || {
        Collector::start().map_err(|_| "cannot start work index collector".into())
    })?;
    // This capsule name is used only for Collector.
    let collector = unsafe { state_at::<Collector>(&capsule, STATE)? };
    pyo3::Python::attach(|attached| {
        collector.queue(Job {
            key,
            git: git.to_bound(attached).unbind(),
            project: project.to_bound(attached).unbind(),
        });
    });
    Ok(())
}
