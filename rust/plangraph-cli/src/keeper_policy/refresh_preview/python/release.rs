//! Bind the native release gate at the policy's existing read and evidence call sites.
use super::{
    batch::{invoke, method},
    MethodCall, MethodDef, Object, Python, Raw, Result,
};
use serde_json::Value;
use std::ptr;

static GATE: MethodDef = method(c"native_release_gate", gate);
static RECORD: MethodDef = MethodDef {
    name: c"native_release_record".as_ptr(),
    call: MethodCall { keywords: record },
    flags: 0x0001 | 0x0002, // METH_VARARGS | METH_KEYWORDS
    doc: ptr::null(),
};
static SNAPSHOT: MethodDef = method(c"native_release_snapshot", snapshot);
static PROOF: MethodDef = method(c"native_release_proof", proof);

impl Python {
    /// Collect fleet receipts through the native builder for both scheduled entry points.
    pub(in super::super) fn bind_release_snapshot(&self, refresh: &Object<'_>) -> Result<()> {
        let none = self.module("builtins")?.attr("None")?;
        refresh.set(
            "_read_release_coverage",
            &self.scoped_callable(&SNAPSHOT, &none)?,
        )
    }

    /// Make a failed receipt proof refuse its own item, so the close page goes on.
    pub(super) fn bind_release_proof(&self) -> Result<()> {
        let waiver = self.module("plangraph.keeper.store_waiver")?;
        let original = waiver.attr("host_sync_deploy_ref")?;
        // A second bind finds the native callable, which is no Python function.
        let inspect = self.module("inspect")?;
        if inspect.method("isfunction", &[&original])?.truth()? {
            let bound = self.scoped_callable(&PROOF, &original)?;
            waiver.set("host_sync_deploy_ref", &bound)?;
        }
        Ok(())
    }

    pub(in super::super) fn release_gate<'py>(
        &'py self,
        store: &Object<'py>,
        original: &Object<'py>,
    ) -> Result<Object<'py>> {
        self.scoped_callable(&GATE, &self.arguments(&[store, original])?)
    }

    pub(in super::super) fn release_record<'py>(
        &'py self,
        store: &Object<'py>,
        original: &Object<'py>,
    ) -> Result<Object<'py>> {
        self.scoped_callable(&RECORD, &self.arguments(&[store, original])?)
    }
}

/// Return the receipt index in the frozen Store's existing coverage format.
unsafe extern "C" fn snapshot(refresh: Raw, args: Raw) -> Raw {
    invoke(refresh, args, |py, _, args| {
        super::super::release::snapshot(py, &args.tuple_at(0)?).map(Some)
    })
}

/// The receipt proof with a failed policy run turned into the item's refusal.
unsafe extern "C" fn proof(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        // Looked up first: no module lookup runs while an error is pending.
        let builtins = py.module("builtins")?;
        let failures = [
            py.module("subprocess")?.attr("SubprocessError")?,
            builtins.attr("OSError")?,
            builtins.attr("ValueError")?,
        ];
        if let Some(reference) = original.forward_keywords(&args, ptr::null_mut())? {
            return Ok(Some(reference));
        }
        if !failures
            .iter()
            .any(|kind| unsafe { (py.0.error_matches)(kind.value) } != 0)
        {
            return Ok(None);
        }
        let reason = format!("deploy_policy_failed: {}", py.exception_summary()?);
        super::delivery::refused(py, "evidence_unverified", &reason)
    })
}

/// Give frozen automatic closes the reason for a missing required receipt.
unsafe extern "C" fn gate(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |py, payload, args| {
        let Some(original) = payload
            .tuple_at(1)?
            .forward_keywords(&args, ptr::null_mut())?
        else {
            return Ok(None);
        };
        let store = payload.tuple_at(0)?;
        let builtins = py.module("builtins")?;
        let none = builtins.attr("None")?;
        if !frozen(py, &store)? {
            return Ok(Some(original));
        }
        let item = args.tuple_at(0)?;
        if item
            .method("__contains__", &[&py.text("_live_floor")?])?
            .truth()?
        {
            return Ok(Some(original));
        }
        let Some(project) = store
            .attr("_merge_project")?
            .call_preserving_error(&[&item], || Ok(()))?
        else {
            return Ok(None);
        };
        let project: Value = project.decode_json()?;
        let release_project: Value = builtins
            .method("getattr", &[&store, &py.text("_release_project")?, &none])?
            .decode_json()?;
        if !super::super::release::requires_receipt(
            &item.decode_json()?,
            &project,
            &release_project,
        ) {
            return Ok(Some(original));
        }
        let Some(coverage) = store
            .attr("_frozen_release_coverage")?
            .call_preserving_error(&[&item], || Ok(()))?
        else {
            return Ok(None);
        };
        let reporting = builtins.method("list", &[&coverage])?.decode_json()?;
        let named = py
            .module("plangraph.keeper.evidence")?
            .method("deploy_hosts", &[&item])?
            .decode_json()?;
        // Inspect only the required hosts' receipt presence. The index can contain full histories.
        let unavailable = super::super::release::unavailable_hosts(named, reporting, |host| {
            let receipt = coverage.method("get", &[&py.text(host)?])?;
            // A receipt without ancestry carries health only.
            Ok(receipt.truth()? && receipt.method("__getitem__", &[&py.int(1)?])?.truth()?)
        })?;
        let reason = match unavailable {
            Some(reason) => reason,
            None if original.truth()? => return Ok(Some(original)),
            None => "host_sync_release_pending".into(),
        };
        // The pairs decide: an item that owes some and lacks none gets nothing from this gate.
        let since = args.tuple_at(1)?;
        match pairs_proven(py, &store, &item, &since, &project)? {
            Some(true) => Ok(Some(original)),
            Some(false) => Ok(Some(py.text(&reason)?)),
            None => Ok(None),
        }
    })
}

