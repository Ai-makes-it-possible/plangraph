//! Classify immutable landing commits before Keeper evaluates automatic close evidence.
mod classify;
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
    report::SPEC_ONLY_LANDING,
};

const CLASSES: &str = "_native_landing_classes";
const DIFF_UNAVAILABLE: &str = "landing_diff_unavailable";
static PROOFS: MethodDef = method(c"native_delivery_proofs", delivery_proofs);

impl Python {
    /// Bind the same evidence filter to the writer and its committed read views.
    pub(in super::super) fn bind_delivery_gate(&self) -> Result<()> {
        let class = self
            .module("plangraph.keeper.store_waiver")?
            .attr("WaiverMixin")?;
        let name = "_merged_auto_proofs";
        let original = class
            .attr("__dict__")?
            .method("__getitem__", &[&self.text(name)?])?;
        let descriptor = self.module("functools")?.attr("partialmethod")?;
        if !self
            .module("builtins")?
            .method("isinstance", &[&original, &descriptor])?
            .truth()?
        {
            let gate = self.scoped_callable(&PROOFS, &original)?;
            class.set(name, &descriptor.call(&[&gate], &[])?)?;
        }
        Ok(())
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
        let plain_main = plain::enabled(self, store, project)?
            && matches!(
                reference.as_deref(),
                Some("main" | "refs/heads/main" | "origin/main" | "refs/remotes/origin/main")
            );
        let classes =
            self.native(|| classify::classify(&repo, &head, &history, shas, plain_main, deadline));
        index.method(
            "__setitem__",
            &[&self.text(CLASSES)?, &self.json(&classes)?],
        )?;
        Ok(())
    }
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
        let classes = index.method("get", &[&py.text(CLASSES)?, &py.dict()?])?;
        let key = py.decode(&item.method("__getitem__", &[&py.text("key")?])?)?;
        let proofs = if !key.starts_with("plangraph:") && plain::enabled(py, &store, &project)? {
            plain::proofs(py, &original, &store, &item, &project, &classes, &key)?
        } else {
            original.call_preserving_error(&[&store, &item], || Ok(()))?
        };
        let Some(proofs) = proofs else {
            return Ok(None);
        };
        let mut accepted = Vec::new();
        for proof in proofs.decode_json::<Vec<Value>>()? {
            let sha = proof["merge_sha"]
                .as_str()
                .ok_or("missing landing commit")?;
            match classes
                .method("get", &[&py.text(sha)?])?
                .decode_json::<Option<classify::Delivery>>()?
            {
                Some(delivery) if delivery.delivers(&key) => accepted.push(proof),
                Some(_) => (),
                None => return refused(py, "evidence_unverified", DIFF_UNAVAILABLE),
            }
        }
        if accepted.is_empty() {
            return refused(py, "evidence_unverified", SPEC_ONLY_LANDING);
        }
        Ok(Some(py.json(&accepted)?))
    })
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
