//! Apply the question rule where the Store defines and edits items, and keep `choices.refs`.
use super::super::{batch::method, delivery::refused, MethodDef, Object, Python, Raw, Result};
use crate::keeper_policy::question_rules::{self, parse_reference, Reference, KINDS};
use pg_worker_core::run::record::valid_item_key;
use serde_json::{json, Value};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    time::{Duration, Instant},
};

#[path = "question_projection_lookups.rs"]
mod lookups;
#[path = "question_projection.rs"]
mod projection;
#[cfg(test)]
#[path = "question_projection_tests.rs"]
mod projection_tests;

/// What the Keeper saw of references outside the graph, read before a batch takes the writer;
/// `None` where time ran out before it was seen. Every operation shares these facts.
#[derive(Clone, Default)]
pub(in super::super) struct Observed {
    references: Rc<BTreeMap<Reference, Option<bool>>>,
    incomplete: bool,
}

impl Observed {
    /// An empty set of batch observations.
    pub(in super::super) fn new() -> Self {
        Self::default()
    }

    /// Publish a single shared map for the Store's create and edit hooks.
    fn from_reads(references: BTreeMap<Reference, Option<bool>>, incomplete: bool) -> Self {
        Self {
            references: Rc::new(references),
            incomplete,
        }
    }

    /// Return the fact about a reference in the edit's resolved scope.
    fn get(&self, reference: &Reference) -> Option<&Option<bool>> {
        self.references.get(reference)
    }
}

/// What one request may spend on git lookups, below the 15 s a caller waits for a create.
const LOOKUP_BUDGET: Duration = Duration::from_secs(8);
const MAX_REFS: usize = 10;
const MAX_REF_CHARS: usize = 200;
/// Whether the rule covers an item of this kind.
pub(in super::super) fn covers(row: &Value) -> bool {
    row["kind"]
        .as_str()
        .is_some_and(|kind| KINDS.contains(&kind))
}

/// `choices` as sent or stored: an object, or the JSON text of one.
fn choices_of(value: &Value) -> Cow<'_, Value> {
    value
        .as_str()
        .and_then(|text| serde_json::from_str(text).ok())
        .map_or(Cow::Borrowed(value), Cow::Owned)
}

/// The parts `row` lacks. Items of the same create open each other, an item never itself.
fn gaps<'py>(
    py: &'py Python,
    store: &Object<'py>,
    key: &str,
    row: &Value,
    peers: &BTreeSet<String>,
    observed: &Observed,
    deadline: Instant,
) -> Result<Vec<String>> {
    let mut cut = false;
    let mut projection_cut = false;
    let mut missing = question_rules::missing::<String>(
        key.split(':').next().unwrap_or_default(),
        row["description"].as_str().unwrap_or_default(),
        &choices_of(&row["choices"]),
        Some(chrono::Utc::now()),
        |reference| match reference {
            Reference::Item(name) => {
                let target = super::super::spec_prerequisites::resolve(py, store, name)?;
                if target == key {
                    return Ok(false);
                }
                Ok(peers.contains(&target)
                    || !super::super::spec_prerequisites::item(py, store, &target)?.is_null())
            }
            outside => match observed.get(outside) {
                Some(found) => {
                    cut |= found.is_none();
                    Ok(*found == Some(true))
                }
                // A batch holds the writer, so it runs no git here.
                None if !matches!(outside, Reference::Decision(_))
                    && store.attr_or_none("_batch")?.truth()? =>
                {
                    projection_cut |= observed.incomplete;
                    Ok(false)
                }
                None => {
                    let found = lookups::opens_outside(py, store, outside, deadline)?;
                    cut |= found.is_none();
                    Ok(found == Some(true))
                }
            },
        },
    )?;
    if !missing.is_empty() && (cut || Instant::now() >= deadline) {
        missing.push("reference lookups ran out of time; send it again".into());
    } else if !missing.is_empty() && projection_cut {
        missing
            .push("reference lookup planning reached its work limit; send a smaller batch".into());
    }
    Ok(missing)
}

