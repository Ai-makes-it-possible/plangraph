//! Apply the question rule where the Store defines and edits items, and keep `choices.refs`.
use super::super::{batch::method, delivery::refused, MethodDef, Object, Python, Raw, Result};
use crate::keeper_policy::question_rules::{self, parse_reference, Reference, KINDS};
use pg_worker_core::{host_command, run::record::valid_item_key};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    process::Command,
    time::{Duration, Instant},
};

/// What the Keeper saw of references outside the graph, read before a batch takes the writer;
/// `None` where the time ran out before it was seen.
pub(in super::super) type Observed = BTreeMap<Reference, Option<bool>>;

/// What one request may spend on git lookups, below the 15 s a caller waits for a create.
const LOOKUP_BUDGET: Duration = Duration::from_secs(8);
const MAX_REFS: usize = 10;
const MAX_REF_CHARS: usize = 200;
/// The audit fields of a running batch belong to it even while the request lock is free.
const AUDIT_FIELDS: [&str; 4] = [
    "_oversight_meta_list",
    "_oversight_ops",
    "_oversight_fail",
    "_oversight_denied_written",
];

/// Whether the rule covers an item of this kind.
pub(in super::super) fn covers(row: &Value) -> bool {
    row["kind"]
        .as_str()
        .is_some_and(|kind| KINDS.contains(&kind))
}

/// `choices` as sent or stored: an object, or the JSON text of one.
fn choices_of(value: &Value) -> Value {
    value
        .as_str()
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or_else(|| value.clone())
}

/// Let other requests run while something outside the database is read.
fn unlocked<'py, T>(
    py: &'py Python,
    store: &Object<'py>,
    work: impl FnOnce() -> Result<T>,
) -> Result<T> {
    if store.attr_or_none("_batch")?.truth()? {
        return work(); // The batch holds the writer; its references were read before.
    }
    let audit = AUDIT_FIELDS
        .iter()
        .map(|name| store.attr_or_none(name))
        .collect::<Result<Vec<_>>>()?;
    let timing = py.module("plangraph.keeper.timing")?;
    let outside = timing.method("outside_request_lock", &[])?;
    let result = py.with(&outside, |_| work());
    for (name, value) in AUDIT_FIELDS.into_iter().zip(audit) {
        store.set(name, &value)?;
    }
    result
}

/// The configured checkout and default ref of a project.
fn repository<'py>(
    py: &'py Python,
    store: &Object<'py>,
    project: &str,
) -> Result<Option<(String, String)>> {
    let git = store.method("_adapter", &[&py.text("git")?])?;
    if !git.truth()? {
        return Ok(None);
    }
    let project = py.text(project)?;
    let path = git.method("repo_path", &[&project])?;
    if !path.truth()? {
        return Ok(None);
    }
    let reference = git.method("repo_ref", &[&project])?;
    Ok(Some((py.decode(&path)?, py.decode(&reference)?)))
}

/// Run one read-only git command; `None` when it fails or the request's time is up.
fn git(repo: &str, args: &[&str], deadline: Instant) -> Option<Vec<u8>> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return None;
    }
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0");
    host_command::output(&mut command, left).ok()
}

