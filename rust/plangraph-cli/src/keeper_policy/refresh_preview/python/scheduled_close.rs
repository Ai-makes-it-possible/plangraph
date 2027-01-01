//! Give an unnamed close pass, and its preview, the merge-only policy of a named close.
use super::{
    deployment::{get, installed},
    named_close::POLICY,
    Object, Python, Result,
};
use crate::{
    host_sync::release::hold_entry_exists,
    keeper_policy::refresh_preview::release::closing::{self, Verdict},
};
use std::path::Path;

const CLOSED: &str = "_native_scheduled_closed";

/// Why an unnamed apply does nothing while the owner's marker stands.
pub(in crate::keeper_policy::refresh_preview) const HELD: &str =
    "merge_close_held: the marker merge-close.off stands; no item was closed";

/// Which gates the automatic close applies to one row.
pub(super) enum Rules {
    Ordinary,
    /// Close on the merge; the value is the install proof the same read of the watch gave.
    MergeOnly(Option<serde_json::Value>),
    Refuse(&'static str, String),
}

/// Mark a private reader view: every row of this pass closes on merge evidence.
pub(in crate::keeper_policy::refresh_preview) fn bind<'py>(
    py: &'py Python,
    view: &Object<'py>,
    bundle: &Object<'py>,
    after: &Object<'py>,
) -> Result<()> {
    let builtins = py.module("builtins")?;
    let name = py.text(CLOSED)?;
    // A later page of the same pass keeps what the earlier pages closed.
    if after.value == builtins.attr("None")?.value
        || !bundle.method("__contains__", &[&name])?.truth()?
    {
        bundle.method("__setitem__", &[&name, &builtins.method("set", &[])?])?;
    }
    let closed = bundle.method("__getitem__", &[&name])?;
    view.set(POLICY, &py.arguments(&[&closed])?)
}

/// Whether the owner's marker stands; a marker that cannot be read is an error.
pub(in crate::keeper_policy::refresh_preview) fn held(py: &Python) -> Result<bool> {
    let home = py.module("pathlib")?.attr("Path")?.method("home", &[])?;
    let home = py.decode(&py.module("builtins")?.method("str", &[&home])?)?;
    let marker = Path::new(&home).join(".config/plangraph/merge-close.off");
    hold_entry_exists(&marker).map_err(|_| "merge_close_hold_unreadable".into())
}

/// Stop a write of an unnamed pass when the marker appeared after the pass began.
pub(in crate::keeper_policy::refresh_preview) fn recheck(
    py: &Python,
    view: &Object<'_>,
) -> Result<()> {
    let selected = view.attr_or_none(POLICY)?;
    if selected.truth()? && scheduled(py, &selected)? && held(py)? {
        return Err(HELD.into());
    }
    Ok(())
}

/// A scheduled pass marks its view with a tuple, a named close with the selected key.
fn scheduled(py: &Python, selected: &Object<'_>) -> Result<bool> {
    let builtins = py.module("builtins")?;
    builtins
        .method("isinstance", &[selected, &builtins.attr("tuple")?])?
        .truth()
}

/// Choose the gates for `item` from the mark on the view.
pub(super) fn rules<'py>(
    py: &'py Python,
    store: &Object<'py>,
    selected: &Object<'py>,
    item: &Object<'py>,
) -> Result<Rules> {
    if !selected.truth()? {
        return Ok(Rules::Ordinary);
    }
    if scheduled(py, selected)? {
        if let Some(dependency) = open_dependency(py, store, selected, item)? {
            let reason = format!("open_dependency: waits for {dependency}, which is not done");
            return Ok(Rules::Refuse("evidence_unverified", reason));
        }
        // An item of a watched landing closes on the proof of its watch, never on the merge alone.
        // The one read of the watch gives both the gate and the proof the close keeps.
        let proof = match closing::current(&py.decode(&get(py, item, "key")?)?) {
            Verdict::Wait(reason) => return Ok(Rules::Refuse("evidence_unverified", reason)),
            Verdict::Close(proof) => Some(proof),
            Verdict::Unwatched => None,
        };
        // Without the duty tables the ordinary gates stay: a close would lose its duty.
        return Ok(if matches!(installed(py, store), Ok(true)) {
            Rules::MergeOnly(proof)
        } else {
            Rules::Ordinary
        });
    }
    if py.decode(selected)? != py.decode(&get(py, item, "key")?)? {
        return Ok(Rules::Ordinary);
    }
    if !installed(py, store)?
        && !store
            .attr_or_none("_native_deployment_rehearsal")?
            .truth()?
    {
        let reason = "deployment schema migration required".to_owned();
        return Ok(Rules::Refuse("unavailable", reason));
    }
    // A named close keeps the proof too, but a waiting watch never refuses it.
    let proof = match closing::current(&py.decode(selected)?) {
        Verdict::Close(proof) => Some(proof),
        _ => None,
    };
    Ok(Rules::MergeOnly(proof))
}

