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
                plan.files.insert(
                    timer.to_owned(),
                    PathBuf::from(unit.source_dir()).join(source),
                );
                plan.timers.insert(timer.to_owned());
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
            name.strip_prefix(stem)
                .and_then(|rest| rest.strip_prefix('@'))
                .and_then(|rest| rest.rsplit_once('.'))
                .is_some_and(|(instance, unit_suffix)| {
                    !instance.is_empty() && unit_suffix == suffix
                })
        })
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
