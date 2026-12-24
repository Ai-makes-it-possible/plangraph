//! The manifest units a host is expected to run, with their installed template instances.
use super::manager::{installed_units, scope_label};
use super::{Context, Unit, MANIFEST};
use crate::deploy_manifest::{self, Manifest, Scope};
use crate::oversight::probe::Probe;
use std::collections::BTreeMap;

/// Resolve the manifest units of the wanted kinds and installed template instances.
pub(super) fn monitored(
    ctx: &Context<'_>,
    kinds: &[&str],
) -> Result<(Vec<Unit>, Vec<String>), String> {
    let manifest = Manifest::parse(MANIFEST)?;
    let periods = ctx.config.timer_periods();
    let mut units = Vec::new();
    let families: Vec<_> = manifest
        .unit
        .iter()
        .filter(|family| {
            family.not_deployed.is_none() && deploy_manifest::on_roles(&family.hosts, ctx.roles)
        })
        .map(|family| {
            let names = family
                .installer
                .as_ref()
                .map_or(&family.files, |installer| &installer.renders);
            let wanted = names
                .iter()
                .filter(|name| kinds.iter().any(|kind| name.ends_with(kind)));
            (family, wanted.collect::<Vec<_>>())
        })
        .collect();
    let templated = families
        .iter()
        .filter(|(_, names)| names.iter().any(|name| name.contains("@.")))
        .map(|(family, _)| family.scope);
    let instances = template_inventories(ctx.probe, templated);
    for (family, names) in families {
        for name in names {
            let period = periods.get(name.as_str()).copied();
            let names = if name.contains("@.") {
                let Some(Ok(installed)) = instances.get(scope_label(family.scope)) else {
                    continue;
                };
                let (prefix, suffix) = name.split_once("@.").expect("checked template name");
                installed
                    .iter()
                    .filter(|unit| {
                        unit.starts_with(&format!("{prefix}@"))
                            && unit.ends_with(&format!(".{suffix}"))
                            && unit.as_str() != name
                    })
                    .cloned()
                    .collect()
            } else {
                vec![name.clone()]
            };
            for installed in names {
                units.push(Unit {
                    expected: family
                        .installed_enable_unit()
                        .is_ok_and(|enable| enable == name)
                        || (name.contains("@.") && name.ends_with(".timer")),
                    name: installed,
                    scope: family.scope,
                    period,
                });
            }
        }
    }
    let problems = instances
        .into_iter()
        .filter_map(|(scope, sample)| {
            sample
                .err()
                .map(|error| format!("{scope} template inventory: {error}"))
        })
        .collect();
    Ok((units, problems))
}

/// List the units of each templated manager, one manager beside the other.
fn template_inventories(
    probe: &dyn Probe,
    scopes: impl Iterator<Item = Scope>,
) -> BTreeMap<&'static str, Result<Vec<String>, String>> {
    let wanted: BTreeMap<_, _> = scopes.map(|scope| (scope_label(scope), scope)).collect();
    std::thread::scope(|threads| {
        let reads: Vec<_> = wanted
            .into_iter()
            .map(|(label, scope)| (label, threads.spawn(move || installed_units(probe, scope))))
            .collect();
        reads
            .into_iter()
            .map(|(label, read)| {
                let panicked = |_| Err("inventory read panicked".into());
                (label, read.join().unwrap_or_else(panicked))
            })
            .collect()
    })
}
