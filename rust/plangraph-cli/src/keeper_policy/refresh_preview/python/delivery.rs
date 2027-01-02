//! Classify immutable landing commits before Keeper evaluates automatic close evidence.
mod classify;
mod manual;
mod plain;
pub(super) mod points;

use super::{
    batch::{invoke, method},
    claim::cache::adapter_namespace,
    MethodDef, Object, Python, Raw, Result, CALLBACK_API,
};
use crate::keeper_policy::deploy_snapshot::History;
use serde_json::Value;
use std::{
    collections::BTreeSet,
    ffi::CStr,
    path::PathBuf,
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};

use super::super::{
    observations::{timeout, LANDING_WARM_SECONDS},
    report::{NET_DIFF_WITHOUT_ITEM, SPEC_ONLY_LANDING},
};

const CLASSES: &str = "_native_landing_classes";
const DIFFS: &str = "_native_landing_diffs";
const DIFF_OWNER: &CStr = c"plangraph.native_landing_diffs";
const DIFF_UNAVAILABLE: &str = "landing_diff_unavailable";
const UNUSABLE_FIXED: &str = "_native_plain_merge_until_unusable";
static PROOFS: MethodDef = method(c"native_delivery_proofs", delivery_proofs);
static FLOOR: MethodDef = MethodDef {
    name: c"native_landing_floor".as_ptr(),
    call: super::MethodCall {
        keywords: landing_floor,
    },
    flags: 0x0001 | 0x0002, // METH_VARARGS | METH_KEYWORDS
    doc: std::ptr::null(),
};
const PROOF_FLOOR: &str = "_proof_floor";

impl Python {
    /// Count invocations of the first-parent landing diff reader on this test thread.
    #[cfg(test)]
    pub(in super::super) fn net_diff_reads(&self) -> usize {
        classify::NET_DIFF_READS.with(std::cell::Cell::get)
    }

    /// Bind the same evidence filter to the writer and its committed read views.
    pub(in super::super) fn bind_delivery_gate(&self) -> Result<()> {
        self.bind_release_proof()?;
        self.bind_moved_gates()?;
        let class = self
            .module("plangraph.keeper.store_waiver")?
            .attr("WaiverMixin")?;
        let descriptor = self.module("functools")?.attr("partialmethod")?;
        for (class, name, callback) in [
            (class.owned(), "_merged_auto_proofs", &PROOFS),
            (class.owned(), "_merged_go_proof", &manual::GO),
            (class, "_merged_work_commits", &manual::WORK),
            (
                self.module("plangraph.keeper.store_review")?
                    .attr("ReviewMixin")?,
                "_landing_floor",
                &FLOOR,
            ),
            (
                self.module("plangraph.keeper.store_close")?
                    .attr("CloseMixin")?,
                "_merged_heads",
                &manual::HEADS,
            ),
        ] {
            let original = class
                .attr("__dict__")?
                .method("__getitem__", &[&self.text(name)?])?;
            if !self
                .module("builtins")?
                .method("isinstance", &[&original, &descriptor])?
                .truth()?
            {
                let payload = if name == "_merged_heads" {
                    self.arguments(&[&original, &self.trailer_candidates()?])?
                } else {
                    original
                };
                let gate = self.scoped_callable(callback, &payload)?;
                class.set(name, &descriptor.call(&[&gate], &[])?)?;
            }
        }
        Ok(())
    }

    /// Read the done-point facts of every landing of each item before the frozen close takes the writer lock.
    pub(in super::super) fn warm_done_facts(
        &self,
        git: &Object<'_>,
        project: &Object<'_>,
        index: &Object<'_>,
        deliveries: &[(String, Vec<Value>)],
    ) -> Result<()> {
        let Some(repo) = git
            .method("repo_path", &[project])?
            .decode_json::<Option<PathBuf>>()?
        else {
            return Ok(());
        };
        let mut landings = Vec::new();
        for (key, commits) in deliveries {
            for commit in commits {
                if let Some(sha) = points::landing_sha(commit) {
                    landings.push((sha.to_owned(), key.clone()));
                }
            }
        }
        let cache = index.method("setdefault", &[&self.text(points::FACTS)?, &self.dict()?])?;
        points::warm(self, &cache, &repo, &landings)
    }

