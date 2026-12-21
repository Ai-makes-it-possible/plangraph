use super::{is_template, Installer, Scope, UnitEntry};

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
