//! Give an unnamed close pass, and its preview, the merge-only policy of a named close.
use super::{
    deployment::{get, installed},
    named_close::POLICY,
    Object, Python, Result,
};
use crate::host_sync::release::hold_entry_exists;
use std::path::Path;

const CLOSED: &str = "_native_scheduled_closed";

/// Why an unnamed apply does nothing while the owner's marker stands.
pub(in crate::keeper_policy::refresh_preview) const HELD: &str =
    "merge_close_held: the marker merge-close.off stands; no item was closed";

/// Which gates the automatic close applies to one row.
pub(super) enum Rules {
    Ordinary,
    MergeOnly,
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
        // Without the duty tables the ordinary gates stay: a close would lose its duty.
        return Ok(if matches!(installed(py, store), Ok(true)) {
            Rules::MergeOnly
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
    Ok(Rules::MergeOnly)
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