/// The full key a create row asks for, when the Store accepts both names. It refuses every
/// other one without repeating it, so such a row is left to the Store: a refusal made before
/// its checks would carry what was pasted there into the reply and the audit log.
fn row_key(row: &Value) -> Option<String> {
    let name = |field: &str| {
        row[field].as_str().filter(|name| {
            !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        })
    };
    Some(format!("{}:{}", name("project")?, name("id")?))
}

/// Refuse a create that holds a question without its parts. `false`: the refusal is pending.
pub(in super::super) fn check_create<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    rows: &[Value],
    observed: &Observed,
) -> Result<bool> {
    let peers: BTreeSet<String> = rows.iter().filter_map(row_key).collect();
    let deadline = Instant::now() + LOOKUP_BUDGET;
    let mut refusals = Vec::new();
    for (index, row) in rows.iter().enumerate().filter(|(_, row)| covers(row)) {
        let Some(key) = row_key(row) else { continue };
        let project = py.text(row["project"].as_str().unwrap_or_default())?;
        if store
            .attr("_may_manage")?
            .call_preserving_error(&[principal, &project], || Ok(()))?
            .is_none()
        {
            return Ok(false);
        }
        let missing = gaps(py, store, &key, row, &peers, observed, deadline)?;
        if !missing.is_empty() {
            // The Store takes names of any length; only a bounded key is said again.
            let name = if valid_item_key(&key) {
                key
            } else {
                format!("item {}", index + 1)
            };
            refusals.push(question_rules::refusal(&name, &missing));
        }
    }
    if refusals.is_empty() {
        return Ok(true);
    }
    refused(py, "validation", &refusals.join("\n"))?;
    Ok(false)
}

/// The fields that decide whether a question meets the rule.
const DECIDING: [&str; 3] = ["title", "description", "choices"];

/// Refuse an edit that changes the text of a question and leaves it without its parts.
pub(in super::super) fn check_edit<'py>(
    py: &'py Python,
    store: &Object<'py>,
    key: &str,
    row: &Value,
    fields: &serde_json::Map<String, Value>,
    observed: &Observed,
) -> Result<bool> {
    let mut merged = row.clone();
    let mut touched = false;
    for name in DECIDING {
        if let Some(value) = fields.get(name) {
            // Only `choices` may arrive as JSON text; a title or description is its text.
            touched |= if name == "choices" {
                choices_of(value) != choices_of(&row[name])
            } else {
                *value != row[name]
            };
            merged[name] = value.clone();
        }
    }
    if !touched {
        return Ok(true);
    }
    let deadline = Instant::now() + LOOKUP_BUDGET;
    let missing = gaps(
        py,
        store,
        key,
        &merged,
        &BTreeSet::new(),
        observed,
        deadline,
    )?;
    // The lookups ran without the request lock: what was judged must still be what is stored.
    let now = super::super::spec_prerequisites::item(py, store, key)?;
    if DECIDING.iter().any(|name| now[name] != row[name]) {
        let reason = format!("{key} changed while its references were read; send the edit again");
        refused(py, "conflict", &reason)?;
        return Ok(false);
    }
    if !missing.is_empty() {
        refused(py, "validation", &question_rules::refusal(key, &missing))?;
        return Ok(false);
    }
    Ok(true)
}

/// Read external references in possible edit scopes before the Store takes the writer.
pub(in super::super) fn observe<'py>(
    py: &'py Python,
    store: &Object<'py>,
    ops: &[Value],
) -> Result<Observed> {
    let (wanted, incomplete) = projection::project(py, store, ops)?.into_lookups();
    lookups::read_observations(
        wanted,
        incomplete,
        Instant::now() + LOOKUP_BUDGET,
        Instant::now,
        |reference, deadline| lookups::opens_outside(py, store, reference, deadline),
    )
}

static CHOICES: MethodDef = method(c"native_keeper_choices", choices);

