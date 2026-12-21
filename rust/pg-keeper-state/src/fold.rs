//! Replay the Keeper cache from caller-ordered events using Python value semantics.
use crate::registry::{self, Lifecycle, Replay};
use pyo3::{
    prelude::*,
    types::{PyDict, PyList, PySet, PyTuple},
};

type Any<'py> = Bound<'py, PyAny>;

/// Replay the events and append unknown-event diagnostics to the caller's sink.
pub(crate) fn fold<'py>(events: &Any<'py>, unknown: &Any<'py>) -> PyResult<Bound<'py, PyDict>> {
    let py = events.py();
    let state = PyDict::new(py);
    for event in events.try_iter()? {
        let event = event?;
        let kind = event.get_item("type")?;
        let Some(replay) = registry::classify(&kind)? else {
            if !unknown.is_none() {
                let append = unknown.getattr("append")?;
                let detail = PyDict::new(py);
                detail.set_item("seq", event.get_item("seq")?)?;
                detail.set_item("type", kind)?;
                detail.set_item("key", get(&event, "key")?)?;
                append.call1((detail,))?;
            }
            continue;
        };
        let key = get(&event, "key")?;
        if key.is_none() {
            continue;
        }
        let payload = payload_or_empty(get(&event, "payload")?)?;
        let item = state.call_method1("setdefault", (key, new_state(py)?))?;
        match replay {
            Replay::Lifecycle(kind) => lifecycle(kind, &item, &payload, &event)?,
            Replay::Defined => {
                copy_present(&item, &payload, ["priority", "review_tier"])?;
                copy_small_fields(&item, &payload)?;
                if payload.contains("while")? {
                    let next = py
                        .import("operator")?
                        .call_method1("iadd", (item.get_item("round")?, 1))?;
                    item.set_item("round", next)?;
                }
                if payload.contains("new_epoch")? {
                    item.set_item("epoch", payload.get_item("new_epoch")?)?;
                }
            }
            Replay::Delegated => item.set_item("delegate", get(&payload, "worker")?)?,
            Replay::Evidence => {
                let entry = PyDict::new(py);
                entry.set_item("epoch", item.get_item("epoch")?)?;
                entry.set_item("kind", get(&payload, "kind")?)?;
                entry.set_item("verified", get(&payload, "verified")?.is_truthy()?)?;
                item.get_item("evidence")?
                    .call_method1("append", (entry,))?;
            }
            Replay::Priority => keep_or_copy(&item, &payload, "priority")?,
            Replay::Heartbeat => keep_or_copy(&item, &payload, "lease_until")?,
            Replay::Waiver => item.set_item("review_waiver", get(&payload, "decision_id")?)?,
            Replay::Run => fold_run(&item, &payload)?,
            Replay::Kind => {
                for field in ["kind", "wait", "operator"] {
                    keep_or_copy(&item, &payload, field)?;
                }
            }
            Replay::Inert => {}
        }
    }
    Ok(state)
}

