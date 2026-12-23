//! Bind the Keeper rules that live in Rust to the daemon's Store.
use super::{MethodDef, Object, Python, Raw, Result};

mod incident;
mod premise;
pub(super) mod question;

#[cfg(test)]
mod fixture;
#[cfg(test)]
mod incident_tests;
#[cfg(test)]
mod premise_tests;
#[cfg(test)]
mod question_tests;

impl Python {
    /// Bind every rule on the Store class. It needs no Store, so the daemon can do it
    /// before its HTTP thread takes the first request.
    pub(in super::super) fn bind_store_rules(&self) -> Result<()> {
        let class = self.module("plangraph.keeper.store")?.attr("Store")?;
        let bare = class.attr("__new__")?.call(&[&class], &[])?;
        self.bind_spec_prerequisites(&bare)?;
        self.bind_keeper_rules(&bare)
    }

    /// Install the rules that wrap module functions. The create and edit checks run inside
    /// the Store hooks of the spec prerequisites, which are bound before.
    pub(in super::super) fn bind_keeper_rules(&self, store: &Object<'_>) -> Result<()> {
        let hooks = incident::HOOKS.into_iter().chain(premise::HOOKS);
        let expected = incident::HOOKS.len() + premise::HOOKS.len();
        self.bind_store_methods(store, hooks, expected)?;
        question::bind(self)
    }
}