    /// Inspect each distinct landing once before the frozen close takes the writer lock.
    pub(in super::super) fn warm_delivery_classes(
        &self,
        store: &Object<'_>,
        git: &Object<'_>,
        project: &Object<'_>,
        index: &Object<'_>,
        shas: &BTreeSet<String>,
    ) -> Result<()> {
        let repo: Option<PathBuf> = git.method("repo_path", &[project])?.decode_json()?;
        let deadline =
            Instant::now() + Duration::from_secs_f64(timeout(self, LANDING_WARM_SECONDS)?);
        let head: Option<String> = index
            .method("get", &[&self.text("target")?])?
            .decode_json()?;
        let history: Option<History> = index
            .method("get", &[&self.text("merged_history")?])?
            .decode_json()?;
        let (Some(repo), Some(head), Some(history)) = (repo, head, history) else {
            return Ok(());
        };
        let reference = index
            .method("get", &[&self.text("ref")?])?
            .decode_json::<Option<String>>()?;
        let setting = plain::enabled(self, store, project)?.filter(|_| {
            matches!(
                reference.as_deref(),
                Some("main" | "refs/heads/main" | "origin/main" | "refs/remotes/origin/main")
            )
        });
        let fixed = setting
            .as_ref()
            .map_or(Ok(None), |value| plain::fixed_commit(value, &history));
        index.method(
            "__setitem__",
            &[&self.text(UNUSABLE_FIXED)?, &self.json(&fixed.is_err())?],
        )?;
        let fixed = fixed.ok().flatten();
        let capsule = landing_cache(self, git)?;
        let mut batch = {
            let mut cache = capsule.as_ref().map(lock_landing_cache).transpose()?;
            classify::Batch::new(&repo, shas, cache.as_deref_mut())
        };
        let classes = self.native(|| {
            classify::classify(
                &repo,
                &head,
                &history,
                &mut batch,
                setting.is_some(),
                fixed.as_deref(),
                deadline,
            )
        });
        if let Some(capsule) = &capsule {
            let mut cache = lock_landing_cache(capsule)?;
            batch.publish(&mut cache);
        }
        index.method(
            "__setitem__",
            &[&self.text(CLASSES)?, &self.json(&classes)?],
        )?;
        Ok(())
    }
}

/// Attach a typed diff partition to the adapter and retain its owner through a warming call.
fn landing_cache<'py>(py: &'py Python, git: &Object<'py>) -> Result<Option<Object<'py>>> {
    let none = py.module("builtins")?.attr("None")?;
    let Some(namespace) = adapter_namespace(py, git, DIFFS, &none)? else {
        return Ok(None);
    };
    let key = py.text("entries")?;
    let existing = namespace.method("get", &[&key])?;
    if existing.value != none.value {
        return Ok(Some(existing));
    }
    CALLBACK_API.get_or_init(|| py.0);
    let state = Box::into_raw(Box::new(Mutex::new(classify::DiffCache::default())));
    // The capsule owns this allocation once the C API succeeds.
    let raw = unsafe { (py.0.capsule)(state.cast(), DIFF_OWNER.as_ptr(), drop_landing_cache) };
    if raw.is_null() {
        unsafe { drop(Box::from_raw(state)) };
    }
    let capsule = py.object(raw, "allocate landing diff cache")?;
    namespace.method("setdefault", &[&key, &capsule]).map(Some)
}

/// Borrow the cache for a short lookup or publication while the caller holds the capsule.
fn lock_landing_cache<'a>(capsule: &'a Object<'_>) -> Result<MutexGuard<'a, classify::DiffCache>> {
    let py = capsule.python;
    let state = unsafe { (py.0.capsule_pointer)(capsule.value, DIFF_OWNER.as_ptr()) }
        .cast::<Mutex<classify::DiffCache>>();
    if state.is_null() {
        return Err(py.error("read landing diff cache"));
    }
    // The borrowed capsule keeps the allocation alive through the returned guard.
    unsafe { &*state }
        .lock()
        .map_err(|_| "landing diff cache lock poisoned".into())
}

