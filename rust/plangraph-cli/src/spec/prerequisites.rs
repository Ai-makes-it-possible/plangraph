//! Parse the card and Markdown representations of dispatch gates.

use saphyr::Yaml;
use serde::Serialize;
use std::collections::BTreeSet;

pub(super) const HEADING: &str = "## Dispatch prerequisites";
pub(super) const EMPTY_HOLD: Declaration = Declaration::HeldAtDispatch { value: false };

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum Declaration {
    Item { key: String },
    OperatorQuestion { id: String },
    HeldAtDispatch { value: bool },
}

impl Declaration {
    /// Format one complete declaration in the spec authoring grammar.
    pub(super) fn declaration(&self) -> String {
        match self {
            Self::Item { key } => format!("- Item {key}"),
            Self::OperatorQuestion { id } => format!("- Operator question {id}"),
            Self::HeldAtDispatch { value } => format!("- Held at dispatch {value}"),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Prerequisites {
    pub(crate) items: BTreeSet<String>,
    pub(crate) questions: BTreeSet<String>,
    pub(crate) held: bool,
}

/// Parse both representations and require exact agreement for every declared packet.
pub(super) fn validate(
    key: &str,
    spec: &str,
    card: &Yaml<'_>,
) -> Result<Option<Prerequisites>, String> {
    let (prose, typed) = match (markdown(spec)?, card.as_mapping_get("prerequisites")) {
        (Some(prose), Some(typed)) => (prose, typed),
        (None, None) => return Ok(None),
        _ => return Err("prerequisites: require both the Markdown section and card list".into()),
    };
    let entries = typed
        .as_sequence()
        .ok_or("prerequisites: expected a list")?;
    let mut declarations = BTreeSet::new();
    let mut result = Prerequisites::default();
    let mut hold = None;
    for entry in entries {
        let declaration = typed_entry(entry)?;
        match &declaration {
            Declaration::Item { key: required } => {
                if !valid_dependency_key(required) || required == key {
                    return Err("prerequisites: malformed item key or self dependency".into());
                }
                if !result.items.insert(required.clone()) {
                    return Err("prerequisites: duplicate item key".into());
                }
            }
            Declaration::OperatorQuestion { id } => {
                if !super::safe_stem(id) || !result.questions.insert(id.clone()) {
                    return Err("prerequisites: malformed or duplicate question ID".into());
                }
            }
            Declaration::HeldAtDispatch { value } => {
                if hold.replace(*value).is_some() {
                    return Err("prerequisites: exactly one boolean hold is required".into());
                }
            }
        }
        declarations.insert(declaration.declaration());
    }
    result.held = hold.ok_or("prerequisites: exactly one boolean hold is required")?;
    if prose != declarations {
        return Err("prerequisites: Markdown and card declarations differ".into());
    }
    Ok(Some(result))
}

/// Decode a typed entry with exactly the fields for its variant.
fn typed_entry(entry: &Yaml<'_>) -> Result<Declaration, String> {
    let get = |field| entry.as_mapping_get(field);
    let decoded = match get("kind").and_then(Yaml::as_str) {
        Some("item") => get("key")
            .and_then(Yaml::as_str)
            .map(|key| Declaration::Item { key: key.into() }),
        Some("operator_question") => get("id")
            .and_then(Yaml::as_str)
            .map(|id| Declaration::OperatorQuestion { id: id.into() }),
        Some("held_at_dispatch") => get("value")
            .and_then(Yaml::as_bool)
            .map(|value| Declaration::HeldAtDispatch { value }),
        _ => None,
    };
    decoded
        .filter(|_| entry.as_mapping().is_some_and(|fields| fields.len() == 2))
        .ok_or_else(|| "prerequisites: unknown kind or field, or invalid value type".into())
}

/// Read explicit declarations without interpreting ordinary Markdown prose.
fn markdown(spec: &str) -> Result<Option<BTreeSet<String>>, String> {
    let mut found = None::<BTreeSet<String>>;
    let mut in_section = false;
    let mut fence = None;
    for line in spec.lines() {
        if !in_section {
            let delimiter = fence_delimiter(line);
            if let Some((marker, width)) = fence {
                if delimiter.is_some_and(|(end, count, tail)| {
                    end == marker && count >= width && tail.trim().is_empty()
                }) {
                    fence = None;
                }
                continue;
            }
            if let Some((marker, width, tail)) = delimiter {
                if marker != b'`' || !tail.contains('`') {
                    fence = Some((marker, width));
                    continue;
                }
            }
        }
        if line == HEADING {
            if found.replace(BTreeSet::new()).is_some() {
                return Err("prerequisites: duplicate Markdown section".into());
            }
            in_section = true;
            continue;
        }
        if line.starts_with("# ") || line.starts_with("## ") {
            in_section = false;
        }
        let declaration = line
            .strip_prefix("- Item ")
            .is_some_and(valid_dependency_key)
            || line
                .strip_prefix("- Operator question ")
                .is_some_and(super::safe_stem)
            || matches!(line, "- Held at dispatch true" | "- Held at dispatch false");
        if in_section && !line.trim().is_empty() {
            if !declaration || !found.as_mut().unwrap().insert(line.to_owned()) {
                return Err("prerequisites: invalid or duplicate Markdown declaration".into());
            }
        } else if declaration {
            return Err("prerequisites: declaration outside its Markdown section".into());
        }
    }
    Ok(found)
}

/// Recognize a CommonMark fence delimiter at zero to three spaces of indentation.
fn fence_delimiter(line: &str) -> Option<(u8, usize, &str)> {
    let rest = line.trim_start_matches(' ');
    if line.len() - rest.len() > 3 {
        return None;
    }
    let marker @ (b'`' | b'~') = *rest.as_bytes().first()? else {
        return None;
    };
    let width = rest.bytes().take_while(|byte| *byte == marker).count();
    (width >= 3).then(|| (marker, width, &rest[width..]))
}

/// Accept the canonical single-colon keys supported by Keeper definitions.
fn valid_dependency_key(key: &str) -> bool {
    pg_worker_core::run::record::valid_item_key(key)
        && key.split_once(':').is_some_and(|(_, id)| !id.contains(':'))
}
