//! Bind the native release gate at the policy's existing read and evidence call sites.
use super::{
    batch::{invoke, method},
    Object, Python, Raw, Result,
};
use serde_json::Value;
use std::ptr;

static GATE: super::MethodDef = method(c"native_release_gate", gate);
static RECORD: super::MethodDef = method(c"native_release_record", record);

impl Python {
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

unsafe extern "C" fn gate(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |py, payload, args| {
        let Some(original) = payload.tuple_at(1)?.forward(&args)? else {
            return Ok(None);
        };
        if original.truth()? {
            return Ok(Some(original));
        }
        let store = payload.tuple_at(0)?;
        let item = args.tuple_at(0)?;
        if item
            .method("__contains__", &[&py.text("_live_floor")?])?
            .truth()?
        {
            return Ok(Some(original));
        }
        let project: Value = store.method("_merge_project", &[&item])?.decode_json()?;
        let release_project: Value = store.attr("_release_project")?.decode_json()?;
        if super::super::release::requires_receipt(&item.decode_json()?, &project, &release_project)
        {
            Ok(Some(py.text("host_sync_release_pending")?))
        } else {
            Ok(Some(original))
        }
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
