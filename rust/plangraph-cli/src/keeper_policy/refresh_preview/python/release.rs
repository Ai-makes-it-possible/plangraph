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

impl Python {
    /// Collect fleet receipts through the native builder for both scheduled entry points.
    pub(in super::super) fn bind_release_snapshot(&self, refresh: &Object<'_>) -> Result<()> {
        let none = self.module("builtins")?.attr("None")?;
        refresh.set(
            "_read_release_coverage",
            &self.scoped_callable(&SNAPSHOT, &none)?,
        )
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

impl<'py> Object<'py> {
    /// Forward the caller's arguments and leave Python exceptions intact.
    fn forward(&self, args: &Self, kwargs: Raw) -> Result<Option<Self>> {
        let result = unsafe { (self.python.0.call)(self.value, args.value, kwargs) };
        if result.is_null() {
            return Ok(None);
        }
        self.python
            .object(result, "release policy result")
            .map(Some)
    }
}

/// Give frozen automatic closes the reason for a missing required receipt.
unsafe extern "C" fn gate(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |py, payload, args| {
        let Some(original) = payload.tuple_at(1)?.forward(&args, ptr::null_mut())? else {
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
        if let Some(reason) = super::super::release::unavailable_hosts(named, reporting, |host| {
            coverage.method("get", &[&py.text(host)?])?.truth()
        })? {
            return Ok(Some(py.text(&reason)?));
        }
        if original.truth()? {
            return Ok(Some(original));
        }
        Ok(Some(py.text("host_sync_release_pending")?))
    })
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
        payload.tuple_at(1)?.forward(&args, kwargs)
    })
}

/// Match both legacy and native automatic closes while the store uses a published index.
fn frozen(py: &Python, store: &Object<'_>) -> Result<bool> {
    store
        .attr("__dict__")?
        .method("get", &[&py.text("_frozen_lanes")?])?
        .truth()
}
