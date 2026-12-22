//! What `show` and `ready` report about a lane, and the daemon seams around them. Reads only.
use super::access::{epoch, judge, judge_one, text, DbLedger, Read};
use super::{history, mode, SETTINGS};
use crate::keeper_policy::project_spec_gate::store::{self, Held};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};

use super::super::super::{
    batch::{invoke, passing},
    Object, Python, Raw, Result,
};
use super::super::{get, put};

thread_local! {
    /// The principal of the `show` this thread serves.
    static ASKER: RefCell<Option<String>> = const { RefCell::new(None) };
    /// Set by a read-only route operation, so that its POST publishes no snapshot.
    pub(super) static READ_ONLY: Cell<bool> = const { Cell::new(false) };
}

/// The gate's answer for one lane. Only the holder or its delegate is told a claim is started.
pub(super) fn report(
    py: &Python,
    store: &Object<'_>,
    item: &Object<'_>,
    judged: &Read,
    asker: Option<&str>,
) -> Result<Value> {
    let key = text(py, item, "key")?;
    let project = text(py, item, "project")?;
    let db = DbLedger::new(py, store)?;
    let holder = text(py, item, "claimed_by")?;
    let delegate = text(py, item, "delegate")?;
    let held = match asker {
        Some(asker) if text(py, item, "state")? == "claimed" => Some(Held {
            epoch: epoch(py, item)?,
            holder: &holder,
            delegate: Some(delegate.as_str()).filter(|name| !name.is_empty()),
            asker,
        }),
        _ => None,
    };
    let ran = held.is_some() && history(&db, &key)?.1;
    let now: f64 = store.method("now", &[])?.decode_json()?;
    let judged = judged.as_ref().map_err(String::as_str);
    let verdict = store::launch(&db, judged, &key, held.as_ref(), ran, now)?;
    Ok(
        json!({"mode":mode(&project), "admit":verdict.code.is_none(), "code":verdict.code,
             "detail":verdict.detail}),
    )
}

/// The protected mode of an item's project.
pub(in super::super) fn item_mode(py: &Python, item: &Object<'_>) -> &'static str {
    mode(&text(py, item, "project").unwrap_or_default())
}

/// Announce the gate on the `show` of an active lane.
pub(in super::super) fn annotate(
    py: &Python,
    store: &Object<'_>,
    item: &Object<'_>,
    info: &Object<'_>,
) -> Result<()> {
    if SETTINGS.get().is_none()
        || text(py, item, "kind")? != "lane"
        || !matches!(text(py, item, "state")?.as_str(), "open" | "claimed")
    {
        return Ok(());
    }
    let judged = judge_one(py, store, &text(py, item, "key")?)?;
    let asker = ASKER.with_borrow(Clone::clone);
    let answer = report(py, store, item, &judged, asker.as_deref())?;
    put(py, info, "spec_gate", &py.json(&answer)?)
}

/// Keep who asks for the annotation below `show`.
pub(super) unsafe extern "C" fn show(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let asker = py.decode(&args.tuple_at(1)?.attr("name")?)?;
        ASKER.set(Some(asker));
        let result = original.forward_keywords(&args, kwargs);
        ASKER.set(None);
        result
    })
}

/// Keep flagged rows in ready, with the finding appended to their title.
pub(super) unsafe extern "C" fn ready(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        passing(py, flagged(py, &original, &args, kwargs))
    })
}

fn flagged<'py>(
    py: &'py Python,
    original: &Object<'py>,
    args: &Object<'py>,
    kwargs: Raw,
) -> Result<Option<Object<'py>>> {
    let Some(groups) = original.forward_keywords(args, kwargs)? else {
        return Ok(None);
    };
    let store = args.tuple_at(0)?;
    let rows = get(py, &groups, "items")?;
    let count: isize = rows.method("__len__", &[])?.decode_json()?;
    let (mut lanes, mut keys) = (Vec::new(), Vec::new());
    for index in 0..count {
        let position = py.int(index as _)?;
        let row = rows.method("__getitem__", &[&position])?;
        if text(py, &row, "kind")? == "lane" {
            keys.push(text(py, &row, "key")?);
            lanes.push((position, row));
        }
    }
    let readings = judge(py, &store, &keys)?;
    for ((position, row), judged) in lanes.into_iter().zip(readings) {
        let answer = report(py, &store, &row, &judged, None)?;
        let mark = match answer["code"].as_str() {
            Some("needs_spec") => " [needs spec]",
            Some("spec_stale") => " [spec stale]",
            Some(_) => " [spec unreadable]",
            None => continue,
        };
        let marked = row.method("copy", &[])?;
        let title = format!("{}{mark}", text(py, &row, "title")?);
        put(py, &marked, "title", &py.text(&title)?)?;
        put(py, &marked, "spec_gate", &py.json(&answer)?)?;
        rows.method("__setitem__", &[&position, &marked])?;
    }
    Ok(Some(groups))
}

/// Cut over before the server binds: no request and no reaper runs beside the write.
pub(super) unsafe extern "C" fn serve(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let cut = args
            .tuple_at(0)
            .and_then(|store| py.spec_gate_ready(&store));
        passing(
            py,
            cut.and_then(|()| original.forward_keywords(&args, kwargs)),
        )
    })
}

/// A read-only operation leaves the published snapshot alone.
pub(super) unsafe extern "C" fn snapshot(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        if READ_ONLY.take() {
            return Ok(Some(py.module("builtins")?.attr("None")?));
        }
        original.forward_preserving_error(&args, || Ok(()))
    })
}
