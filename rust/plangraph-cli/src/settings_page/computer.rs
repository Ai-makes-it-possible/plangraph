//! This computer as admission knows it: its name and the checkout of its host profile.
use super::{list::Source, Inputs};
use pg_worker_core::{
    host_profile::HostProfile,
    hosts::{host_row, trusted_checkout, HostRegistry},
};
use serde_json::Value;
use std::{
    borrow::Cow,
    collections::BTreeMap,
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
};

pub(super) struct Computer {
    /// Its registry id, else the name it is given.
    id: Option<String>,
    checkout: Option<PathBuf>,
    pub(super) admission: Option<HostRegistry>,
}

impl Computer {
    /// Read the registry admission reads; a missing or broken one names nothing.
    pub fn read(env: &BTreeMap<String, String>) -> Self {
        let get = |name: &str| env.get(name).filter(|value| !value.is_empty());
        let home = get("HOME").map(Path::new);
        let text = home
            .map(|home| {
                let xdg = get("XDG_CONFIG_HOME").map(OsStr::new);
                pg_worker_core::host_projection::config_dir_with_xdg(home, xdg).join("hosts.json")
            })
            .and_then(|path| fs::read_to_string(path).ok())
            .unwrap_or_default();
        let registry: Value = serde_json::from_str(&text).unwrap_or_default();
        let admission = HostRegistry::from_json_str(&text).ok();
        let name = get("PLANGRAPH_HOST_NAME")
            .map(String::as_str)
            .or_else(|| registry["self"].as_str());
        let id = name.map(|name| {
            host_row(&registry, name)
                .and_then(|row| row["id"].as_str())
                .unwrap_or(name)
                .to_owned()
        });
        let checkout = home.and_then(|home| trusted_checkout(&registry, home));
        Self {
            id,
            checkout,
            admission,
        }
    }

    /// The name a value read here is given.
    pub fn shown(&self) -> &str {
        self.id.as_deref().unwrap_or("the publishing computer")
    }

    /// This computer's profile: in the trusted checkout, else in the tree that is published.
    pub fn profile(&self, tree: &Path) -> Option<PathBuf> {
        let id = self.id.as_deref()?;
        let checkout = self.checkout.as_deref().unwrap_or(tree);
        pg_worker_core::fleet_series::valid_host(id).then(|| HostProfile::path_in(checkout, id))
    }

    /// A profile source under the name of the file that is read, for this computer.
    pub fn resolve<'a>(&self, source: &'a Source, inputs: &Inputs) -> Cow<'a, Source> {
        if !source.profile {
            return Cow::Borrowed(source);
        }
        let mut resolved = source.clone();
        match (&self.id, self.profile(inputs.tree)) {
            (Some(id), Some(_)) => {
                let shown = super::public(inputs.words, id);
                resolved.shown_as = Some(format!("configuration/hosts/{shown}.toml"));
                resolved.hosts = shown;
            }
            _ => resolved.shown_as = Some("host profile".into()),
        }
        Cow::Owned(resolved)
    }
}