/// Whether the item owes `host:unit` pairs and all of them are proven; `None` carries a Python error.
fn pairs_proven(
    py: &Python,
    store: &Object<'_>,
    item: &Object<'_>,
    since: &Object<'_>,
    project: &Value,
) -> Result<Option<bool>> {
    let Some(scan) = store
        .attr("_auto_deploy_scan")?
        .call_preserving_error(&[item], || Ok(()))?
    else {
        return Ok(None);
    };
    let (token, changes) = (scan.tuple_at(0)?, scan.tuple_at(1)?);
    let targets: Vec<String> = py
        .module("plangraph.keeper.evidence")?
        .method("deploy_targets", &[&changes])?
        .decode_json()?;
    let builtins = py.module("builtins")?;
    let landed: Vec<Value> = builtins.method("list", &[&changes])?.decode_json()?;
    let head: String = token.method("__getitem__", &[&py.int(0)?])?.decode_json()?;
    let name = project.as_str().unwrap_or_default();
    let adapter = store.method("_adapter", &[&py.text("git")?])?;
    let mut repo: Option<String> = None;
    if adapter.truth()? {
        let path = adapter.method("repo_path", &[&py.text(name)?])?;
        if path.truth()? {
            repo = Some(builtins.method("str", &[&path])?.decode_json()?);
        }
    }
    let own: Value = item
        .method("__getitem__", &[&py.text("project")?])?
        .decode_json()?;
    let repo = repo.as_deref().map(std::path::Path::new);
    let own_repo = own == *project;
    // Git may take its whole limit: other Keeper requests run meanwhile.
    let owed = py.native(|| {
        crate::keeper_policy::deploy_pending::owes(
            &targets,
            &landed,
            repo,
            &head,
            own_repo,
            crate::deploy_manifest::stamp::GIT_LIMIT,
        )
    });
    match owed {
        Ok(true) => {}
        Ok(false) => return Ok(Some(false)),
        Err(error) => {
            let reason = format!("deploy_manifest_unreadable: {error}");
            super::delivery::refused(py, "evidence_unverified", &reason)?;
            return Ok(None);
        }
    }
    // Deploy rows count against the floor the live check was given.
    let floored = builtins.method("dict", &[item])?;
    floored.method("__setitem__", &[&py.text("_live_floor")?, since])?;
    let Some(missing) = store
        .attr("_deploy_pending")?
        .call_preserving_error(&[&floored, &changes, &token], || Ok(()))?
    else {
        return Ok(None);
    };
    Ok(Some(!missing.truth()?))
}

/// Deduplicate automatic receipt writes while preserving the manual evidence API.
unsafe extern "C" fn record(payload: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(payload, args, |py, payload, args| {
        let store = payload.tuple_at(0)?;
        // Automatic close writes six positional arguments. Manual evidence may supply merged_open.
        if kwargs.is_null()
            && unsafe { (py.0.tuple_size)(args.value) } == 6
            && frozen(py, &store)?
            && py.decode(&args.tuple_at(2)?)? == "deploy"
        {
            let reference: Value = args.tuple_at(3)?.decode_json()?;
            if reference["source"] == "host-sync" {
                let item = args.tuple_at(1)?;
                let key = item.method("__getitem__", &[&py.text("key")?])?;
                let evidence: Vec<Value> = store.method("_evidence", &[&key])?.decode_json()?;
                let epoch: Value = item
                    .method("__getitem__", &[&py.text("epoch")?])?
                    .decode_json()?;
                if super::super::release::already_recorded(
                    &evidence,
                    &serde_json::json!({"epoch": epoch}),
                    &reference,
                ) {
                    return Ok(Some(py.module("builtins")?.attr("None")?));
                }
            }
        }
        payload.tuple_at(1)?.forward_keywords(&args, kwargs)
    })
}

/// Match both legacy and native automatic closes while the store uses a published index.
fn frozen(py: &Python, store: &Object<'_>) -> Result<bool> {
    store
        .attr("__dict__")?
        .method("get", &[&py.text("_frozen_lanes")?])?
        .truth()
}