/// Store `choices.refs` beside the fields the Keeper already checks, and read the word `none`
/// as "no default".
unsafe extern "C" fn choices(original: Raw, args: Raw) -> Raw {
    super::super::batch::invoke(original, args, |py, original, args| {
        let value = args.tuple_at(0)?;
        let kind = args.tuple_at(1)?;
        let key = args.tuple_at(2)?;
        let decoded = value
            .decode_json::<Value>()
            .ok()
            .map(|v| choices_of(&v).into_owned());
        let Some(Value::Object(mut fields)) = decoded else {
            return original.call_preserving_error(&[&value, &kind, &key], || Ok(()));
        };
        let named_none = fields.get("default") == Some(&json!("none"))
            && !fields
                .get("options")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .any(|option| option["id"] == "none");
        if !fields.contains_key("refs") && !named_none {
            return original.call_preserving_error(&[&value, &kind, &key], || Ok(()));
        }
        let refs = fields.remove("refs").unwrap_or(Value::Null);
        let refs = match checked_refs(py, &refs, &key)? {
            Ok(refs) => refs,
            Err(reason) => return refused(py, "validation", &reason),
        };
        if named_none {
            fields.insert("default".into(), Value::Null);
        }
        let rest = py.json(&fields)?;
        let Some(stored) = original.call_preserving_error(&[&rest, &kind, &key], || Ok(()))? else {
            return Ok(None);
        };
        if refs.is_empty() {
            return Ok(Some(stored));
        }
        let text: Option<String> = stored.decode_json()?;
        let mut canonical: Value = match text {
            Some(text) => serde_json::from_str(&text).map_err(|error| error.to_string())?,
            None => json!({"options":[],"default":null,"deadline":null,"blocks":null}),
        };
        canonical["refs"] = json!(refs);
        let compact = py.json(&json!([",", ":"]))?;
        let yes = py.module("builtins")?.attr("True")?;
        py.module("json")?
            .attr("dumps")?
            .call(
                &[&py.json(&canonical)?],
                &[("sort_keys", &yes), ("separators", &compact)],
            )
            .map(Some)
    })
}

/// The references of `choices.refs`, each in a form the page can show.
fn checked_refs<'py>(
    py: &'py Python,
    refs: &Value,
    key: &Object<'py>,
) -> Result<std::result::Result<Vec<String>, String>> {
    let reason = format!(
        "choices refs must be at most {MAX_REFS} references such as item:KEY, decision:D-n, \
         doc:PATH or pr:NUMBER"
    );
    let list = match refs {
        Value::Null => return Ok(Ok(Vec::new())),
        Value::Array(list) if list.len() <= MAX_REFS => list,
        _ => return Ok(Err(reason)),
    };
    let guard = py.module("plangraph.keeper.credential_guard")?;
    let mut checked = Vec::new();
    for entry in list {
        let Some(text) = entry.as_str().filter(|text| {
            text.chars().count() <= MAX_REF_CHARS && parse_reference(text, "project").is_some()
        }) else {
            return Ok(Err(reason));
        };
        if guard
            .attr("guard")?
            .call_preserving_error(
                &[&py.text("choices refs")?, &py.text(text)?, key],
                || Ok(()),
            )?
            .is_none()
        {
            py.clear_exception();
            return Ok(Err("choices refs must not contain a credential".into()));
        }
        checked.push(text.to_owned());
    }
    Ok(Ok(checked))
}

/// Replace the choices check in both modules that imported it.
pub(super) fn bind(py: &Python) -> Result<()> {
    let input = py.module("plangraph.keeper.store_input")?;
    let original = input.attr("check_choices")?;
    if py.decode(&original.attr("__name__")?)? == "native_keeper_choices" {
        return Ok(());
    }
    let wrapped = py.scoped_callable(&CHOICES, &original)?;
    input.set("check_choices", &wrapped)?;
    py.module("plangraph.keeper.store_create")?
        .set("check_choices", &wrapped)
}