/// A decision in the decisions log, a file on the default branch or a pull request of origin.
fn opens_outside<'py>(
    py: &'py Python,
    store: &Object<'py>,
    reference: &Reference,
    deadline: Instant,
) -> Result<bool> {
    match reference {
        Reference::Item(_) => Ok(false),
        Reference::Decision(id) => {
            let adapter = store.method("_adapter", &[&py.text("decisions")?])?;
            if !adapter.truth()? {
                return Ok(false);
            }
            let id = py.text(id)?;
            unlocked(py, store, || {
                match adapter
                    .attr("has")?
                    .call_preserving_error(&[&id], || Ok(()))?
                {
                    Some(found) => found.truth(),
                    None => {
                        py.clear_exception(); // An unreadable log opens nothing.
                        Ok(false)
                    }
                }
            })
        }
        Reference::Document { repo, path } => {
            let Some((checkout, branch)) = repository(py, store, repo)? else {
                return Ok(false);
            };
            unlocked(py, store, || {
                Ok(py.native(|| {
                    // A clone without origin's branch has only its own to read. Else the file
                    // must be on origin's: an old local branch may still hold a removed one.
                    let name = branch.strip_prefix("refs/heads/").unwrap_or(&branch);
                    let origin = format!("refs/remotes/origin/{name}");
                    let list = ["for-each-ref", "--format=%(refname)", &origin];
                    // Without an answer neither branch is known to be the right one.
                    let Some(found) = git(&checkout, &list, deadline) else {
                        return false;
                    };
                    let listed = found.split(|b| *b == b'\n').any(|l| l == origin.as_bytes());
                    let at = if listed { &origin } else { &branch };
                    git(
                        &checkout,
                        &["cat-file", "-t", &format!("{at}:{path}")],
                        deadline,
                    )
                    .is_some_and(|kind| kind.starts_with(b"blob"))
                }))
            })
        }
        Reference::Pull { repo, number } => {
            let Some((checkout, _)) = repository(py, store, repo)? else {
                return Ok(false);
            };
            let head = format!("refs/pull/{number}/head");
            unlocked(py, store, || {
                Ok(py.native(|| {
                    let list = ["ls-remote", "--exit-code", "origin", &head];
                    git(&checkout, &list, deadline).is_some()
                }))
            })
        }
    }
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
    let mut missing = question_rules::missing(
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
                    Ok(false)
                }
                None => opens_outside(py, store, outside, deadline),
            },
        },
    )?;
    if !missing.is_empty() && (cut || Instant::now() >= deadline) {
        missing.push("reference lookups ran out of time; send it again".into());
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

/// Collect the references a question can name from this key.
fn want(wanted: &mut BTreeSet<Reference>, key: &str, row: &Value) {
    wanted.extend(question_rules::references(
        key.split(':').next().unwrap_or_default(),
        row["description"].as_str().unwrap_or_default(),
        &choices_of(&row["choices"]),
    ));
}

/// Keep the row fields that determine which references an edit can name.
fn question_fields(row: &Value) -> Value {
    json!({"kind": row["kind"], "description": row["description"], "choices": row["choices"]})
}

/// Possible drafts at one key, with stored occupancy checked on first use.
#[derive(Default)]
struct RowsAtKey {
    stored: Option<bool>,
    drafts: HashSet<Value>,
}

/// The candidate rows and alias destinations produced by earlier batch operations.
#[derive(Default)]
struct BatchRows {
    rows: BTreeMap<String, RowsAtKey>,
    locations: BTreeMap<String, BTreeSet<String>>,
}

impl BatchRows {
    /// Read the stored row once, alongside any drafts supplied by the batch.
    fn at<'py>(
        &mut self,
        py: &'py Python,
        store: &Object<'py>,
        key: &str,
    ) -> Result<&mut RowsAtKey> {
        let candidates = self.rows.entry(key.to_owned()).or_default();
        if candidates.stored.is_none() {
            let row = super::super::spec_prerequisites::item(py, store, key)?;
            let stored = !row.is_null();
            candidates.stored = Some(stored);
            if stored {
                candidates.drafts.insert(question_fields(&row));
            }
        }
        Ok(candidates)
    }

    /// Add a possible move while keeping the source drafts available if the Store refuses it.
    fn rehome<'py>(
        &mut self,
        py: &'py Python,
        store: &Object<'py>,
        locations: &BTreeSet<String>,
        destination: String,
    ) -> Result<()> {
        // Stored rows and aliases keep their keys occupied. Earlier batch creates can roll back.
        if super::super::spec_prerequisites::resolve(py, store, &destination)? != destination
            || self.at(py, store, &destination)?.stored == Some(true)
        {
            return Ok(());
        }
        let mut sources = BTreeSet::new();
        let mut moved = HashSet::new();
        for key in locations {
            if key == &destination {
                continue;
            }
            let drafts = &self.at(py, store, key)?.drafts;
            if !drafts.is_empty() {
                sources.insert(key.clone());
                moved.extend(drafts.iter().cloned());
            }
        }
        if sources.is_empty() {
            return Ok(());
        }
        for possible in self.locations.values_mut() {
            if !possible.is_disjoint(&sources) {
                possible.insert(destination.clone());
            }
        }
        for source in sources {
            self.locations
                .entry(source.clone())
                .or_insert_with(|| BTreeSet::from([source]))
                .insert(destination.clone());
        }
        self.rows
            .entry(destination)
            .or_default()
            .drafts
            .extend(moved);
        Ok(())
    }
}

