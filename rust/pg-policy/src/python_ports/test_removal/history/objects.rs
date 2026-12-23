//! Read Git objects of the repository: listings, blobs, tables and commit lists.
use super::{Commit, History};
use crate::python_ports::test_removal::table::DIRECTORY;
use pg_worker_core::git::{git_bytes, GitError};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

impl History<'_> {
    /// Run one Git command and return its output.
    pub(in super::super) fn run(&self, args: &[&str]) -> Result<String, String> {
        let mut all = vec!["--no-replace-objects", "-c", "core.quotePath=false"];
        all.extend(args);
        let out = git_bytes(self.repo, &all).map_err(|error| error.to_string())?;
        String::from_utf8(out).map_err(|_| "a Git answer is not UTF-8".into())
    }

    /// Whether a revision holds a path.
    pub(in super::super) fn has(&self, revision: &str, path: &str) -> Result<bool, String> {
        Ok(self.tree(revision)?.contains_key(path))
    }

    /// Every file of a revision with its blob.
    fn tree(&self, revision: &str) -> Result<Rc<HashMap<String, String>>, String> {
        if let Some(tree) = self.trees.borrow().get(revision) {
            return Ok(tree.clone());
        }
        let listing = self.run(&["ls-tree", "-r", "-z", "--full-tree", revision, "--"])?;
        let mut tree = HashMap::new();
        for entry in listing.split_terminator('\0') {
            let (meta, path) = entry.split_once('\t').ok_or("malformed tree entry")?;
            if let [_, "blob", blob] = meta.split(' ').collect::<Vec<_>>()[..] {
                tree.insert(path.to_owned(), blob.to_owned());
            }
        }
        let tree = Rc::new(tree);
        self.trees
            .borrow_mut()
            .insert(revision.to_owned(), tree.clone());
        Ok(tree)
    }

    /// The text of a file at a revision.
    pub(in super::super) fn blob(&self, id: &str) -> Result<Rc<String>, String> {
        if let Some(text) = self.blobs.borrow().get(id) {
            return Ok(text.clone());
        }
        let text = Rc::new(self.run(&["cat-file", "blob", id])?);
        self.blobs.borrow_mut().insert(id.to_owned(), text.clone());
        Ok(text)
    }

    /// The text of a file at a revision; nothing when the revision has no such file.
    pub(in super::super) fn text(
        &self,
        revision: &str,
        path: &str,
    ) -> Result<Option<Rc<String>>, String> {
        match self.tree(revision)?.get(path) {
            Some(blob) => self.blob(blob).map(Some),
            None => Ok(None),
        }
    }

    /// The parity tables of a revision: path to blob. A link or other special entry refuses.
    pub(in super::super) fn tables(
        &self,
        revision: &str,
    ) -> Result<BTreeMap<String, String>, String> {
        let listing = self.run(&["ls-tree", "-z", revision, "--", DIRECTORY])?;
        let mut tables = BTreeMap::new();
        for entry in listing.split_terminator('\0') {
            let (meta, path) = entry.split_once('\t').ok_or("malformed tree entry")?;
            let fields: Vec<_> = meta.split(' ').collect();
            let [mode, kind, blob] = fields[..] else {
                return Err("malformed tree entry".into());
            };
            if kind != "blob" || !path.ends_with(".tsv") {
                continue;
            }
            if !matches!(mode, "100644" | "100755") {
                return Err(format!("{path} must be a regular file"));
            }
            tables.insert(path.to_owned(), blob.to_owned());
        }
        Ok(tables)
    }

    /// The commits of the range, oldest first.
    pub(in super::super) fn commits(&self, base: &str, head: &str) -> Result<Vec<Commit>, String> {
        let log = self.run(&[
            "rev-list",
            "--reverse",
            "--topo-order",
            "--parents",
            &format!("{base}..{head}"),
            "--",
        ])?;
        log.lines()
            .map(|line| {
                let mut ids = line.split_whitespace().map(str::to_owned);
                let id = ids.next().ok_or("malformed revision list")?;
                Ok(Commit {
                    id,
                    parents: ids.collect(),
                })
            })
            .collect()
    }

    /// The first-parent line of a revision.
    pub(in super::super) fn first_parents(&self, range: &str) -> Result<Vec<String>, String> {
        let log = self.run(&["rev-list", "--first-parent", range, "--"])?;
        Ok(log.lines().map(str::to_owned).collect())
    }

    /// A commit object for a proposed tree, with the merge head as second parent.
    pub(in super::super) fn with_merge_head(&self, proposed: &str) -> Result<String, String> {
        let merge = match git_bytes(self.repo, &["rev-parse", "-q", "--verify", "MERGE_HEAD"]) {
            Ok(out) => String::from_utf8_lossy(&out).trim().to_owned(),
            Err(GitError::Failed { code: Some(1), .. }) => return Ok(proposed.to_owned()),
            Err(error) => return Err(error.to_string()),
        };
        let parents = self.run(&["rev-list", "--parents", "-n", "1", proposed])?;
        let parents: Vec<_> = parents.split_whitespace().skip(1).collect();
        let [first] = parents[..] else {
            return Ok(proposed.to_owned());
        };
        let tree = format!("{proposed}^{{tree}}");
        let joined = self.run(&[
            "-c",
            "user.name=parity",
            "-c",
            "user.email=parity@localhost",
            "commit-tree",
            &tree,
            "--no-gpg-sign",
            "-p",
            first,
            "-p",
            &merge,
            "-m",
            "staged merge",
        ])?;
        Ok(joined.trim().to_owned())
    }
}