/// Construct a new cache row in the historical field insertion order.
fn new_state(py: Python<'_>) -> PyResult<Bound<'_, PyDict>> {
    let item = PyDict::new(py);
    item.set_item("state", "open")?;
    item.set_item("epoch", 0)?;
    clear(
        item.as_any(),
        &["claimed_by", "delegate", "lease_until", "reviewer", "model"],
    )?;
    item.set_item("priority", 0)?;
    item.set_item("round", 0)?;
    item.set_item("evidence", PyList::empty(py))?;
    item.set_item("review_waiver", py.None())?;
    item.set_item("review_tier", "standard")?;
    clear(
        item.as_any(),
        &[
            "description",
            "design_ref",
            "host",
            "wait",
            "layer",
            "role",
            "agent_id",
            "phase_kind",
            "fixes",
            "writer_model",
            "seat_models",
            "run_ids",
            "kind",
            "operator",
        ],
    )?;
    Ok(item)
}

/// Apply only event kinds that write the lifecycle state and belong to the exec fence.
fn lifecycle(kind: Lifecycle, item: &Any<'_>, payload: &Any<'_>, event: &Any<'_>) -> PyResult<()> {
    let py = item.py();
    let holder = ["claimed_by", "delegate", "lease_until"];
    let claim = [
        "claimed_by",
        "delegate",
        "lease_until",
        "reviewer",
        "review_waiver",
    ];
    match kind {
        Lifecycle::Created => {
            item.set_item("state", "open")?;
            item.set_item("epoch", 0)?;
            copy_present(item, payload, ["priority", "model", "review_tier"])?;
            copy_small_fields(item, payload)?;
        }
        Lifecycle::Claimed => {
            item.set_item("state", "claimed")?;
            // Resolve the callable before evaluating its eager default, as Python does.
            item.set_item(
                "epoch",
                payload
                    .getattr("get")?
                    .call1(("epoch", item.get_item("epoch")?.add(1)?))?,
            )?;
            item.set_item(
                "claimed_by",
                payload
                    .getattr("get")?
                    .call1(("claimed_by", get(event, "actor")?))?,
            )?;
            clear(item, &["delegate"])?;
            item.set_item("lease_until", get(payload, "lease_until")?)?;
            clear(item, &["reviewer"])?;
            item.set_item("round", 0)?;
            clear(item, &["review_waiver"])?;
        }
        Lifecycle::Released => {
            item.set_item("state", "open")?;
            clear(item, &claim)?;
        }
        Lifecycle::Submitted => {
            item.set_item("state", "in_review")?;
            clear(item, &["lease_until"])?;
            keep_or_copy(item, payload, "round")?;
        }
        Lifecycle::ChangesRequested => {
            item.set_item("state", payload.call_method1("get", ("state", "claimed"))?)?;
            item.set_item("reviewer", get(event, "actor")?)?;
            if item.get_item("state")?.eq("open")? {
                clear(item, &holder)?;
            } else {
                item.set_item("lease_until", get(payload, "lease_until")?)?;
            }
        }
        Lifecycle::ReviewWithdrawn => {
            item.set_item("state", "claimed")?;
            clear(item, &["reviewer"])?;
            item.set_item("lease_until", get(payload, "lease_until")?)?;
        }
        Lifecycle::Reopened => {
            item.set_item("state", "claimed")?;
            item.set_item("epoch", payload.get_item("epoch")?)?;
            item.set_item("claimed_by", payload.get_item("claimed_by")?)?;
            clear(item, &["reviewer"])?;
            item.set_item("round", 0)?;
            clear(item, &["review_waiver"])?;
            item.set_item("lease_until", payload.get_item("lease_until")?)?;
        }
        Lifecycle::ReviewPassed | Lifecycle::Closed => {
            item.set_item("state", "done")?;
            item.set_item("reviewer", get(event, "actor")?)?;
            if kind == Lifecycle::ReviewPassed && get(payload, "released")?.is_truthy()? {
                clear(item, &holder)?;
            }
        }
        Lifecycle::LegacyState => {
            keep_or_copy(item, payload, "state")?;
            keep_or_copy(item, payload, "claimed_by")?;
            if payload.contains("epoch")? {
                item.set_item("epoch", payload.get_item("epoch")?)?;
                keep_or_copy(item, payload, "round")?;
                clear(
                    item,
                    &["delegate", "reviewer", "lease_until", "review_waiver"],
                )?;
            }
        }
        Lifecycle::Cancelled => {
            item.set_item("state", "cancelled")?;
            clear(item, &["lease_until", "review_waiver"])?;
        }
        Lifecycle::StateSet => {
            keep_or_copy(item, payload, "state")?;
            if get(payload, "worker_complete")?.is_truthy()? {
                item.set_item("round", payload.get_item("round")?)?;
                item.set_item("lease_until", py.None())?;
            }
            if get(payload, "released")?.is_truthy()? {
                clear(item, &claim)?;
            }
        }
    }
    Ok(())
}

/// Use the payload's Python get method, including on legacy malformed values.
fn get<'py>(value: &Any<'py>, field: &str) -> PyResult<Any<'py>> {
    value.call_method1("get", (field,))
}

