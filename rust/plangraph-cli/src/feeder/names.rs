//! The one rule for host names in the feeder and in oversight: a table is asked with the name
//! exactly as written and, only when that finds nothing, once more without one trailing dot.
//! Keys match whatever their letter case. A resolved id is carried and compared as it is.
use super::Policy;
use std::collections::BTreeMap;

/// What `table` holds for a host name.
pub(super) fn listed<'a, V>(table: &'a BTreeMap<String, V>, name: &str) -> Option<&'a V> {
    let ask = |name: &str| {
        table.get(name).or_else(|| {
            let mut entries = table.iter();
            entries.find_map(|(key, value)| key.eq_ignore_ascii_case(name).then_some(value))
        })
    };
    ask(name).or_else(|| ask(name.strip_suffix('.')?))
}

/// The name policy knows a host by: an alias on the name as configured, then on its registry id,
/// else that id, else the name as configured.
pub fn canonical_host(host: &str, p: &Policy) -> String {
    let id = listed(&p.registry_names, host);
    listed(&p.host_aliases, host)
        .or_else(|| listed(&p.host_aliases, id?))
        .or(id)
        .map_or(host, String::as_str)
        .into()
}

/// Whether two names are one host: one registry id, or one name policy knows both by.
pub fn same_host(a: &str, b: &str, p: &Policy) -> bool {
    let id = listed(&p.registry_names, a);
    !a.is_empty()
        && (id.is_some() && id == listed(&p.registry_names, b)
            || canonical_host(a, p) == canonical_host(b, p))
}

/// The writer cap the policy lists for `host`: under the name as configured, then under the name
/// policy knows it by. `None` for a host the policy does not list.
pub fn writer_limit(host: &str, p: &Policy) -> Option<usize> {
    listed(&p.max_writers, host)
        .or_else(|| listed(&p.max_writers, &canonical_host(host, p)))
        .copied()
}
