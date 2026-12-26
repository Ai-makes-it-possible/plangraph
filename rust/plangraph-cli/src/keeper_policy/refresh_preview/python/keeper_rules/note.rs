//! A stored definition note loses lines only when the edit says so, `append_note` keeps the
//! stored text as an exact prefix, and `show` carries the note.
use super::super::{
    batch::{invoke, keywords, method},
    delivery::refused,
};
use super::{MethodDef, Object, Python, Raw, Result};
use serde_json::{Map, Value};
use std::{cell::RefCell, collections::BTreeMap};

/// What the running edit may do to the stored note.
#[derive(Clone, Default)]
enum Allowed {
    /// Every stored line stays. This holds for any edit that says nothing else.
    #[default]
    Keep,
    Replace,
    /// The new note extends this stored text, which must still be the stored one.
    Append(Option<String>),
}

thread_local! {
    static ALLOWED: RefCell<Allowed> = RefCell::default();
}

static EDIT: MethodDef = keywords(c"native_note_edit", edit);
static CHECK: MethodDef = method(c"native_note_check", check);
static SHOW: MethodDef = method(c"native_note_show", show);

const BOUND: &str = "_native_note_rule";

/// Bind the rule over every hook that is already on the Store class.
pub(super) fn install(py: &Python) -> Result<()> {
    let store = py.module("plangraph.keeper.store")?.attr("Store")?;
    let builtins = py.module("builtins")?;
    if builtins
        .method("hasattr", &[&store, &py.text(BOUND)?])?
        .truth()?
    {
        return Ok(());
    }
    let input = py
        .module("plangraph.keeper.store_input")?
        .attr("InputMixin")?;
    // The Keeper runs this check before and again under its writer lock.
    let original = input.attr("_check_criteria_amendment")?;
    input.set(
        "_check_criteria_amendment",
        &py.scoped_callable(&CHECK, &original)?,
    )?;
    py.bind_method(&store, "_edit", &EDIT)?;
    py.bind_method(&store, "_show", &SHOW)?;
    store.set(BOUND, &builtins.attr("True")?)
}

/// Arguments: store, principal, key, fields, now.
unsafe extern "C" fn edit(original: Raw, arguments: Raw, kwargs: Raw) -> Raw {
    invoke(original, arguments, |py, original, args| {
        let store = args.tuple_at(0)?;
        let key = args.tuple_at(2)?;
        let fields: Option<Value> = args.tuple_at(3)?.decode_json().ok();
        let Some(Value::Object(mut fields)) = fields else {
            return original.forward_keywords(&args, kwargs);
        };
        if !fields.contains_key("append_note") && !fields.contains_key("replace_note") {
            return original.forward_keywords(&args, kwargs);
        }
        let allowed = match controls(py, &store, &key, &mut fields)? {
            Ok(Some(allowed)) => allowed,
            Ok(None) => return Ok(None),
            Err(reason) => return refused(py, "validation", reason),
        };
        let passed = py.arguments(&[
            &store,
            &args.tuple_at(1)?,
            &key,
            &py.json(&fields)?,
            &args.tuple_at(4)?,
        ])?;
        let outer = ALLOWED.replace(allowed);
        let result = original.forward_keywords(&passed, kwargs);
        ALLOWED.set(outer);
        result
    })
}

/// Take the request-only controls out of `fields`. `Ok(None)` leaves the Keeper's own refusal.
fn controls<'py>(
    py: &'py Python,
    store: &Object<'py>,
    key: &Object<'py>,
    fields: &mut Map<String, Value>,
) -> Result<std::result::Result<Option<Allowed>, &'static str>> {
    let replace = match fields.remove("replace_note") {
        None => false,
        Some(Value::Bool(replace)) => replace,
        Some(_) => return Ok(Err("replace_note must be true or false")),
    };
    let Some(append) = fields.remove("append_note") else {
        if !fields.contains_key("note") {
            return Ok(Err("replace_note needs a note"));
        }
        return Ok(Ok(Some(if replace {
            Allowed::Replace
        } else {
            Allowed::Keep
        })));
    };
    let Some(append) = append.as_str().filter(|text| !text.is_empty()) else {
        return Ok(Err("append_note must be a non-empty string"));
    };
    if replace || fields.contains_key("note") {
        return Ok(Err("append_note goes without note and replace_note"));
    }
    let Some(item) = store
        .attr("_get_or_refuse")?
        .call_preserving_error(&[key], || Ok(()))?
    else {
        return Ok(Ok(None));
    };
    let stored: Option<String> = item
        .method("__getitem__", &[&py.text("note")?])?
        .decode_json()?;
    let old = stored.as_deref().unwrap_or("");
    let gap = if old.is_empty() || old.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    fields.insert("note".into(), Value::String(format!("{old}{gap}{append}")));
    Ok(Ok(Some(Allowed::Append(stored))))
}

