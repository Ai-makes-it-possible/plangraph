//! Identify hosts in durable records that may predate their current registry names.
use super::HostRegistry;
use std::collections::BTreeMap;

/// Former names a computer may still call itself by, each with the registry id it is now.
pub const FORMER_HOST_NAMES: [(&str, &str); 4] = [
    ("coding", "coding-vm"),
    ("dell", "dell-build"),
    ("workstation", "ws-build"),
    ("ws", "ws-build"),
];

/// The names a host registry knows, each with the id it names; an id names itself.
pub type KnownNames = BTreeMap<String, String>;

/// Index each ID and alias in the validated registry for durable record matching.
pub fn registry_names(registry: &HostRegistry) -> KnownNames {
    registry
        .hosts
        .iter()
        .flat_map(|host| {
            std::iter::once(&host.id)
                .chain(&host.aliases)
                .map(|name| (name.to_ascii_lowercase(), host.id.to_ascii_lowercase()))
        })
        .collect()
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

/// Whether two stored names identify the same computer.
pub fn same_host(a: &str, b: &str, known: &KnownNames) -> bool {
    let a = host_id(a, known);
    let b = host_id(b, known);
    !a.is_empty()
        && !b.is_empty()
        && (a == b
            || ((!a.contains('.') || !b.contains('.'))
                && a.split('.').next() == b.split('.').next()))
}
