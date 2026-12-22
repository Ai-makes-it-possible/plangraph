//! Judge whether an item's spec on a pinned main tip still describes the code it names.
mod confirmation;
pub mod migrate;
pub mod store;
mod tree;
pub use confirmation::Confirmation;
pub(crate) use tree::git;
use tree::Changes;
pub use tree::Tree;

use saphyr::{LoadableYamlNode, Yaml};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

use crate::spec::render::{header, validate_packet};

/// A confirmation admits claims and first starts for this long.
pub const CONFIRMATION_SECONDS: f64 = 86_400.0;
/// The canonical Markdown, card and tree paths of a spec.
pub fn spec_paths(id: &str) -> [String; 3] {
    ["md", "card.yaml", "tree.tsv"].map(|extension| format!("docs/specs/{id}.{extension}"))
}

/// Blob ID of each canonical spec file; `None` records an absent companion.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Slots {
    // A custom deserializer makes each field required: absent is recorded, never omitted.
    #[serde(deserialize_with = "Option::deserialize")]
    pub md: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub card: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub tree: Option<String>,
}

/// What a full evaluation found.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Evaluation {
    /// `None` for a current spec, else `needs_spec` or `spec_stale`.
    pub code: Option<&'static str>,
    pub reason: String,
    pub changed: Vec<String>,
    pub missing: Vec<String>,
    pub slots: Slots,
    pub base: Option<String>,
    /// Declared paths that exist at the tip.
    pub present: Vec<String>,
}

impl Evaluation {
    /// One line naming the reason with the moved and missing files.
    pub fn detail(&self) -> String {
        let mut detail = self.reason.clone();
        for (label, paths) in [("changed", &self.changed), ("missing", &self.missing)] {
            if !paths.is_empty() {
                detail.push_str(&format!("; {label}: {}", paths.join(", ")));
            }
        }
        detail
    }
}

/// Content changes in these files do not make a spec stale.
fn shared(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    path.starts_with("docs/")
        || path.starts_with("docs-map.d/")
        || path.starts_with("changelog.d/")
        || path.ends_with(".md")
        || path.ends_with(".toml")
        || matches!(name, ".docs-map" | "main.rs" | "lib.rs" | "mod.rs")
}

/// The declared read and write paths of a card, or `None` when it names no write set for `id`.
pub(crate) fn card_scope(card: &str, id: &str) -> Option<BTreeSet<String>> {
    let documents = Yaml::load_from_str(card).ok()?;
    let facts = documents
        .first()?
        .as_mapping_get("cards")?
        .as_mapping_get(id)?;
    facts.as_mapping_get("write_set")?.as_sequence()?;
    Some(
        ["read_set", "write_set"]
            .iter()
            .filter_map(|field| facts.as_mapping_get(field)?.as_sequence())
            .flatten()
            .filter_map(Yaml::as_str)
            .map(|path| path.trim_end_matches('/').to_owned())
            .filter(|path| !path.is_empty() && !path.contains(['<', '*']))
            .collect(),
    )
}

fn under(declared: &str, path: &str) -> bool {
    path.strip_prefix(declared)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

fn renamed(status: char, old: &str, new: &str) -> String {
    match status {
        'R' => format!("{old} -> {new}"),
        _ => new.to_owned(),
    }
}

/// Split the changes under the declared scope into changed code and vanished paths.
fn compare(tree: &Tree, changes: &Changes, scope: &BTreeSet<String>) -> [Vec<String>; 2] {
    let (mut changed, mut missing) = (BTreeSet::new(), BTreeSet::new());
    for (status, old, new) in changes.iter() {
        for declared in scope {
            let (hit_old, hit_new) = (under(declared, old), under(declared, new));
            if matches!(status, 'D' | 'R') && hit_old && !tree.has(declared) {
                missing.insert(renamed(*status, old, new));
            } else if hit_old && !shared(old) || hit_new && !shared(new) {
                changed.insert(renamed(*status, old, new));
            }
        }
    }
    [changed, missing].map(|paths| paths.into_iter().collect())
}

/// Read the packet of `key` (`project:id`, or a bare ID) at the tip and compare its declared
/// code against its recorded base.
pub fn evaluate(tree: &Tree, key: &str) -> Evaluation {
    let (project, id) = key
        .split_once(':')
        .map_or((None, key), |(project, id)| (Some(project), id));
    let mut found = Evaluation {
        code: None,
        reason: "current".into(),
        changed: Vec::new(),
        missing: Vec::new(),
        slots: tree.slots(id),
        base: None,
        present: Vec::new(),
    };
    if let Err((code, reason)) = judge(tree, project, id, &mut found) {
        (found.code, found.reason) = (Some(code), reason);
    }
    found
}

fn judge(
    tree: &Tree,
    project: Option<&str>,
    id: &str,
    found: &mut Evaluation,
) -> Result<(), (&'static str, String)> {
    let unavailable = |reason| ("spec_gate_unavailable", reason);
    let stale = |reason: &str| ("spec_stale", reason.to_owned());
    let [md_path, card_path, tree_path] = spec_paths(id);
    let md = tree
        .text(&md_path)
        .map_err(unavailable)?
        .filter(|md| !md.trim().is_empty())
        .ok_or_else(|| ("needs_spec", format!("{md_path} is not on main")))?;
    let card = tree.text(&card_path).map_err(unavailable)?;
    let card = card.unwrap_or_default();
    let rows = tree.text(&tree_path).map_err(unavailable)?;
    let base = header(&md, "base commit")
        .ok()
        .filter(|base| base.len() == 40 && base.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or_else(|| stale("spec_base_missing"))?;
    found.base = Some(base.to_owned());
    tree.ancestor(base).map_err(stale)?;
    if let Some(scope) = card_scope(&card, id) {
        let changes = tree.changes(base).map_err(unavailable)?;
        [found.changed, found.missing] = compare(tree, &changes, &scope);
        found.present = scope.into_iter().filter(|path| tree.has(path)).collect();
    }
    if let Err(error) = validate_packet(id, project, &md, &card, &rows.unwrap_or_default()) {
        let part = ["card", "tree"]
            .into_iter()
            .find(|part| error.starts_with(part))
            .unwrap_or("packet");
        return Err(("spec_stale", format!("spec_{part}_incomplete: {error}")));
    }
    if found.changed.is_empty() && found.missing.is_empty() {
        Ok(())
    } else {
        Err(stale("spec_moved"))
    }
}
