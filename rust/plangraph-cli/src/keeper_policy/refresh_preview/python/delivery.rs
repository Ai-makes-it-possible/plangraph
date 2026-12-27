//! Classify immutable landing commits before Keeper evaluates automatic close evidence.
mod classify;
mod manual;
mod plain;

use super::{
    batch::{invoke, method},
    MethodDef, Object, Python, Raw, Result,
};
use crate::keeper_policy::deploy_snapshot::History;
use serde_json::Value;
use std::{
    collections::BTreeSet,
    path::PathBuf,
    time::{Duration, Instant},
};

use super::super::{
    observations::{timeout, LANDING_WARM_SECONDS},
    report::{NET_DIFF_WITHOUT_ITEM, SPEC_ONLY_LANDING},
};

const CLASSES: &str = "_native_landing_classes";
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
    /// Bind both delivery readers before a daemon can start to serve automatic closes.
    pub(super) fn bind_automatic_delivery(&self) -> Result<()> {
        let class = self
            .module("plangraph.keeper.store_waiver")?
            .attr("WaiverMixin")?;
        self.bind_delivery_method(&class, "_merged_work_commits", &manual::WORK)?;
        self.bind_delivery_method(&class, "_merged_auto_proofs", &PROOFS)
    }

    /// Bind the same evidence filter to the writer and its committed read views.
    pub(in super::super) fn bind_delivery_gate(&self) -> Result<()> {
        self.bind_automatic_delivery()?;
        self.bind_release_proof()?;
        self.bind_moved_gates()?;
        let class = self
            .module("plangraph.keeper.store_waiver")?
            .attr("WaiverMixin")?;
        for (class, name, callback) in [
            (class, "_merged_go_proof", &manual::GO),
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
            self.bind_delivery_method(&class, name, callback)?;
        }
        Ok(())
    }

    /// Preserve each class method and bind its native gate once.
    fn bind_delivery_method(
        &self,
        class: &Object<'_>,
        name: &str,
        callback: &'static MethodDef,
    ) -> Result<()> {
        let descriptor = self.module("functools")?.attr("partialmethod")?;
        let original = class
            .attr("__dict__")?
            .method("__getitem__", &[&self.text(name)?])?;
        if self
            .module("builtins")?
            .method("isinstance", &[&original, &descriptor])?
            .truth()?
        {
            return Ok(());
        }
        let payload = match name {
            "_merged_auto_proofs" => {
                self.scoped_callable(&super::close_proof::landings::MERGED, &original)?
            }
            "_merged_heads" => self.arguments(&[&original, &self.trailer_candidates()?])?,
            _ => original,
        };
        let gate = self.scoped_callable(callback, &payload)?;
        class.set(name, &descriptor.call(&[&gate], &[])?)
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
        if fixed.is_err() {
            index.method(
                "__setitem__",
                &[&self.text(UNUSABLE_FIXED)?, &self.json(&true)?],
            )?;
        }
        let fixed = fixed.ok().flatten();
        let classes = self.native(|| {
            classify::classify(
                &repo,
                &head,
                &history,
                shas,
                setting.is_some(),
                fixed.as_deref(),
                deadline,
            )
        });
        index.method(
            "__setitem__",
            &[&self.text(CLASSES)?, &self.json(&classes)?],
        )?;
        Ok(())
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
            return original.call_preserving_error(&[&store, &item], || Ok(()));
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