/// Release the typed cache when the adapter and the last warming caller release it.
unsafe extern "C" fn drop_landing_cache(raw: Raw) {
    if let Some(api) = CALLBACK_API.get() {
        let state = unsafe { (api.capsule_pointer)(raw, DIFF_OWNER.as_ptr()) }
            .cast::<Mutex<classify::DiffCache>>();
        if !state.is_null() {
            unsafe { drop(Box::from_raw(state)) };
        }
    }
}

/// Hold the automatic close's pair gate to the floor its live check read from accepted proofs.
unsafe extern "C" fn landing_floor(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let item = args.tuple_at(1)?;
        let pin = py.text(PROOF_FLOOR)?;
        let from_proofs = !kwargs.is_null() && {
            unsafe { (py.0.incref)(kwargs) };
            py.object(kwargs, "landing floor keywords")?
                .method("__contains__", &[&py.text("proofs")?])?
                .truth()?
        };
        if !from_proofs && item.method("__contains__", &[&pin])?.truth()? {
            return item.method("__getitem__", &[&pin]).map(Some);
        }
        let Some(floor) = original.forward_keywords(&args, kwargs)? else {
            return Ok(None);
        };
        if from_proofs {
            item.method("__setitem__", &[&pin, &floor])?;
        }
        Ok(Some(floor))
    })
}

/// Exclude spec landings before the existing deployment, seat and transaction gates run.
unsafe extern "C" fn delivery_proofs(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let store = args.tuple_at(0)?;
        let item = args.tuple_at(1)?;
        let fields = store.attr("__dict__")?;
        if !fields
            .method("get", &[&py.text("_frozen_lanes")?])?
            .truth()?
        {
            return unfrozen_proofs(py, &original, &store, &item, &fields);
        }
        let Some(project) = store
            .attr("_merge_project")?
            .call_preserving_error(&[&item], || Ok(()))?
        else {
            return Ok(None);
        };
        let index = fields
            .method("get", &[&py.text("_warmed")?, &py.dict()?])?
            .method("get", &[&project, &py.dict()?])?;
        let classes = landing_classes(py, &index)?;
        let key = py.decode(&item.method("__getitem__", &[&py.text("key")?])?)?;
        let local = py.decode(&project)?
            == py.decode(&item.method("__getitem__", &[&py.text("project")?])?)?;
        let Some(commits) = store
            .attr("_merged_work_commits")?
            .call_preserving_error(&[&item], || Ok(()))?
        else {
            return Ok(None);
        };
        let mut accepted = Vec::<Value>::new();
        let mut unavailable = false;
        let mut lost = false;
        for commit in commits.decode_json::<Vec<Value>>()? {
            match delivery(py, &classes, &commit)? {
                Some(found) if found.delivers(&key, local) => accepted.push(commit),
                Some(found) => lost |= found.lost(&key, local),
                None => unavailable = true,
            }
        }
        // An unread landing never reaches review validation, so it holds the key on its own.
        if unavailable || accepted.is_empty() {
            return refused(
                py,
                "evidence_unverified",
                if unavailable {
                    DIFF_UNAVAILABLE
                } else if lost {
                    NET_DIFF_WITHOUT_ITEM
                } else {
                    SPEC_ONLY_LANDING
                },
            );
        }
        // Facts were read while warming: nothing here opens Git.
        let done = done_points(py, &item)?;
        let cache = index.method("setdefault", &[&py.text(points::FACTS)?, &py.dict()?])?;
        match points::complete(py, &cache, None, &accepted, &key, &done)? {
            Ok(whole) => accepted = whole,
            Err(reason) => return refused(py, "evidence_unverified", &reason),
        }
        let view = py.module("copy")?.method("copy", &[&store])?;
        view.set(
            "_merged_work_commits",
            &py.select_page(&py.json(&accepted)?)?,
        )?;
        if !key.starts_with("plangraph:") && plain::enabled(py, &view, &project)?.is_some() {
            // Read before the builder runs: its refusal stays pending, and nothing may be called then.
            let unusable = index.method("get", &[&py.text(UNUSABLE_FIXED)?])?.truth()?;
            let proofs = plain::proofs(
                py,
                &original,
                &view,
                &item,
                &project,
                &classes,
                (&key, local),
            )?;
            if proofs.is_none() && unusable {
                plain::name_unusable_setting(py)?;
            }
            Ok(proofs)
        } else {
            original.call_preserving_error(&[&view, &item], || Ok(()))
        }
    })
}

