//! Project the question reference fields that can reach each key in a batch.
use super::super::super::spec_prerequisites::{item, resolve};
use super::{
    choices_of, covers, question_rules, row_key, Object, Python, Reference, Result, DECIDING,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[path = "question_projection_moves.rs"]
mod moves;
use moves::{Aliases, Locations};

/// Bound candidate associations and reference expansion under the shared request lock.
const PROJECTION_WORK: usize = 65_536;
type RefGroup = usize;
const EMPTY_GROUP: RefGroup = 0;

/// Charge by text size as well as by the number of visited records.
fn text_work(bytes: usize) -> usize {
    1 + bytes / 128
}

/// An explicit edit contributes just the supplied field. Other edits use its possible history.
fn groups_for(
    field: Option<Option<RefGroup>>,
    history: &BTreeSet<RefGroup>,
) -> impl Iterator<Item = RefGroup> + '_ {
    field
        .is_none()
        .then_some(history)
        .into_iter()
        .flatten()
        .copied()
        .chain(field.flatten())
}

/// Independent field histories. One member of each history can survive an op refusal.
#[derive(Default)]
struct Fields {
    question: bool,
    current: Option<CurrentFields>,
    descriptions: BTreeSet<RefGroup>,
    choices: BTreeSet<RefGroup>,
    can_use_description: bool,
}

impl Fields {
    /// Count the group associations used by this key.
    fn len(&self) -> usize {
        self.descriptions.len() + self.choices.len()
    }

    /// Retain possible fields from a row that could arrive here.
    fn merge(&mut self, other: &Self) {
        self.question |= other.question;
        self.current = self.current.or(other.current);
        self.descriptions.extend(&other.descriptions);
        self.choices.extend(&other.choices);
        self.can_use_description |= other.can_use_description;
    }

    /// Remember a choices value, including the branch that reads the description.
    fn remember_choices(&mut self, choices: Option<RefGroup>) {
        if let Some(group) = choices {
            self.choices.insert(group);
        } else {
            self.can_use_description = true;
        }
    }
}

/// The fields if the preceding operations at this key all succeeded.
#[derive(Clone, Copy)]
struct CurrentFields {
    description: RefGroup,
    choices: Option<RefGroup>,
}

impl CurrentFields {
    fn reference_group(self) -> RefGroup {
        self.choices.unwrap_or(self.description)
    }
}

/// Fields that may occupy a key and whether a stored row already occupies it.
#[derive(Default)]
struct Row {
    stored: Option<bool>,
    fields: Fields,
}

/// Shared reference groups and bounded projections for one request.
pub(super) struct Projection {
    groups: Vec<BTreeSet<Reference>>,
    rows: BTreeMap<String, Row>,
    locations: Aliases,
    emitted: BTreeMap<String, BTreeMap<RefGroup, bool>>,
    wanted: BTreeMap<Reference, bool>,
    left: usize,
    incomplete: bool,
}

impl Projection {
    /// Charge a candidate visit, a copied association, or reference text before expanding it.
    fn spend(&mut self, units: usize) -> bool {
        if let Some(left) = self.left.checked_sub(units) {
            self.left = left;
            true
        } else {
            self.incomplete = true;
            false
        }
    }

    /// Store a field's parsed references once. An empty repository marks an unqualified ref.
    fn group(&mut self, description: &str, choices: &Value) -> RefGroup {
        let group = self.groups.len();
        let mut references = question_rules::references("", description, choices);
        references.retain(|reference| !matches!(reference, Reference::Item(_)));
        self.groups.push(references);
        group
    }

    /// Read the description's fallback references.
    fn description(&mut self, description: &Value) -> RefGroup {
        let text = description.as_str().unwrap_or_default();
        if self.spend(text_work(text.len())) {
            self.group(text, &Value::Null)
        } else {
            EMPTY_GROUP
        }
    }

