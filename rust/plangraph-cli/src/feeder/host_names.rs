//! The one name of each computer: its id in the host registry.
use super::Policy;
use serde_json::Value;
use std::{
    collections::{btree_map::Entry, BTreeMap},
    fs, io,
    path::Path,
};

pub use pg_worker_core::hosts::names::{host_id, KnownNames, FORMER_HOST_NAMES};

/// Add the ids and aliases of a registry document to `known`, keeping what it already says.
pub(super) fn add_names(registry: &Value, known: &mut KnownNames) -> Result<(), String> {
    for host in registry["hosts"]
        .as_array()
        .ok_or("invalid host registry")?
    {
        let id = host["id"]
            .as_str()
            .ok_or("invalid registry host id")?
            .to_ascii_lowercase();
        known.entry(id.clone()).or_insert(id.clone());
        for alias in host["aliases"].as_array().into_iter().flatten() {
            let alias = alias.as_str().ok_or("invalid registry alias")?;
            known
                .entry(alias.to_ascii_lowercase())
                .or_insert(id.clone());
        }
    }
    Ok(())
}

/// The names of the registry file `path`; a computer without the file knows none.
pub fn known_names(path: &Path) -> Result<KnownNames, String> {
    let mut known = KnownNames::new();
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(known),
        Err(error) => return Err(format!("host registry unreadable: {error}")),
    };
    let registry = serde_json::from_slice(&bytes).map_err(|_| "invalid host registry")?;
    add_names(&registry, &mut known)?;
    Ok(known)
}

/// Every name records of the computer `id` may be stored under.
pub fn names_of(id: &str, known: &KnownNames) -> Vec<String> {
    let former = FORMER_HOST_NAMES.iter().map(|(former, _)| *former);
    let mut names: Vec<String> = former
        .chain(known.keys().map(String::as_str))
        .filter(|name| host_id(name, known) == id)
        .map(str::to_owned)
        .chain([id.to_owned()])
        .collect();
    names.sort();
    names.dedup();
    names
}

/// A stored record's map by computer, under the current names: every reader of what was
/// written by computer maps it through here. Where one computer has entries under more than
/// one name, `join` folds each other one into the entry under its current name.
pub fn by_current_name<V>(
    stored: impl IntoIterator<Item = (String, V)>,
    known: &KnownNames,
    join: impl Fn(&mut V, V),
) -> BTreeMap<String, V> {
    let mut rows: Vec<_> = stored.into_iter().collect();
    rows.sort_by_key(|(name, _)| host_id(name, known) != *name);
    let mut current = BTreeMap::new();
    for (name, value) in rows {
        match current.entry(host_id(&name, known)) {
            Entry::Vacant(entry) => {
                entry.insert(value);
            }
            Entry::Occupied(mut entry) => join(entry.get_mut(), value),
        }
    }
    current
}

/// Registry aliases, former names and short DNS names share one identity for policy and counting.
pub fn canonical_host(host: &str, p: &Policy) -> String {
    host_id(host, &p.host_aliases)
}

/// Whether two names mean the same computer.
pub fn same_host(a: &str, b: &str, p: &Policy) -> bool {
    pg_worker_core::hosts::names::same_host(a, b, &p.host_aliases)
}

#[cfg(test)]
mod tests;

/// A former name whose current spelling is a registry alias resolves to the registry ID.
#[cfg(test)]
#[test]
fn former_name_follows_the_registry_alias_of_its_target() {
    let (former, alias) = FORMER_HOST_NAMES[1];
    let known = KnownNames::from([
        (alias.into(), "fixture".into()),
        ("fixture".into(), "fixture".into()),
    ]);
    assert_eq!(host_id(former, &known), "fixture");
    assert_eq!(host_id(alias, &known), "fixture");
}
