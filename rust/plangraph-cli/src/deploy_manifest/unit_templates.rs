//! Resolve manifest-owned service templates and render their installation paths.
use super::Manifest;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(crate) struct InstallUnits {
    pub files: BTreeMap<String, PathBuf>,
    pub timers: BTreeSet<String>,
}

/// Select each configured unit and explicitly scheduled companion from the manifest.
pub(crate) fn select(manifest: &Manifest, names: &[String]) -> Result<InstallUnits, String> {
    let mut plan = InstallUnits::default();
    for name in names {
        let (unit, source) = manifest
            .unit
            .iter()
            .filter(|unit| unit.scope == super::Scope::User && unit.not_deployed.is_none())
            .find_map(|unit| source_name(unit, name).map(|source| (unit, source)))
            .ok_or_else(|| format!("{name}: no source in the deployment manifest"))?;
        plan.files
            .insert(name.clone(), PathBuf::from(unit.source_dir()).join(source));
        if unit.enable.is_some() {
            let timer = unit.installed_enable_unit()?;
            if timer.ends_with(".timer") {
                let source = source_name(unit, timer)
                    .ok_or_else(|| format!("{timer}: no source in the deployment manifest"))?;
                let timer = match (timer.split_once("@."), instance_name(name)) {
                    (Some((stem, suffix)), Some((_, instance, _))) => {
                        format!("{stem}@{instance}.{suffix}")
                    }
                    _ => timer.to_owned(),
                };
                plan.files
                    .insert(timer.clone(), PathBuf::from(unit.source_dir()).join(source));
                plan.timers.insert(timer);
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