    /// Nonempty choices.refs suppresses the description even when its entries are invalid.
    fn choices(&mut self, choices: &Value) -> Option<RefGroup> {
        if !self.spend(text_work(choices.as_str().map_or(0, str::len))) {
            return None;
        }
        let choices = choices_of(choices);
        let refs = choices["refs"].as_array().filter(|refs| !refs.is_empty())?;
        if !self.spend(refs.len())
            || !self.spend(
                refs.iter()
                    .filter_map(Value::as_str)
                    .map(str::len)
                    .sum::<usize>()
                    / 128,
            )
        {
            return None;
        }
        Some(self.group("", &choices))
    }

    /// Read the reference-bearing fields of a sent or stored row.
    fn fields(&mut self, row: &Value) -> Fields {
        let current = CurrentFields {
            description: self.description(&row["description"]),
            choices: self.choices(&row["choices"]),
        };
        let mut fields = Fields {
            question: covers(row),
            current: Some(current),
            descriptions: BTreeSet::from([current.description]),
            ..Fields::default()
        };
        fields.remember_choices(current.choices);
        fields
    }

    /// Cache the snapshot row independently of the speculative creates at this key.
    fn load<'py>(&mut self, py: &'py Python, store: &Object<'py>, key: &str) -> Result<()> {
        if self.rows.get(key).is_some_and(|row| row.stored.is_some()) {
            return Ok(());
        }
        let row = item(py, store, key)?;
        let fields = (!row.is_null()).then(|| self.fields(&row));
        let state = self.rows.entry(key.to_owned()).or_default();
        state.stored = Some(fields.is_some());
        if let Some(fields) = fields {
            state.fields.merge(&fields);
            state.fields.current = fields.current;
        }
        Ok(())
    }

    /// Expand a group at most once per scope and priority.
    fn emit(&mut self, key: &str, group: RefGroup, preferred: bool) {
        let project = key.split(':').next().unwrap_or_default();
        if !self.spend(text_work(project.len())) {
            return;
        }
        if self
            .emitted
            .get(project)
            .and_then(|seen| seen.get(&group))
            .is_some_and(|&high| high || !preferred)
        {
            return;
        }
        self.emitted
            .entry(project.into())
            .or_default()
            .insert(group, preferred);
        // Split the field borrows so group templates stay shared while scoped facts are added.
        let Self {
            groups,
            wanted,
            left,
            incomplete,
            ..
        } = self;
        for reference in &groups[group] {
            let bytes = match reference {
                Reference::Item(_) => continue,
                Reference::Decision(id) => id.len(),
                Reference::Document { repo, path } => repo.len().max(project.len()) + path.len(),
                Reference::Pull { repo, .. } => repo.len().max(project.len()),
            };
            let Some(units) = left.checked_sub(text_work(bytes)) else {
                *incomplete = true;
                return;
            };
            *left = units;
            let mut reference = reference.clone();
            match &mut reference {
                Reference::Document { repo, .. } | Reference::Pull { repo, .. }
                    if repo.is_empty() =>
                {
                    project.clone_into(repo);
                }
                _ => {}
            }
            *wanted.entry(reference).or_default() |= preferred;
        }
    }

    /// Project a create's references and retain its possible fields for subsequent operations.
    fn create(&mut self, key: String, row: &Value) {
        let fields = self.fields(row);
        if fields.question {
            let current = fields.current.expect("parsed create fields");
            self.emit(&key, current.reference_group(), true);
        }
        self.rows.entry(key).or_default().fields.merge(&fields);
    }

    /// Read the references an edit would use and retain the older fields if it rolls back.
    fn edit<'py>(
        &mut self,
        py: &'py Python,
        store: &Object<'py>,
        locations: Locations,
        fields: &Value,
    ) -> Result<()> {
        let description = fields
            .get("description")
            .map(|value| self.description(value));
        let choices = fields.get("choices").map(|value| self.choices(value));
        for key in std::iter::once(&locations.preferred).chain(
            locations
                .keys
                .iter()
                .filter(|key| *key != &locations.preferred),
        ) {
            if !self.spend(text_work(key.len())) {
                break;
            }
            self.load(py, store, key)?;
            let fields = &mut self.rows.get_mut(key).expect("loaded edit key").fields;
            let Some(previous) = fields.current else {
                continue;
            };
            let mut row = std::mem::take(fields);
            let current = CurrentFields {
                description: description.unwrap_or(previous.description),
                choices: choices.unwrap_or(previous.choices),
            };
            if row.question {
                let preferred = (*key == locations.preferred).then(|| current.reference_group());
                let use_description =
                    choices.map_or(row.can_use_description, |choice| choice.is_none());
                let descriptions = groups_for(description.map(Some), &row.descriptions);
                let history = groups_for(choices, &row.choices).chain(
                    use_description
                        .then_some(descriptions)
                        .into_iter()
                        .flatten(),
                );
                for group in preferred
                    .into_iter()
                    .chain(history.filter(|group| Some(*group) != preferred))
                {
                    self.emit(key, group, Some(group) == preferred);
                    if self.incomplete {
                        break;
                    }
                }
            }
            row.current = Some(current);
            row.descriptions.extend(description);
            if let Some(choices) = choices {
                row.remember_choices(choices);
            }
            self.rows.get_mut(key).expect("loaded edit key").fields = row;
            if self.incomplete {
                break;
            }
        }
        Ok(())
    }

    /// Release the candidate state before external commands start.
    pub(super) fn into_lookups(self) -> (BTreeMap<Reference, bool>, bool) {
        (self.wanted, self.incomplete)
    }

    /// Count independent field associations for the bounded projection regression.
    #[cfg(test)]
    pub(super) fn retained_fields(&self, key: &str) -> usize {
        self.rows[key].fields.len()
    }
}