/// Preserve the truth test in each replay site that chooses an empty payload.
fn payload_or_empty(payload: Any<'_>) -> PyResult<Any<'_>> {
    if payload.is_truthy()? {
        Ok(payload)
    } else {
        Ok(PyDict::new(payload.py()).into_any())
    }
}

/// Preserve an existing cache field when the event did not provide it.
fn keep_or_copy(item: &Any<'_>, payload: &Any<'_>, field: &str) -> PyResult<()> {
    item.set_item(
        field,
        payload.call_method1("get", (field, item.get_item(field)?))?,
    )
}

/// Clear already defined fields without changing dictionary order.
fn clear(item: &Any<'_>, fields: &[&str]) -> PyResult<()> {
    for field in fields {
        item.set_item(*field, item.py().None())?;
    }
    Ok(())
}

/// Transfer fields for which the event supports Python membership and indexing.
fn copy_present<'py, K>(
    item: &Any<'py>,
    payload: &Any<'py>,
    fields: impl IntoIterator<Item = K>,
) -> PyResult<()>
where
    K: Clone + IntoPyObject<'py>,
{
    for field in fields {
        if payload.contains(field.clone())? {
            item.set_item(field.clone(), payload.get_item(field)?)?;
        }
    }
    Ok(())
}

/// Retrieve the shared small-field list at replay time, keeping its original order.
fn copy_small_fields(item: &Any<'_>, payload: &Any<'_>) -> PyResult<()> {
    let module = item.py().import("plangraph.keeper.item_fields")?;
    let fields = module.getattr("SMALL_FIELDS")?;
    let fields = fields.cast::<PyTuple>()?;
    copy_present(item, payload, fields.iter())
}

/// Fold the run IDs and the public seat summaries while retaining exact cached JSON text.
fn fold_run(item: &Any<'_>, payload: &Any<'_>) -> PyResult<()> {
    let py = item.py();
    let payload = payload_or_empty(payload.clone())?;
    let json = py.import("json")?;
    let run = get(&payload, "run_id")?;
    let seats = get(&payload, "seats")?;
    let previous = get(item, "run_ids")?;
    let builtins = py.import("builtins")?;
    let empty = PyList::empty(py).into_any();
    let previous = if previous.is_truthy()? {
        match json.call_method1("loads", (previous,)) {
            Ok(value) if value.is_instance_of::<PyList>() => value,
            Ok(_) => empty,
            Err(err)
                if err.is_instance_of::<pyo3::exceptions::PyValueError>(py)
                    || err.is_instance_of::<pyo3::exceptions::PyTypeError>(py) =>
            {
                empty
            }
            Err(err) => return Err(err),
        }
    } else {
        empty
    };
    let seen = builtins.call_method1("set", (&previous,))?;
    let seen = seen.cast::<PySet>()?;
    let ordered = builtins.call_method1("list", (previous,))?;
    let mut candidates = Vec::new();
    if !run.is_none() {
        candidates.push(run);
    }
    let seats_are_list = seats.is_instance_of::<PyList>();
    if seats_are_list {
        for seat in seats.try_iter()? {
            let seat = seat?;
            if seat.is_instance_of::<PyDict>() && !get(&seat, "run_id")?.is_none() {
                candidates.push(get(&seat, "run_id")?);
            }
        }
    }
    for candidate in candidates {
        if !seen.contains(&candidate)? {
            seen.add(&candidate)?;
            ordered.call_method1("append", (candidate,))?;
        }
    }
    item.set_item("run_ids", dump(&json, &ordered)?)?;
    let writer = get(&payload, "writer")?;
    if writer.is_instance_of::<PyDict>() && !get(&writer, "model")?.is_none() {
        item.set_item("writer_model", get(&writer, "model")?)?;
    }
    if seats_are_list {
        let summary = PyList::empty(py);
        for seat in seats.try_iter()? {
            let seat = seat?;
            if seat.is_instance_of::<PyDict>() {
                let entry = PyDict::new(py);
                entry.set_item("model", get(&seat, "model")?)?;
                entry.set_item("verdict", get(&seat, "verdict")?)?;
                summary.append(entry)?;
            }
        }
        item.set_item("seat_models", dump(&json, summary.as_any())?)?;
    }
    Ok(())
}

/// Use the same compact, sorted, ASCII JSON that the Python cache stores.
fn dump<'py>(json: &Bound<'py, PyModule>, value: &Any<'py>) -> PyResult<Any<'py>> {
    let kwargs = PyDict::new(value.py());
    kwargs.set_item("sort_keys", true)?;
    kwargs.set_item("separators", (",", ":"))?;
    json.getattr("dumps")?.call((value,), Some(&kwargs))
}