/// The done points of the item's current done text.
fn done_points(py: &Python, item: &Object<'_>) -> Result<Vec<String>> {
    let text: Option<String> = item
        .method("get", &[&py.text("done_criteria")?])?
        .decode_json()?;
    Ok(pg_worker_core::done_proofs::points(
        text.as_deref().unwrap_or_default(),
    ))
}

/// The hook outside a frozen scan: the landings are held back until the proof files cover the item.
///
/// The first call runs before the write transaction and reads Git for the facts it keeps. The call
/// inside the transaction reads only those kept facts and opens no Git for them.
fn unfrozen_proofs<'py>(
    py: &'py Python,
    original: &Object<'py>,
    store: &Object<'py>,
    item: &Object<'py>,
    fields: &Object<'py>,
) -> Result<Option<Object<'py>>> {
    let Some(commits) = store
        .attr("_merged_work_commits")?
        .call_preserving_error(&[item], || Ok(()))?
    else {
        return Ok(None);
    };
    let commits = commits.decode_json::<Vec<Value>>()?;
    let key = py.decode(&item.method("__getitem__", &[&py.text("key")?])?)?;
    let writing = fields
        .method("get", &[&py.text("_writing")?, &py.json(&0)?])?
        .truth()?;
    let repo = if writing {
        None
    } else {
        let project = store
            .attr("_merge_project")?
            .call_preserving_error(&[item], || Ok(()))?;
        let Some(project) = project else {
            return Ok(None);
        };
        store
            .method("_adapter", &[&py.text("git")?])?
            .method("repo_path", &[&project])?
            .decode_json::<Option<PathBuf>>()?
    };
    let cache = fields.method("setdefault", &[&py.text(points::FACTS)?, &py.dict()?])?;
    let done = done_points(py, item)?;
    match points::complete(py, &cache, repo.as_deref(), &commits, &key, &done)? {
        Err(reason) => refused(py, "evidence_unverified", &reason),
        Ok(whole) if whole.len() == commits.len() => {
            original.call_preserving_error(&[store, item], || Ok(()))
        }
        Ok(whole) => {
            let view = py.module("copy")?.method("copy", &[store])?;
            view.set("_merged_work_commits", &py.select_page(&py.json(&whole)?)?)?;
            original.call_preserving_error(&[&view, item], || Ok(()))
        }
    }
}

/// The landing classes warmed with a pinned index.
pub(super) fn landing_classes<'py>(py: &'py Python, index: &Object<'py>) -> Result<Object<'py>> {
    index.method("get", &[&py.text(CLASSES)?, &py.dict()?])
}

/// Whether the landing of `commit` delivers `key`; `None` when its diff was not read.
pub(super) fn delivers(
    py: &Python,
    classes: &Object<'_>,
    commit: &Value,
    key: &str,
    local: bool,
) -> Result<Option<bool>> {
    Ok(delivery(py, classes, commit)?.map(|delivery| delivery.delivers(key, local)))
}

/// The warmed class of the landing of `commit`; `None` when its diff was not read.
fn delivery(
    py: &Python,
    classes: &Object<'_>,
    commit: &Value,
) -> Result<Option<classify::Delivery>> {
    let sha = commit["merge"]["sha"]
        .as_str()
        .or_else(|| commit["sha"].as_str())
        .ok_or("missing landing commit")?;
    classes
        .method("get", &[&py.text(sha)?])?
        .decode_json::<Option<classify::Delivery>>()
}

/// Let the existing close loop list and audit the refusal for this item.
pub(super) fn refused<'py>(
    py: &'py Python,
    code: &str,
    reason: &str,
) -> Result<Option<Object<'py>>> {
    let kind = py.module("plangraph.keeper.errors")?.attr("Refused")?;
    let error = kind.call(&[&py.text(code)?, &py.text(reason)?], &[])?;
    unsafe { (py.0.set_exception)(kind.value, error.value) };
    Ok(None)
}