/// Collect the possible Git scopes before the Store acquires the writer.
pub(super) fn project<'py>(
    py: &'py Python,
    store: &Object<'py>,
    ops: &[Value],
) -> Result<Projection> {
    project_with_work(py, store, ops, PROJECTION_WORK)
}

/// Project with a finite budget. A small budget also lets tests exercise exhaustion cheaply.
pub(super) fn project_with_work<'py>(
    py: &'py Python,
    store: &Object<'py>,
    ops: &[Value],
    work: usize,
) -> Result<Projection> {
    let mut projection = Projection {
        groups: vec![BTreeSet::new()],
        rows: BTreeMap::new(),
        locations: BTreeMap::new(),
        emitted: BTreeMap::new(),
        wanted: BTreeMap::new(),
        left: work,
        incomplete: false,
    };
    for op in ops {
        if projection.incomplete || !projection.spend(1) {
            break;
        }
        let kind = op["op"].as_str().unwrap_or_default();
        if kind == "create" {
            let item = &op["item"];
            for row in item
                .as_array()
                .map_or(std::slice::from_ref(item), Vec::as_slice)
            {
                if !projection.spend(1) || projection.incomplete {
                    break;
                }
                if let Some(key) = row_key(row) {
                    projection.create(key, row);
                }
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
        let key = resolve(py, store, key)?;
        let Some(locations) = projection.locations(&key) else {
            break;
        };
        if kind == "rehome" {
            if let (Some(project), Some((_, id))) =
                (op["new_project"].as_str(), key.split_once(':'))
            {
                projection.rehome(py, store, locations, format!("{project}:{id}"))?;
            }
        } else if kind == "set_kind" {
            if covers(op) {
                for key in locations.keys {
                    if !projection.spend(1) {
                        break;
                    }
                    projection.load(py, store, &key)?;
                    projection
                        .rows
                        .get_mut(&key)
                        .expect("loaded kind key")
                        .fields
                        .question = true;
                }
            }
        } else {
            projection.edit(py, store, locations, fields)?;
        }
    }
    Ok(projection)
}
