use super::{is_template, Installer, Manifest, Scope, UnitEntry};

impl Manifest {
    /// Locate the row and file for a shipped user unit or one of its instances.
    pub(crate) fn unit_source(
        &self,
        unit: &str,
    ) -> Result<Option<(usize, &UnitEntry, &str)>, String> {
        let template = unit.split_once('@').and_then(|(stem, instance)| {
            let (_, suffix) = instance.rsplit_once('.')?;
            Some(format!("{stem}@.{suffix}"))
        });
        let mut rows = self.unit.iter().enumerate().filter_map(|(index, entry)| {
            entry
                .files
                .iter()
                .find(|file| {
                    let name = file.trim_end_matches(".in");
                    name == unit || template.as_deref() == Some(name)
                })
                .map(|file| (index, entry, file.as_str()))
        });
        let row = rows.next();
        if rows.next().is_some() {
            return Err(format!("multiple manifest rows supply {unit}"));
        }
        Ok(row)
    }
}

/// Attribution resolves an instance through its template and the same deployed source path.
#[test]
fn deploy_manifest_unit_source_maps_a_failed_instance_to_its_template() {
    let manifest = Manifest::parse(
        r#"
[[unit]]
name = "fixture"
files = ["fixture@.service"]
dir = "."
hosts = ["keeper"]
first_run = "fixture runs"
"#,
    )
    .unwrap();
    let (_, entry, file) = manifest
        .unit_source("fixture@profile:active.service")
        .unwrap()
        .unwrap();
    assert_eq!(
        format!("{}/{file}", entry.source_dir()),
        "deploy/fixture@.service"
    );
    assert!(manifest.unit_source("fixture.service").unwrap().is_none());
}

/// How a manifest unit family can be activated, independently of its host roles.
pub(crate) enum Activation<'a> {
    Direct(&'a str),
    Template(&'a str),
    NotDeployed(&'a str),
    System,
    Rendered(&'a Installer),
    NoEnableUnit,
}

impl UnitEntry {
    /// Apply the manifest's provisioning exclusions before selecting the activation unit.
    pub(crate) fn activation(&self) -> Activation<'_> {
        if let Some(reason) = self.not_deployed.as_deref() {
            return Activation::NotDeployed(reason);
        }
        if self.scope == Scope::System {
            return Activation::System;
        }
        if let Some(installer) = &self.installer {
            return Activation::Rendered(installer);
        }
        let Ok(target) = self.installed_enable_unit() else {
            return Activation::NoEnableUnit;
        };
        let needs_instance = |name: &str| is_template(name) || name.ends_with(".in");
        if needs_instance(target)
            || self
                .installed_service_unit()
                .as_deref()
                .is_some_and(needs_instance)
        {
            Activation::Template(target)
        } else {
            Activation::Direct(target)
        }
    }
}
