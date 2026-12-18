//! Command-line options for the committed, read-only Keeper preview.
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

pub(super) const USAGE: &str = "usage: plangraph keeper-policy merge-refresh --dry-run --project PROJECT [--store KEEPER_CONFIG] [--python KEEPER_PYTHON] [--full | --since [REPOSITORY=]COMMIT [--retry-key KEY]]";
pub(super) struct Options {
    pub(super) project: String,
    pub(super) store: PathBuf,
    pub(super) python: Option<PathBuf>,
    pub(super) cursors: BTreeMap<String, String>,
    pub(super) retry_keys: BTreeSet<String>,
    pub(super) full: bool,
}

impl Options {
    /// Accept only the dry mode and a local Keeper config descriptor.
    pub(super) fn parse(args: &[String]) -> Option<Self> {
        let mut dry = false;
        let mut project = None;
        let mut store = None;
        let mut python = None;
        let mut since = Vec::new();
        let mut retry_keys = BTreeSet::new();
        let mut full = false;
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--dry-run" if !dry => dry = true,
                "--full" if !full => full = true,
                "--project" if project.is_none() => {
                    project = Some(args.next()?.clone());
                }
                "--store" if store.is_none() => store = Some(PathBuf::from(args.next()?)),
                "--python" if python.is_none() => python = Some(PathBuf::from(args.next()?)),
                "--since" => since.push(args.next()?.clone()),
                "--retry-key" => {
                    retry_keys.insert(args.next()?.clone());
                }
                _ => return None,
            }
        }
        let project = project.filter(|name| !name.is_empty() && !name.starts_with('-'))?;
        let mut cursors = BTreeMap::new();
        for entry in &since {
            let (repository, cursor) = entry.split_once('=').unwrap_or((&project, entry));
            if repository.is_empty()
                || gix::ObjectId::from_hex(cursor.as_bytes()).is_err()
                || cursors
                    .insert(repository.to_owned(), cursor.to_owned())
                    .is_some()
            {
                return None;
            }
        }
        if (cursors.is_empty() && !retry_keys.is_empty()) || (full && !cursors.is_empty()) {
            return None;
        }
        let store = store.or_else(|| {
            std::env::var_os("HOME")
                .map(|home| PathBuf::from(home).join(".local/share/plangraph/keeper.json"))
        })?;
        dry.then_some(Self {
            project,
            store,
            python,
            cursors,
            retry_keys,
            full,
        })
    }
}
