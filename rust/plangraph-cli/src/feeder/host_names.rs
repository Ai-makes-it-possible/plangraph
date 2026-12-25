//! The one name of each computer: its id in the host registry.
use super::Policy;
use serde_json::Value;
use std::{
    collections::{btree_map::Entry, BTreeMap},
    fs, io,
    path::Path,
};

/// Former names a computer may still call itself by, each with the registry id it is now.
pub const FORMER_HOST_NAMES: [(&str, &str); 4] = [
    ("coding", "coding-vm"),
    ("dell", "dell-build"),
    ("workstation", "ws-build"),
    ("ws", "ws-build"),
];

/// The names a host registry knows, each with the id it names; an id names itself.
pub type KnownNames = BTreeMap<String, String>;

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

/// The one identity behind a name. A name the registry knows, or whose first DNS label it
/// knows, is the registry's id. Resolve a former name's target through the same registry.
/// An id that is itself a former name gives the present name, unless the registry names
/// another computer by the present name.
pub fn host_id(name: &str, known: &KnownNames) -> String {
    let name = name.trim_end_matches('.').to_ascii_lowercase();
    let label = name.split('.').next().unwrap_or_default();
    let listed = |wanted: &str| {
        known
            .iter()
            .find(|(known, _)| known.eq_ignore_ascii_case(wanted))
            .map(|(_, id)| id.to_ascii_lowercase())
    };
    let former = |name: &str| {
        let label = name.split('.').next().unwrap_or_default();
        FORMER_HOST_NAMES
            .iter()
            .find(|(former, _)| *former == label)
            .map_or_else(|| name.to_owned(), |(_, id)| (*id).to_owned())
    };
    let present = |id: String| {
        let target = former(&id);
        match listed(&target) {
            Some(other) if other != id => id,
            _ => target,
        }
    };
    match listed(&name).or_else(|| listed(label)) {
        Some(id) if listed(&id).is_some() => present(id),
        Some(id) => former(&id),
        None => {
            let target = former(&name);
            listed(&target).unwrap_or(target)
        }
    }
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
    let a = canonical_host(a, p);
    let b = canonical_host(b, p);
    !a.is_empty()
        && !b.is_empty()
        && (a == b
            || ((!a.contains('.') || !b.contains('.'))
                && a.split('.').next() == b.split('.').next()))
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
