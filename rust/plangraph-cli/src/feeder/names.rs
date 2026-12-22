//! Host names in the feeder and in oversight. A host has one identity, its registry id. A table
//! is asked with a name exactly as written and, only when that finds nothing, once more without
//! one trailing dot; keys match whatever their letter case.
use super::Policy;
use pg_worker_core::{fleet_series::valid_host, host_profile::HostProfile};
use std::{collections::BTreeMap, io::ErrorKind, path::Path};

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

/// The id the registry resolves a name to.
fn registry_id<'a>(name: &str, p: &'a Policy) -> Option<&'a str> {
    listed(&p.registry_names, name).map(String::as_str)
}

/// What a row or a record calls a host: its registry id, else the name as given.
pub fn canonical_host(host: &str, p: &Policy) -> String {
    registry_id(host, p).unwrap_or(host).into()
}

/// Rule 1: two names are one host when the registry resolves both to one id. A policy alias
/// takes no part. A name written twice the same is that name.
pub fn same_host(a: &str, b: &str, p: &Policy) -> bool {
    !a.is_empty() && (a == b || registry_id(a, p).is_some_and(|id| registry_id(b, p) == Some(id)))
}

/// Rule 2: the writer cap of a host is the policy row under its configured name, else, for a
/// host the registry knows, the row a policy alias of that name or of its id points at, else
/// its id's row. This is the only use of a policy alias.
pub fn writer_limit(host: &str, p: &Policy) -> Option<usize> {
    let row = |name: &str| listed(&p.max_writers, name).copied();
    row(host).or_else(|| {
        let id = registry_id(host, p)?;
        let aliased = |name: &str| listed(&p.host_aliases, name).and_then(|target| row(target));
        aliased(host).or_else(|| aliased(id)).or_else(|| row(id))
    })
}

/// Rule 3: a host's profile is opened by its registry id, never by a policy name. No file means
/// the host is not enrolled; a file that is there must be readable, valid and name this host.
pub(super) fn host_profile(
    repo: &Path,
    host: &str,
    p: &Policy,
) -> Result<Option<HostProfile>, String> {
    let file = |name: &str| {
        repo.join("configuration/hosts")
            .join(format!("{name}.toml"))
    };
    // A registry id is used as it is; a name the registry lacks may carry a root dot.
    let name = match (registry_id(host, p), host.strip_suffix('.')) {
        (Some(id), _) => id,
        (None, Some(bare)) if !file(host).exists() => bare,
        _ => host,
    };
    if !valid_host(name) {
        return Err("invalid capacity profile host".into());
    }
    match std::fs::read_to_string(file(name)) {
        Ok(data) => {
            let profile = HostProfile::parse(&data)?;
            if profile.host != name {
                return Err("capacity profile host mismatch".into());
            }
            Ok(Some(profile))
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("capacity profile unreadable: {}", error.kind())),
    }
}
