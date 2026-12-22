//! Shape a cached snapshot with the existing S1 selection and timestamp primitives.
use super::{cache::bytes, Object, Python, Result};
use serde_json::{json, Value};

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
    for item in sequence(&get(&graph, "items")?)? {
        if selected
            .call(&[&item, &get(&item, "done_at")?, &settings], &[])?
            .truth()?
        {
            count += 1;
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
    set(&graph, "filter", &py.json(&echo)?)?;
    py.decode(&json.method("dumps", &[&graph])?)
        .map(String::into_bytes)
}

/// Preserve selected values verbatim, including values outside JSON's number grammar.
fn fields<'py>(py: &'py Python, item: &Object<'py>, filters: &Value) -> Result<Object<'py>> {
    let Some(fields) = filters["fields"].as_array() else {
        return Ok(item.owned());
    };
    let projected = py.dict()?;
    set(&projected, "key", &get(item, "key")?)?;
    for name in fields.iter().filter_map(Value::as_str) {
        if item.method("__contains__", &[&py.text(name)?])?.truth()? {
            set(&projected, name, &get(item, name)?)?;
        } else if name == "merged_on_default" {
            set(&projected, name, &py.json(&false)?)?;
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
