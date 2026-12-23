//! Command-line options for the committed, read-only Keeper preview.
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

pub(super) const USAGE: &str = "usage: plangraph keeper-policy merge-refresh --dry-run --project PROJECT [--store KEEPER_CONFIG] [--python KEEPER_PYTHON] [--full | [--since [REPOSITORY=]COMMIT] [--cursor-state FILE] [--retry-key KEY]]";
pub(super) struct Options {
    pub(super) project: String,
    pub(super) store: PathBuf,
    pub(super) python: Option<PathBuf>,
    pub(super) cursors: BTreeMap<String, String>,
    pub(super) retry_keys: BTreeSet<String>,
    pub(super) full: bool,
    pub(super) cursor_state: Option<PathBuf>,
    pub(super) bootstrap: bool,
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
        let mut cursor_state = None;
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
                "--cursor-state" if cursor_state.is_none() => {
                    cursor_state = Some(PathBuf::from(args.next()?));
                }
                "--retry-key" => {
                    let key = args.next()?;
                    crate::keeper_policy::refresh_observations::item_id(key)?;
                    retry_keys.insert(key.clone());
                }
                _ => return None,
            }
        }
        let project = project.filter(|name| !name.is_empty() && !name.starts_with('-'))?;
        let mut cursors = BTreeMap::new();
        for entry in &since {
            let (repository, cursor) = entry.split_once('=').unwrap_or((&project, entry));
            let cursor = gix::ObjectId::from_hex(cursor.as_bytes()).ok()?;
            if repository.is_empty()
                || cursors
                    .insert(repository.to_owned(), cursor.to_string())
                    .is_some()
            {
                return None;
            }
        }
        if (cursors.is_empty() && cursor_state.is_none() && !retry_keys.is_empty())
            || (full && (!cursors.is_empty() || cursor_state.is_some()))
        {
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
            cursor_state,
            bootstrap: false,
        })
    }

    /// Continue from the durable cursors; a first pass without a seed or a recorded
    /// cursor bootstraps from Keeper evidence instead of refusing.
    pub(super) fn seed(
        &mut self,
        since: BTreeMap<String, String>,
        ledger: &super::Ledger,
    ) -> super::Result<()> {
        self.cursors = since;
        self.bootstrap = !self.full && self.cursors.is_empty();
        if !self.full && (!self.bootstrap || !ledger.repositories().is_empty()) {
            self.resume_cursor(ledger)?;
        }
        Ok(())
    }

    /// Keep the recorded base for an existing repository, even when a caller supplies a seed.
    pub(super) fn resume_cursor(&mut self, ledger: &super::Ledger) -> super::Result<()> {
        for (project, cursor) in ledger.repositories() {
            if self
                .cursors
                .get(project)
                .is_some_and(|supplied| supplied != &cursor.tip)
            {
                return Err(format!(
                    "--since differs from the durable cursor for {project}"
                ));
            }
            self.cursors.insert(project.clone(), cursor.tip.clone());
        }
        if self.cursors.is_empty() {
            return Err(
                "--cursor-state requires an explicit --since seed on its first pass".into(),
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The scheduled unit's first pass has no cursor state file and no `--since`.
    #[test]
    fn a_first_pass_without_cursor_state_bootstraps() {
        let root = tempfile::tempdir().unwrap();
        let ledger = super::super::Ledger::read(&root.path().join("cursors.json")).unwrap();
        let args = ["--dry-run", "--project", "p", "--store", "keeper.json"];
        let mut options = Options::parse(&args.map(str::to_owned)).unwrap();
        options.seed(BTreeMap::new(), &ledger).unwrap();
        assert!(options.bootstrap);
        assert!(options.cursors.is_empty());
    }
}
