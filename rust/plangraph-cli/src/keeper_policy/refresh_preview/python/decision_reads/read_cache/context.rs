//! Queue cold diagnostic work indexes and use the existing warm cache.
use super::{state_at, storage, Object, Python, Raw, Result, REQUEST};
use crate::keeper_policy::refresh_preview::python::batch::{invoke, method};
use pyo3::prelude::*;
use std::{
    collections::BTreeSet,
    ptr,
    sync::{mpsc, Arc, Mutex},
    thread,
};

const COLLECTOR: &str = "_native_cold_work_index_collector";
const STATE: &std::ffi::CStr = c"keeper.cold-work-index-collector";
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

pub(super) fn install(py: &Python) -> Result<()> {
    static INDEX: super::MethodDef = method(c"native_read_work_index", index);
    let sources = py.module("plangraph.keeper.context_sources")?;
    sources.set(
        "work_index_cached",
        &py.scoped_callable(&INDEX, &sources.attr("work_index_cached")?)?,
    )
}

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
            "reason": "work index first refresh pending",
        }))
        .map(Some)
    })
}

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
