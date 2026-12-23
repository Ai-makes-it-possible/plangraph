//! Shape a cached snapshot with the existing S1 selection and timestamp primitives.
use super::{super::deployment::put_counts, cache::bytes, Object, Python, Result};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// Select from the canonical graph without a Rust JSON conversion of legacy numbers or strings.
pub(super) fn encode(py: &Python, body: &[u8], filters: &Value) -> Result<Vec<u8>> {
    let json = py.module("json")?;
    let graph = json.method("loads", &[&bytes(py, body)?])?;
    let s1 = py.module("plangraph.keeper.snapshot_filter")?;
    let selected = s1.attr("_selected")?;
    let instant = s1.attr("_instant")?;
    let settings = py.json(filters)?;
    let builtins = py.module("builtins")?;
    let none = builtins.attr("None")?;
    let items = builtins.method("list", &[])?;
    let decisions = py.dict()?;
    let decisions_in = get(&graph, "decision_text")?;
    let mut count = 0;
    let mut states = BTreeMap::new();
    for item in sequence(&get(&graph, "items")?)? {
        if selected
            .call(&[&item, &get(&item, "done_at")?, &settings], &[])?
            .truth()?
        {
            count += 1;
            let state = py.decode(&get(&item, "effective_state")?)?;
            *states.entry(state).or_default() += 1;
            for record in sequence(&get(&item, "evidence")?)? {
                if py.decode(&get(&record, "kind")?)? != "decision" {
                    continue;
                }
                let reference = get(&record, "ref")?;
                if !builtins
                    .method("isinstance", &[&reference, &builtins.attr("dict")?])?
                    .truth()?
                {
                    continue;
                }
                let id = reference.method("get", &[&py.text("id")?, &none])?;
                if builtins
                    .method("isinstance", &[&id, &builtins.attr("str")?])?
                    .truth()?
                    && decisions_in.method("__contains__", &[&id])?.truth()?
                {
                    decisions.method(
                        "__setitem__",
                        &[&id, &decisions_in.method("__getitem__", &[&id])?],
                    )?;
                }
            }
            items.method("append", &[&fields(py, &item, filters)?])?;
        }
    }
    set(&graph, "decision_text", &decisions)?;
    set(&graph, "items", &items)?;
    if let Some(since) = filters["since"].as_str() {
        let bound = instant.call(&[&py.text(since)?], &[])?;
        let activity = builtins.method("list", &[])?;
        for entry in sequence(&get(&graph, "activity")?)? {
            let when = instant.call(&[&get(&entry, "ts")?], &[])?;
            if when.method("__ge__", &[&bound])?.truth()? {
                activity.method("append", &[&entry])?;
            }
        }
        set(&graph, "activity", &activity)?;
    }
    let mut echo = filters.clone();
    echo["total"] = json!(count);
    let mut returned = count;
    if let Some(blocks) = filters["blocks"].as_array() {
        let names: Vec<String> = s1.attr("BLOCKS")?.decode_json()?;
        for name in names {
            if !blocks.iter().any(|entry| entry == &name) {
                graph.method("__delitem__", &[&py.text(&name)?])?;
                if name == "items" {
                    returned = 0;
                }
            }
        }
    }
    echo["returned"] = json!(returned);
    // The fresh reader counts the returned rows only, and appends the counts after the echo.
    graph.method("__delitem__", &[&py.text("effective_counts")?])?;
    set(&graph, "filter", &py.json(&echo)?)?;
    if graph
        .method("__contains__", &[&py.text("items")?])?
        .truth()?
    {
        put_counts(py, &graph, &states)?;
    }
    py.decode(&json.method("dumps", &[&graph])?)
        .map(String::into_bytes)
}

/// Preserve selected values verbatim, including values outside JSON's number grammar.
fn fields<'py>(py: &'py Python, item: &Object<'py>, filters: &Value) -> Result<Object<'py>> {
    let Some(fields) = filters["fields"].as_array() else {
        return Ok(item.owned());
    };
    let projected = py.dict()?;
    let wanted: Vec<&str> = fields.iter().filter_map(Value::as_str).collect();
    // Keep the item's own field order, which is the order the fresh reader returns.
    let names = py.module("builtins")?.method("list", &[item])?;
    for name in sequence(&names)? {
        let name = py.decode(&name)?;
        if name == "answer"
            && wanted.contains(&"merged_on_default")
            && !item
                .method("__contains__", &[&py.text("merged_on_default")?])?
                .truth()?
        {
            set(&projected, "merged_on_default", &py.json(&false)?)?;
        }
        if name == "key" || wanted.contains(&name.as_str()) {
            set(&projected, &name, &get(item, &name)?)?;
        }
    }
    Ok(projected)
}

/// Read a key from a decoded snapshot mapping.
fn get<'py>(mapping: &Object<'py>, name: &str) -> Result<Object<'py>> {
    mapping.method("__getitem__", &[&mapping.python.text(name)?])
}

/// Set a key on a fixture-local decoded snapshot mapping.
fn set<'py>(mapping: &Object<'py>, name: &str, value: &Object<'py>) -> Result<()> {
    mapping
        .method("__setitem__", &[&mapping.python.text(name)?, value])
        .map(drop)
}

/// Load a Python array's references without converting its elements to Rust JSON.
fn sequence<'py>(list: &Object<'py>) -> Result<Vec<Object<'py>>> {
    let py = list.python;
    let len: i64 = list.method("__len__", &[])?.decode_json()?;
    (0..len)
        .map(|index| list.method("__getitem__", &[&py.int(index as _)?]))
        .collect()
}