/// Read external references in the possible project scopes before the batch takes the writer.
/// The edit selects observations using the key that the Store resolves inside the batch.
pub(in super::super) fn observe<'py>(
    py: &'py Python,
    store: &Object<'py>,
    ops: &[Value],
) -> Result<Observed> {
    let mut wanted = BTreeSet::new();
    let mut batch = BatchRows::default();
    for op in ops {
        let kind = op["op"].as_str().unwrap_or_default();
        if kind == "create" {
            let item = &op["item"];
            let created = item
                .as_array()
                .map_or(std::slice::from_ref(item), Vec::as_slice);
            for row in created {
                let Some(key) = row_key(row) else { continue };
                if covers(row) {
                    want(&mut wanted, &key, row);
                }
                batch
                    .rows
                    .entry(key)
                    .or_default()
                    .drafts
                    .insert(question_fields(row));
            }
            continue;
        }
        let fields = &op["fields"];
        let decides = kind == "edit" && DECIDING.iter().any(|name| fields.get(name).is_some());
        if !decides && !matches!(kind, "set_kind" | "rehome") {
            continue;
        }
        let Some(key) = op["key"].as_str() else {
            continue;
        };
        let key = super::super::spec_prerequisites::resolve(py, store, key)?;
        let locations = batch
            .locations
            .get(&key)
            .cloned()
            .unwrap_or_else(|| BTreeSet::from([key.clone()]));
        if kind == "rehome" {
            if let (Some(project), Some((_, id))) =
                (op["new_project"].as_str(), key.split_once(':'))
            {
                batch.rehome(py, store, &locations, format!("{project}:{id}"))?;
            }
            continue;
        }
        let ambiguous = locations.len() > 1;
        for key in locations {
            let drafts = &mut batch.at(py, store, &key)?.drafts;
            let mut updated = HashSet::with_capacity(drafts.len());
            for mut row in drafts.iter().cloned() {
                if kind == "set_kind" {
                    row["kind"] = op["kind"].clone();
                } else {
                    for name in ["description", "choices"] {
                        if let Some(value) = fields.get(name) {
                            row[name] = value.clone();
                        }
                    }
                    if covers(&row) {
                        want(&mut wanted, &key, &row);
                    }
                }
                updated.insert(row);
            }
            if ambiguous {
                // This key may keep its previous draft when the operation resolves elsewhere.
                drafts.extend(updated);
            } else {
                *drafts = updated;
            }
        }
    }
    let deadline = Instant::now() + LOOKUP_BUDGET;
    let mut observed = Observed::new();
    for reference in wanted {
        if !matches!(reference, Reference::Item(_)) {
            let found = opens_outside(py, store, &reference, deadline)?;
            // A git lookup the time cut short says nothing about its reference.
            let cut = !found
                && !matches!(reference, Reference::Decision(_))
                && Instant::now() >= deadline;
            observed.insert(reference, (!cut).then_some(found));
        }
    }
    Ok(observed)
}

static CHOICES: MethodDef = method(c"native_keeper_choices", choices);

/// Store `choices.refs` beside the fields the Keeper already checks, and read the word `none`
/// as "no default".
unsafe extern "C" fn choices(original: Raw, args: Raw) -> Raw {
    super::super::batch::invoke(original, args, |py, original, args| {
        let value = args.tuple_at(0)?;
        let kind = args.tuple_at(1)?;
        let key = args.tuple_at(2)?;
        let decoded = value.decode_json::<Value>().ok().map(|v| choices_of(&v));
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
