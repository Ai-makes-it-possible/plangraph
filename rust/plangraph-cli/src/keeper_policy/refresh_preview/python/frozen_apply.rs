//! Apply each selected delivery through the authoritative writer.
use super::{
    batch::{invoke, method},
    MethodDef, Object, Python, Raw, Result,
};

static APPLY: MethodDef = method(c"native_merge_apply_delivery", apply);

impl Python {
    /// Identify the Store path that supports selection and applying one delivery independently.
    pub(in super::super) fn split_close(&self, store: &Object<'_>) -> Result<bool> {
        self.module("builtins")?
            .method("hasattr", &[store, &self.text("_auto_close_one")?])?
            .truth()
    }

    /// Evaluate candidates in the reader and delegate only mutations to the writer.
    pub(in super::super) fn bind_frozen_apply<'py>(
        &'py self,
        server: &Object<'py>,
        view: &Object<'py>,
        bundle: &Object<'py>,
    ) -> Result<()> {
        let store = server.attr("store")?;
        let overlay = bundle.method("copy", &[])?;
        let yes = self.module("builtins")?.attr("True")?;
        overlay.method("__setitem__", &[&self.text("_frozen_lanes")?, &yes])?;
        for name in ["_auto_close_one", "_note_merged_parts"] {
            let operation = store.attr(name)?;
            let close = self.json(&(name == "_auto_close_one"))?;
            let data = self.arguments(&[server, &store, &overlay, &operation, &close])?;
            view.set(name, &self.scoped_callable(&APPLY, &data)?)?;
        }
        Ok(())
    }
}

/// Recheck the principal and apply one frozen close or partial note under the writer lock.
unsafe extern "C" fn apply(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |py, payload, args| {
        let server = payload.tuple_at(0)?;
        let store = payload.tuple_at(1)?;
        let overlay = payload.tuple_at(2)?;
        let method = payload.tuple_at(3)?;
        let close = payload.tuple_at(4)?.truth()?;
        let none = py.module("builtins")?.attr("None")?;
        let timing = py.module("plangraph.keeper.timing")?;
        let lock = timing.method(
            "lock_scope",
            &[&server.attr("lock")?, &py.text("merge_close_apply")?],
        )?;
        lock.method("__enter__", &[])?;
        let setup = (|| {
            let fields = store.attr("__dict__")?;
            let previous = fields.method("copy", &[])?;
            let keys = py
                .module("builtins")?
                .method("list", &[&overlay.method("keys", &[])?])?;
            let keys: Vec<String> = keys.decode_json()?;
            Ok((fields, previous, keys))
        })();
        let (fields, previous, keys) = match setup {
            Ok(setup) => setup,
            Err(error) => {
                lock.method("__exit__", &[&none, &none, &none])?;
                return Err(error);
            }
        };
        let cleanup = || {
            let restored = (|| {
                for name in &keys {
                    let key = py.text(name)?;
                    if previous.method("__contains__", &[&key])?.truth()? {
                        fields.method(
                            "__setitem__",
                            &[&key, &previous.method("__getitem__", &[&key])?],
                        )?;
                    } else {
                        fields.method("pop", &[&key, &none])?;
                    }
                }
                Ok(())
            })();
            lock.method("__exit__", &[&none, &none, &none])?;
            if store
                .attr("conn")
                .and_then(|conn| conn.attr("lost"))
                .and_then(|lost| lost.truth())
                .unwrap_or(false)
            {
                server.method("fail", &[&py.text("postgres connection lost")?])?;
            }
            restored
        };
        let prepared = (|| {
            fields.method("update", &[&overlay])?;
            let principal = args.tuple_at(0)?;
            let allowed = store
                .attr("_check_principal")?
                .call_preserving_error(&[&principal], || Ok(()))?;
            if allowed.is_none() {
                return Ok(false);
            }
            if close {
                return check_current(py, &store, &args.tuple_at(1)?);
            }
            Ok(true)
        })();
        match prepared {
            Ok(true) => method.forward_preserving_error(&args, cleanup),
            Ok(false) => py.preserve_error(cleanup),
            Err(error) => {
                cleanup()?;
                Err(error)
            }
        }
    })
}

/// Reject a stale selected row before the apply policy can record an alert or close evidence.
fn check_current<'py>(py: &'py Python, store: &Object<'py>, item: &Object<'py>) -> Result<bool> {
    let builtins = py.module("builtins")?;
    let get = py.text("_get_or_refuse")?;
    if !builtins.method("hasattr", &[store, &get])?.truth()? {
        return Ok(true);
    }
    let key = item.method("__getitem__", &[&py.text("key")?])?;
    let Some(current) = store
        .attr("_get_or_refuse")?
        .call_preserving_error(&[&key], || Ok(()))?
    else {
        return Ok(false);
    };
    let comparable = |row: &Object<'py>| -> Result<Object<'py>> {
        let row = row.method("copy", &[])?;
        let none = builtins.attr("None")?;
        for name in [
            "updated_at",
            "lease_until",
            "_merge_project",
            "_close_head",
            "_no_runtime",
        ] {
            row.method("pop", &[&py.text(name)?, &none])?;
        }
        Ok(row)
    };
    if comparable(item)?
        .method("__eq__", &[&comparable(&current)?])?
        .truth()?
    {
        return Ok(true);
    }
    super::reconcile::refuse(py, "conflict", "item changed during merge close selection")?;
    Ok(false)
}