/// The first dependency that is neither done nor closed earlier in this pass.
fn open_dependency<'py>(
    py: &'py Python,
    store: &Object<'py>,
    selected: &Object<'py>,
    item: &Object<'py>,
) -> Result<Option<String>> {
    let depends = item.method("get", &[&py.text("depends_on")?])?;
    if !depends.truth()? {
        return Ok(None);
    }
    let closed = selected.method("__getitem__", &[&py.int(0)?])?;
    for key in depends.decode_json::<Vec<String>>()? {
        let name = py.text(&key)?;
        if closed.method("__contains__", &[&name])?.truth()? {
            continue;
        }
        let row = store.method("_item", &[&name])?;
        if !row.truth()? || py.decode(&get(py, &row, "state")?)? != "done" {
            return Ok(Some(key));
        }
    }
    Ok(None)
}

/// Remember a close, so a dependant of `item` can follow it in the same pass.
pub(super) fn closed<'py>(
    py: &'py Python,
    selected: &Object<'py>,
    item: &Object<'py>,
) -> Result<()> {
    if scheduled(py, selected)? {
        selected
            .method("__getitem__", &[&py.int(0)?])?
            .method("add", &[&get(py, item, "key")?])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keeper_policy::refresh_preview::{
        daemon::test_support::interpreter_for,
        release::closing::{
            tests::{index, receipt},
            FIXTURE,
        },
    };
    use serde_json::json;

    /// The scheduled pass reads the watch: pending waits, installed and unwatched items close.
    #[test]
    fn scheduled_rules_follow_the_install_watch() {
        let Some(py) = interpreter_for(module_path!(), "scheduled_rules_follow_the_install_watch")
        else {
            return;
        };
        let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
        let conn = mock.call(&[], &[]).unwrap();
        conn.attr("execute")
            .unwrap()
            .attr("return_value")
            .unwrap()
            .attr("fetchone")
            .unwrap()
            .set("return_value", &py.json(&json!(["true"])).unwrap())
            .unwrap();
        let store = py
            .module("types")
            .unwrap()
            .method("SimpleNamespace", &[])
            .unwrap();
        store.set("conn", &conn).unwrap();
        let selected = py
            .arguments(&[&py.module("builtins").unwrap().method("set", &[]).unwrap()])
            .unwrap();
        FIXTURE.with(|rows| {
            *rows.borrow_mut() = Some(index(&[
                receipt("run-a", "plangraph:PENDING", "pending", 0, false),
                receipt("run-b", "plangraph:DONE", "installed", 0, true),
            ]))
        });
        let choose = |key: &str| {
            let item = py.json(&json!({"key": key})).unwrap();
            rules(&py, &store, &selected, &item).unwrap()
        };
        assert!(matches!(
            choose("plangraph:PENDING"),
            Rules::Refuse("evidence_unverified", reason) if reason.starts_with("install_watch:")
        ));
        assert!(matches!(
            choose("plangraph:DONE"),
            Rules::MergeOnly(Some(proof)) if proof["run"] == "run-b"
        ));
        assert!(matches!(choose("plangraph:PLAIN"), Rules::MergeOnly(None)));
    }
}
