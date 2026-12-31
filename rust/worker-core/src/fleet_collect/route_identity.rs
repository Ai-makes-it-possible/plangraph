//! Compare readiness controller routes with the collector's registered identity.
use crate::hosts::{
    names::{registry_names, same_host},
    HostEntry, HostRegistry,
};
use std::net::IpAddr;

/// What the registered names alone say about a controller route.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Route {
    /// The route names the collector itself.
    Own,
    /// Only a shared short label links the route to the collector: names cannot decide.
    Ambiguous,
    /// The names show a different endpoint.
    Distinct,
}

/// Identify local routes before constructing the controller command.
pub(super) fn is_self_route(registry: &HostRegistry, host: &HostEntry, route: &str) -> bool {
    classify(registry, host, route) == Route::Own
}

/// Name-based verdict on a controller route; `Ambiguous` needs a machine identity proof.
pub(super) fn classify(registry: &HostRegistry, host: &HostEntry, route: &str) -> Route {
    let local = registry.self_host();
    let (login, endpoint) = ssh_parts(route);
    let local_route = local.ssh_target.as_deref().map(ssh_parts);
    let local_target = local_route.map(|(_, endpoint)| endpoint);
    let label = endpoint.split('.').next().unwrap_or_default();
    let address = canonical_ip(endpoint);
    let unsafe_address = match address {
        Some(ip) => ip.is_loopback() || ip.is_unspecified(),
        None => numeric_ipv4_name(endpoint),
    };
    let localhost_suffix = endpoint
        .trim_end_matches('.')
        .rsplit_once('.')
        .is_some_and(|(_, label)| label.eq_ignore_ascii_case("localhost"));
    if label.eq_ignore_ascii_case("localhost") || localhost_suffix || unsafe_address {
        return Route::Own;
    }

    let local_names = std::iter::once(local.id.as_str())
        .chain(local.aliases.iter().map(String::as_str))
        .chain(local_target);
    let exact_local = local_names.clone().any(|name| {
        endpoint
            .trim_end_matches('.')
            .eq_ignore_ascii_case(name.trim_end_matches('.'))
            || address.is_some_and(|ip| canonical_ip(name) == Some(ip))
    });
    let shares_qualified_label = local_names
        .filter_map(qualified_label)
        .any(|local_label| local_label.eq_ignore_ascii_case(label));
    let mut label_only = false;
    let same_endpoint = exact_local
        || if shares_qualified_label {
            qualified_label(endpoint).is_none()
        } else {
            let names = registry_names(registry);
            let same = same_host(endpoint, &local.id, &names)
                || local_target.is_some_and(|target| same_host(endpoint, target, &names));
            label_only = same && qualified_label(endpoint).is_some();
            same
        };

    let different_account = local_route
        .and_then(|(login, _)| login)
        .zip(login)
        .is_some_and(|(a, b)| !a.eq_ignore_ascii_case(b));
    let different_guest = matches!((&local.wsl_distro, &host.wsl_distro), (Some(a), Some(b))
            if !a.eq_ignore_ascii_case(b) || different_account);
    match (same_endpoint && !different_guest, label_only) {
        (false, _) => Route::Distinct,
        (true, true) => Route::Ambiguous,
        (true, false) => Route::Own,
    }
}

/// Split out the explicit SSH account and retain the endpoint spelling.
fn ssh_parts(route: &str) -> (Option<&str>, &str) {
    match route.split_once('@') {
        Some((login, endpoint)) => (Some(login), endpoint),
        None => (None, route),
    }
}

/// Compare numeric endpoints by address, including IPv4-mapped IPv6 spellings.
fn canonical_ip(endpoint: &str) -> Option<IpAddr> {
    endpoint
        .trim_end_matches('.')
        .trim_matches(['[', ']'])
        .parse::<IpAddr>()
        .ok()
        .map(|ip| ip.to_canonical())
}

/// Use a first label as qualification evidence only for a complete DNS name.
fn qualified_label(endpoint: &str) -> Option<&str> {
    let endpoint = endpoint.strip_suffix('.').unwrap_or(endpoint);
    let (label, _) = endpoint.split_once('.')?;
    (endpoint.len() <= 253
        && !numeric_ipv4_name(endpoint)
        && endpoint.split('.').all(|part| {
            !part.is_empty()
                && part.len() <= 63
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        }))
    .then_some(label)
}

/// Recognize numeric names that a resolver could treat as legacy IPv4 spellings.
fn numeric_ipv4_name(endpoint: &str) -> bool {
    endpoint.trim_end_matches('.').split('.').all(|part| {
        !part.is_empty()
            && (part.bytes().all(|byte| byte.is_ascii_digit())
                || part
                    .strip_prefix("0x")
                    .or_else(|| part.strip_prefix("0X"))
                    .is_some_and(|hex| {
                        !hex.is_empty() && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
                    }))
    })
}