/// Arguments: item, fields, amendment.
unsafe extern "C" fn check(original: Raw, arguments: Raw) -> Raw {
    invoke(original, arguments, |py, original, args| {
        let Some(done) = original.forward_preserving_error(&args, || Ok(()))? else {
            return Ok(None);
        };
        let fields = args.tuple_at(1)?;
        let note = py.text("note")?;
        if !fields.method("__contains__", &[&note])?.truth()? {
            return Ok(Some(done));
        }
        let item = args.tuple_at(0)?;
        let stored: Option<String> = item.method("__getitem__", &[&note])?.decode_json()?;
        match ALLOWED.with_borrow(Clone::clone) {
            Allowed::Replace => Ok(Some(done)),
            Allowed::Append(base) if base == stored => Ok(Some(done)),
            Allowed::Append(_) => {
                refused(py, "conflict", "the note changed while it was appended to")
            }
            Allowed::Keep => {
                // A value that is no text keeps no line; the Keeper's own checks name it.
                let new: Option<String> = fields
                    .method("__getitem__", &[&note])?
                    .decode_json()
                    .unwrap_or_default();
                let lost = dropped(
                    stored.as_deref().unwrap_or(""),
                    new.as_deref().unwrap_or(""),
                );
                if lost == 0 {
                    return Ok(Some(done));
                }
                refused(
                    py,
                    "note_would_be_replaced",
                    &format!(
                        "this edit drops {lost} stored note line(s); send append_note to add \
                         text, or replace_note: true to replace the note"
                    ),
                )
            }
        }
    })
}

/// Non-empty lines of `old`, counted each time they occur, that `new` no longer holds.
fn dropped(old: &str, new: &str) -> usize {
    let mut held: BTreeMap<&str, usize> = BTreeMap::new();
    for line in new.lines() {
        *held.entry(line).or_default() += 1;
    }
    old.lines()
        .filter(|line| !line.is_empty())
        .filter(|line| match held.get_mut(line) {
            Some(count) if *count > 0 => {
                *count -= 1;
                false
            }
            _ => true,
        })
        .count()
}

/// Arguments: store, key.
unsafe extern "C" fn show(original: Raw, arguments: Raw) -> Raw {
    invoke(original, arguments, |py, original, args| {
        let Some(info) = original.forward_preserving_error(&args, || Ok(()))? else {
            return Ok(None);
        };
        let store = args.tuple_at(0)?;
        let key = args.tuple_at(1)?;
        let Some(item) = store
            .attr("_get_or_refuse")?
            .call_preserving_error(&[&key], || Ok(()))?
        else {
            return Ok(None);
        };
        let note = item.method("__getitem__", &[&py.text("note")?])?;
        if note.truth()? {
            info.method("__setitem__", &[&py.text("note")?, &note])?;
        }
        Ok(Some(info))
    })
}

#[cfg(test)]
mod tests {
    use super::dropped;

    #[test]
    fn a_line_counts_each_time_and_either_line_ending_reads_the_same() {
        assert_eq!(dropped("a\r\nb\r\n\r\n", "b\na"), 0);
        assert_eq!(dropped("a\na\nb", "a\nb"), 1);
        assert_eq!(dropped("a\n\nb", "c"), 2);
        assert_eq!(dropped("", "c"), 0);
    }
}
