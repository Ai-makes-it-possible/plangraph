//! Bind the native release gate at the policy's existing read and evidence call sites.
use super::{
    batch::{invoke, method},
    Object, Python, Raw, Result,
};
use serde_json::Value;
use std::ptr;

static GATE: super::MethodDef = method(c"native_release_gate", gate);
static RECORD: super::MethodDef = method(c"native_release_record", record);
static SNAPSHOT: super::MethodDef = method(c"native_release_snapshot", snapshot);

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
    fn forward(&self, args: &Self) -> Result<Option<Self>> {
        let result = unsafe { (self.python.0.call)(self.value, args.value, ptr::null_mut()) };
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
        let Some(original) = payload.tuple_at(1)?.forward(&args)? else {
            return Ok(None);
        };
        let store = payload.tuple_at(0)?;
        let builtins = py.module("builtins")?;
        let none = builtins.attr("None")?;
        let frozen = builtins.method("getattr", &[&store, &py.text("_frozen_lanes")?, &none])?;
        if !frozen.truth()? {
            return Ok(Some(original));
        }
        let item = args.tuple_at(0)?;
        if item
            .method("__contains__", &[&py.text("_live_floor")?])?
            .truth()?
        {
            return Ok(Some(original));
        }
        let project: Value = store.method("_merge_project", &[&item])?.decode_json()?;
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
        let coverage = store.method("_frozen_release_coverage", &[&item])?;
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

unsafe extern "C" fn record(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |py, payload, args| {
        if py.decode(&args.tuple_at(2)?)? == "deploy" {
            let reference: Value = args.tuple_at(3)?.decode_json()?;
            if reference["source"] == "host-sync" {
                let item = args.tuple_at(1)?;
                let key = item.method("__getitem__", &[&py.text("key")?])?;
                let evidence: Vec<Value> = payload
                    .tuple_at(0)?
                    .method("_evidence", &[&key])?
                    .decode_json()?;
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
        payload.tuple_at(1)?.forward(&args)
    })
}
