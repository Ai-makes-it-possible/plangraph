//! The one name of each computer: its id in the host registry.
use super::Policy;
use std::collections::{btree_map::Entry, BTreeMap};

/// Former names a computer may still call itself by, each with the registry id it is now.
pub const FORMER_HOST_NAMES: [(&str, &str); 4] = [
    ("coding", "coding-vm"),
    ("dell", "dell-build"),
    ("workstation", "ws-build"),
    ("ws", "ws-build"),
];

/// The registry id behind a former name, or behind the first DNS label of one; any other
/// name stays as it is. Readers of feeder records use this on every host they read.
pub fn host_id(name: &str) -> String {
    let name = name.trim_end_matches('.').to_ascii_lowercase();
    let label = name.split('.').next().unwrap_or_default();
    FORMER_HOST_NAMES
        .iter()
        .find(|(former, _)| *former == label)
        .map_or(name, |(_, id)| (*id).to_owned())
}

/// A stored record's map by computer, under the current names: every reader of what was
/// written by computer maps it through here. Where one computer has entries under more than
/// one name, `join` folds each other one into the entry under its current name.
pub fn by_current_name<V>(
    stored: impl IntoIterator<Item = (String, V)>,
    join: impl Fn(&mut V, V),
) -> BTreeMap<String, V> {
    let mut rows: Vec<_> = stored.into_iter().collect();
    rows.sort_by_key(|(name, _)| host_id(name) != *name);
    let mut current = BTreeMap::new();
    for (name, value) in rows {
        match current.entry(host_id(&name)) {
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
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let alias = p
        .host_aliases
        .iter()
        .find(|(alias, _)| alias.eq_ignore_ascii_case(&host));
    host_id(alias.map_or(host.as_str(), |(_, id)| id))
}

/// Whether two names mean the same computer.
pub fn same_host(a: &str, b: &str, p: &Policy) -> bool {
    let a = canonical_host(a, p);
    let b = canonical_host(b, p);
    !a.is_empty() && !b.is_empty() && (a == b || a.split('.').next() == b.split('.').next())
}

#[cfg(test)]
mod tests;
