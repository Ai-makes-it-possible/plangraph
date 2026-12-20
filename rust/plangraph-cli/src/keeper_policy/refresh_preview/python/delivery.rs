//! Classify immutable landing diffs before Keeper evaluates automatic close evidence.
use super::{
    batch::{invoke, method},
    MethodDef, Object, Python, Raw, Result,
};
use crate::keeper_policy::deploy_snapshot::objects::Objects;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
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
        git: &Object<'_>,
        project: &Object<'_>,
        index: &Object<'_>,
        shas: &BTreeSet<String>,
    ) -> Result<()> {
        let repo: Option<PathBuf> = git.method("repo_path", &[project])?.decode_json()?;
        let deadline =
            Instant::now() + Duration::from_secs_f64(timeout(self, LANDING_WARM_SECONDS)?);
        let classes = self.native(|| {
            let Some(mut objects) = repo
                .as_deref()
                .and_then(|path| Objects::open(path, deadline).ok())
            else {
                return BTreeMap::new();
            };
            shas.iter()
                .filter_map(|sha| {
                    let changes = objects.first_parent_diff(sha).ok()?;
                    let spec_only =
                        !changes.is_empty() && changes.iter().all(|(_, path)| spec_path(path));
                    Some((sha, spec_only))
                })
                .collect()
        });
        index.method(
            "__setitem__",
            &[&self.text(CLASSES)?, &self.json(&classes)?],
        )?;
        Ok(())
    }
}

/// Treat only the specification tree and its supporting fragments as spec paths.
fn spec_path(path: &str) -> bool {
    path.starts_with("docs/specs/")
        || path.starts_with("changelog.d/")
        || path
            .strip_prefix("docs-map.d/")
            .is_some_and(|name| name.ends_with(".map") && !name.contains('/'))
}

/// Exclude spec landings before the existing deployment, seat and transaction gates run.
unsafe extern "C" fn delivery_proofs(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let store = args.tuple_at(0)?;
        let item = args.tuple_at(1)?;
        let Some(proofs) = original.call_preserving_error(&[&store, &item], || Ok(()))? else {
            return Ok(None);
        };
        let fields = store.attr("__dict__")?;
        if !fields
            .method("get", &[&py.text("_frozen_lanes")?])?
            .truth()?
        {
            return Ok(Some(proofs));
        }
        let project = store.method("_merge_project", &[&item])?;
        let index = fields
            .method("__getitem__", &[&py.text("_warmed")?])?
            .method("__getitem__", &[&project])?;
        let classes = index.method("get", &[&py.text(CLASSES)?, &py.dict()?])?;
        let mut accepted = Vec::new();
        for proof in proofs.decode_json::<Vec<Value>>()? {
            let sha = proof["merge_sha"]
                .as_str()
                .ok_or("missing landing commit")?;
            match classes
                .method("get", &[&py.text(sha)?])?
                .decode_json::<Option<bool>>()?
            {
                Some(false) => accepted.push(proof),
                Some(true) => (),
                None => return refused(py, DIFF_UNAVAILABLE),
            }
        }
        if accepted.is_empty() {
            return refused(py, SPEC_ONLY_LANDING);
        }
        Ok(Some(py.json(&accepted)?))
    })
}

/// Let the existing close loop list and audit the refusal for this item.
fn refused<'py>(py: &'py Python, reason: &str) -> Result<Option<Object<'py>>> {
    let kind = py.module("plangraph.keeper.errors")?.attr("Refused")?;
    let error = kind.call(&[&py.text("evidence_unverified")?, &py.text(reason)?], &[])?;
    unsafe { (py.0.set_exception)(kind.value, error.value) };
    Ok(None)
}
