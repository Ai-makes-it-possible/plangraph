//! This computer as admission knows it: its name and the checkout of its host profile.
use super::{list::Source, Inputs};
use pg_worker_core::{
    host_profile::HostProfile,
    hosts::{host_row, trusted_checkout, HostRegistry},
    settings_receipt::REGISTRY,
};
use serde_json::Value;
use std::{
    borrow::Cow,
    collections::BTreeMap,
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
};

struct RegistryFile {
    path: PathBuf,
    text: Result<String, io::ErrorKind>,
}

pub(super) struct Computer {
    /// Its registry id, else the name it is given.
    id: Option<String>,
    checkout: Option<PathBuf>,
    registry_file: Option<RegistryFile>,
    pub(super) admission: Option<HostRegistry>,
}

impl Computer {
    /// Read the registry admission reads; a missing or broken one names nothing.
    pub fn read(env: &BTreeMap<String, String>) -> Self {
        let get = |name: &str| env.get(name).filter(|value| !value.is_empty());
        let home = get("HOME").map(Path::new);
        let registry_file = home.map(|home| {
            let xdg = get("XDG_CONFIG_HOME").map(OsStr::new);
            let path =
                pg_worker_core::host_projection::config_dir_with_xdg(home, xdg).join(REGISTRY);
            let text = fs::read_to_string(&path).map_err(|error| error.kind());
            RegistryFile { path, text }
        });
        let text = registry_file
            .as_ref()
            .and_then(|file| file.text.as_deref().ok())
            .unwrap_or_default();
        let registry: Value = serde_json::from_str(text).unwrap_or_default();
        let admission = HostRegistry::from_json_str(text).ok();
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
            registry_file,
            admission,
        }
    }

    /// The name a value read here is given.
    pub fn shown(&self) -> &str {
        self.id.as_deref().unwrap_or("the publishing computer")
    }

    /// Use the captured admission snapshot when the catalogue displays that file.
    pub(super) fn read_text(&self, path: &Path) -> Result<Cow<'_, str>, io::ErrorKind> {
        if let Some(file) = self.registry_file.as_ref().filter(|file| file.path == path) {
            return file
                .text
                .as_deref()
                .map(Cow::Borrowed)
                .map_err(|kind| *kind);
        }
        fs::read_to_string(path)
            .map(Cow::Owned)
            .map_err(|error| error.kind())
    }

    /// A registry can support comparison only with the bytes that passed admission validation.
    pub(super) fn admitted_text(&self, text: &str) -> bool {
        self.admission.is_some()
            && self
                .registry_file
                .as_ref()
                .and_then(|file| file.text.as_deref().ok())
                == Some(text)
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
