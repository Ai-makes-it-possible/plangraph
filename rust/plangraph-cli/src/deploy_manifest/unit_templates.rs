//! Resolve manifest-owned service templates and render their installation paths.
use super::Manifest;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(crate) struct InstallUnits {
    pub files: BTreeMap<String, PathBuf>,
    pub services_to_restart: Vec<String>,
    pub timers_to_enable: BTreeSet<String>,
}

/// Select configured units and companion files, honoring the manifest's activation policy.
pub(crate) fn select(manifest: &Manifest, names: &[String]) -> Result<InstallUnits, String> {
    let mut plan = InstallUnits::default();
    for name in names {
        let (unit, source) = manifest
            .unit
            .iter()
            .filter(|unit| unit.scope == super::Scope::User && unit.not_deployed.is_none())
            .find_map(|unit| source_name(unit, name).map(|source| (unit, source)))
            .ok_or_else(|| format!("{name}: no source in the deployment manifest"))?;
        let directory = PathBuf::from(unit.source_dir());
        plan.files.insert(name.clone(), directory.join(source));
        let timer = if name.ends_with(".timer") {
            name.clone()
        } else if let Some(stem) = name.strip_suffix(".service") {
            if unit.enable_on_install != Some(false) {
                plan.services_to_restart.push(name.clone());
            }
            let timer = format!("{stem}.timer");
            let Some(source) = source_name(unit, &timer) else {
                continue;
            };
            plan.files.insert(timer.clone(), directory.join(source));
            timer
        } else {
            continue;
        };
        if unit.enable_on_install == Some(true) {
            let enabled = unit.installed_enable_unit()?;
            if matches_name(enabled.strip_suffix(".in").unwrap_or(enabled), &timer) {
                plan.timers_to_enable.insert(timer);
            }
        }
    }
    Ok(plan)
}

/// Match verbatim units, systemd instances, and an installer's ordered file-to-render pairs.
fn source_name<'a>(unit: &'a super::UnitEntry, name: &str) -> Option<&'a str> {
    let mut files = unit.files.iter().map(String::as_str);
    if let Some(installer) = &unit.installer {
        return files
            .zip(&installer.renders)
            .find_map(|(source, render)| matches_name(render, name).then_some(source));
    }
    files.find(|source| matches_name(source.strip_suffix(".in").unwrap_or(source), name))
}

/// Recognize a concrete instance of the same systemd template.
fn matches_name(source: &str, name: &str) -> bool {
    source == name
        || source.split_once("@.").is_some_and(|(stem, suffix)| {
            instance_name(name).is_some_and(|(name_stem, _, name_suffix)| {
                (stem, suffix) == (name_stem, name_suffix)
            })
        })
}

/// Split a concrete unit instance without changing its systemd escaping.
fn instance_name(name: &str) -> Option<(&str, &str, &str)> {
    let (stem, rest) = name.split_once('@')?;
    let (instance, suffix) = rest.rsplit_once('.')?;
    (!instance.is_empty()).then_some((stem, instance, suffix))
}

/// Encode a path used by both systemd's scalar directives and unquoted argv words.
pub(crate) fn unit_path(path: &Path) -> Result<String, String> {
    let path = path
        .to_str()
        .filter(|text| {
            !text.chars().any(|ch| {
                ch.is_whitespace() || ch.is_control() || matches!(ch, '"' | '\'' | '\\' | '$')
            })
        })
        .ok_or("path cannot be represented in a systemd unit")?;
    Ok(path.replace('%', "%%"))
}

/// Render the existing service placeholders for the selected checkout and interpreter.
pub(crate) fn render(text: &str, root: &Path, python: &Path) -> Result<String, String> {
    let root = unit_path(root)?;
    let python = unit_path(python)?;
    Ok(text
        .replace("%h/code/plangraph", &root)
        .replace("@ROOT@", &root)
        .replace("@PYTHON@", &python))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deploy_manifest::Scope;

    /// Every manifest timer is installed for its service instance and enabled only by opt-in.
    #[test]
    fn manifest_timer_families_follow_the_selected_service() {
        let manifest = Manifest::parse(include_str!("../../../../deploy/manifest.toml")).unwrap();
        let mut timer_families = 0;
        for unit in &manifest.unit {
            for (index, source) in unit.files.iter().enumerate() {
                let installed = match &unit.installer {
                    Some(installer) => &installer.renders[index],
                    None => source.strip_suffix(".in").unwrap_or(source),
                };
                let Some(stem) = installed.strip_suffix(".timer") else {
                    continue;
                };
                timer_families += 1;
                let stem = stem.strip_suffix('@').map_or_else(
                    || stem.to_owned(),
                    |stem| format!("{stem}@fixture.instance"),
                );
                let service = format!("{stem}.service");
                let timer = format!("{stem}.timer");
                let selection = select(&manifest, std::slice::from_ref(&service));
                if unit.scope == Scope::System || unit.not_deployed.is_some() {
                    assert!(selection.is_err(), "{}: {timer}", unit.name);
                } else {
                    let plan = selection.unwrap();
                    let expected = PathBuf::from(unit.source_dir()).join(source);
                    assert_eq!(plan.files.get(&timer), Some(&expected), "{}", unit.name);
                    let explicit = select(&manifest, std::slice::from_ref(&timer)).unwrap();
                    assert_eq!(explicit.files, BTreeMap::from([(timer.clone(), expected)]));
                    let scheduled = unit.enable_on_install == Some(true)
                        && unit
                            .installed_enable_unit()
                            .unwrap()
                            .trim_end_matches(".in")
                            == installed;
                    let expected_timers: BTreeSet<_> =
                        scheduled.then_some(timer).into_iter().collect();
                    assert_eq!(plan.timers_to_enable, expected_timers, "{}", unit.name);
                    assert_eq!(explicit.timers_to_enable, expected_timers, "{}", unit.name);
                    let expected_restarts: Vec<_> = (unit.enable_on_install != Some(false))
                        .then_some(service)
                        .into_iter()
                        .collect();
                    assert_eq!(plan.services_to_restart, expected_restarts, "{}", unit.name);
                    assert!(explicit.services_to_restart.is_empty(), "{}", unit.name);
                }
            }
        }
        assert!(timer_families > 0);
    }

    /// The Rust installer refuses a checkout root that would split systemd arguments.
    #[test]
    fn watchdog_template_refuses_whitespace_in_checkout_root() {
        let template = include_str!("../../../../deploy/watchdog/watchdog.service");
        let interpreter = Path::new("/fixture/bin/interpreter");
        let rendered = render(template, Path::new("/fixture/checkout"), interpreter).unwrap();
        assert!(rendered
            .lines()
            .any(|line| line == "WorkingDirectory=/fixture/checkout"));
        let error = render(template, Path::new("/fixture/with space"), interpreter).unwrap_err();
        assert_eq!(error, "path cannot be represented in a systemd unit");
    }
}
