//! The TEST-DROP notice: Rust tests a pull request has at its merge base with main and lacks at
//! its head, each with the commit that removed it. It warns on stderr and decides nothing.
use pg_worker_core::git::{git_bytes, GitError};
use pg_worker_core::rust_test_inventory;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::io::Write;
use std::path::Path;
use std::rc::Rc;

/// A test by the path its file had at the merge base and its module-qualified name.
type Identity = (String, String);

/// Print the notice for one pull request. An inventory that cannot be completed prints one
/// line saying so and no losses.
pub(super) fn report(root: &Path, base: &str, head: &str) {
    let lines = losses(root, base, head).unwrap_or_else(|why| {
        let why = why.split_whitespace().collect::<Vec<_>>().join(" ");
        vec![format!("TEST-DROP unavailable: {why}")]
    });
    for line in lines {
        // A closed or full stderr must not stop the selection that follows.
        let _ = writeln!(std::io::stderr(), "{line}");
    }
}

struct Repository<'r> {
    root: &'r Path,
    merge_base: String,
    /// Per commit: a renamed path to the path it has at the merge base.
    origins: RefCell<HashMap<String, Rc<HashMap<String, String>>>>,
    parents: HashMap<String, Vec<String>>,
    names: RefCell<HashMap<String, Rc<Vec<String>>>>,
}

/// One entry of a name-status listing: the status letter, the old path and the new one.
type Change = (u8, String, String);

impl Repository<'_> {
    /// The raw output of one Git command.
    fn bytes(&self, args: &[&str]) -> Result<Vec<u8>, String> {
        let mut all = vec!["--no-replace-objects", "--literal-pathspecs"];
        all.extend(args);
        git_bytes(self.root, &all).map_err(|error| error.to_string())
    }

    /// The output of one Git command as trimmed text.
    fn text(&self, args: &[&str]) -> Result<String, String> {
        String::from_utf8(self.bytes(args)?).map_err(|_| "a Git answer is not UTF-8".into())
    }

    /// The full object name of a revision.
    fn commit(&self, revision: &str) -> Result<String, String> {
        let id = self.text(&[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{revision}^{{commit}}"),
        ])?;
        Ok(id.trim().to_owned())
    }

    /// Rust files that differ between two commits, renames paired.
    fn changes(&self, from: &str, to: &str) -> Result<Vec<Change>, String> {
        let out = self.bytes(&[
            "diff",
            "--no-ext-diff",
            "--find-renames",
            "--name-status",
            "-z",
            from,
            to,
            "--",
        ])?;
        let mut fields = out
            .split(|byte| *byte == 0)
            .filter(|field| !field.is_empty());
        let mut changes = Vec::new();
        while let Some(status) = fields.next() {
            let old = fields.next().ok_or("malformed diff")?;
            let new = if matches!(status[0], b'R' | b'C') {
                fields.next().ok_or("malformed rename")?
            } else {
                old
            };
            if !old.ends_with(b".rs") && !new.ends_with(b".rs") {
                continue;
            }
            let path = |bytes: &[u8]| {
                String::from_utf8(bytes.to_vec()).map_err(|_| "a Rust path is not UTF-8".to_owned())
            };
            changes.push((status[0], path(old)?, path(new)?));
        }
        Ok(changes)
    }

    /// The test names of one file at a commit; nothing when the commit has no such file.
    fn names(&self, commit: &str, path: &str) -> Result<Rc<Vec<String>>, String> {
        let listing = self.text(&["ls-tree", "-z", "--full-tree", commit, "--", path])?;
        let Some(blob) = listing
            .split_once('\t')
            .and_then(|(meta, _)| meta.rsplit(' ').next())
        else {
            return Ok(Rc::default());
        };
        if let Some(names) = self.names.borrow().get(blob) {
            return Ok(names.clone());
        }
        let source = self.text(&["cat-file", "blob", blob])?;
        let names = Rc::new(
            rust_test_inventory::names(&source)
                .map_err(|why| format!("{} at {commit}: {why}", path.escape_debug()))?,
        );
        self.names
            .borrow_mut()
            .insert(blob.to_owned(), names.clone());
        Ok(names)
    }

    /// A commit's renamed paths against the merge base. The walk fills in the commits of the
    /// range; an older one is compared with the merge base itself.
    fn renames(&self, commit: &str) -> Result<Rc<HashMap<String, String>>, String> {
        if let Some(found) = self.origins.borrow().get(commit) {
            return Ok(found.clone());
        }
        let renames: HashMap<_, _> = self
            .changes(&self.merge_base, commit)?
            .into_iter()
            .filter(|(status, ..)| *status == b'R')
            .map(|(_, first, path)| (path, first))
            .collect();
        let renames = Rc::new(renames);
        self.origins
            .borrow_mut()
            .insert(commit.to_owned(), renames.clone());
        Ok(renames)
    }

    /// Whether a commit holds a test under its first path or any name it was renamed to.
    fn present(&self, commit: &str, (origin, name): &Identity) -> Result<bool, String> {
        let renames = self.renames(commit)?;
        let mut paths: Vec<&str> = renames
            .iter()
            .filter(|(_, first)| *first == origin)
            .map(|(path, _)| path.as_str())
            .collect();
        if renames.get(origin).is_none_or(|first| first == origin) {
            paths.push(origin);
        }
        for path in paths {
            if self.names(commit, path)?.contains(name) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether `side` brought the test back: it holds it and the history it shares with
    /// `lacking` does not. A side whose shared history holds the test is not read.
    fn restores(&self, lacking: &str, side: &str, test: &Identity) -> Result<bool, String> {
        let shared = ["--no-replace-objects", "merge-base", "--all", lacking, side];
        let shared = match git_bytes(self.root, &shared) {
            Ok(out) => String::from_utf8_lossy(&out).into_owned(),
            // The two histories have no commit in common.
            Err(GitError::Failed { code: Some(1), .. }) => String::new(),
            Err(error) => return Err(error.to_string()),
        };
        for commit in shared.split_whitespace() {
            if self.present(commit, test)? {
                return Ok(false);
            }
        }
        self.present(side, test)
    }

    /// The last commit on the head's lineage where the test went from present to absent.
    /// `commit` lacks the test. It removed it when its first parent holds it, or when another
    /// parent had brought it back after an earlier removal; otherwise that removal stands.
    fn dropped_by(
        &self,
        commit: &str,
        test: &Identity,
        seen: &mut BTreeSet<String>,
    ) -> Result<Option<String>, String> {
        if !seen.insert(commit.to_owned()) {
            return Ok(None);
        }
        let parents = self.parents.get(commit).cloned().unwrap_or_default();
        let mut held = false;
        for (side, parent) in parents.iter().enumerate() {
            if self.present(parent, test)? {
                if side == 0 {
                    return Ok(Some(commit.to_owned()));
                }
                held = true;
            } else if self.parents.contains_key(parent) {
                if let Some(found) = self.dropped_by(parent, test, seen)? {
                    for other in parents.iter().filter(|other| *other != parent) {
                        if self.restores(parent, other, test)? {
                            return Ok(Some(commit.to_owned()));
                        }
                    }
                    return Ok(Some(found));
                }
            }
        }
        Ok(held.then(|| commit.to_owned()))
    }
}

/// The tests the head lost against the merge base, each with the commit that removed it.
fn losses(root: &Path, base: &str, head: &str) -> Result<Vec<String>, String> {
    Ok(lost(root, base, head)?
        .into_iter()
        .map(|(path, name, commit)| {
            format!(
                "TEST-DROP {}::{name} dropped by {commit}",
                path.escape_debug().to_string().replace(':', "\\:")
            )
        })
        .collect())
}

/// Each lost test as its file at the merge base, its name and the commit that removed it.
pub(crate) fn lost(
    root: &Path,
    base: &str,
    head: &str,
) -> Result<Vec<(String, String, String)>, String> {
    let mut repo = Repository {
        root,
        merge_base: String::new(),
        origins: RefCell::default(),
        parents: HashMap::new(),
        names: RefCell::default(),
    };
    let base = repo.commit(base)?;
    let head = repo.commit(head)?;
    if repo.text(&["rev-parse", "--is-shallow-repository"])?.trim() != "false" {
        return Err("the checkout is shallow".into());
    }
    let merge_bases = repo.text(&["merge-base", "--all", &base, &head])?;
    let [merge_base] = merge_bases.split_whitespace().collect::<Vec<_>>()[..] else {
        return Err("the pull request has no single merge base".into());
    };
    let merge_base = merge_base.to_owned();
    repo.merge_base.clone_from(&merge_base);
    // Only files that differ between the two ends can have lost a test.
    let mut candidates = BTreeSet::new();
    for (status, old, _) in repo.changes(&merge_base, &head)? {
        if status != b'A' && status != b'C' && old.ends_with(".rs") {
            for name in repo.names(&merge_base, &old)?.iter() {
                candidates.insert((old.clone(), name.clone()));
            }
        }
    }
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let log = repo.text(&[
        "rev-list",
        "--reverse",
        "--topo-order",
        "--parents",
        &format!("{merge_base}..{head}"),
        "--",
    ])?;
    for row in log.lines() {
        let mut ids = row.split_whitespace().map(str::to_owned);
        let commit = ids.next().ok_or("malformed revision list")?;
        let parents: Vec<_> = ids.collect();
        // The first parent's paths win; the other sides add the renames they alone know.
        let mut origins = HashMap::new();
        for parent in parents.iter().rev() {
            let known = repo.renames(parent)?;
            origins.extend(
                known
                    .iter()
                    .map(|(path, first)| (path.clone(), first.clone())),
            );
        }
        for parent in &parents {
            let known = repo.renames(parent)?;
            for (status, old, new) in repo.changes(parent, &commit)? {
                if status == b'R' {
                    let first = known.get(&old).unwrap_or(&old).clone();
                    // The old path no longer stands for the renamed file.
                    origins.remove(&old);
                    origins.insert(new, first);
                }
            }
        }
        repo.origins
            .borrow_mut()
            .insert(commit.clone(), Rc::new(origins));
        repo.parents.insert(commit, parents);
    }
    let mut lines = Vec::new();
    for test in candidates {
        if repo.present(&head, &test)? {
            continue;
        }
        let commit = repo
            .dropped_by(&head, &test, &mut BTreeSet::new())?
            .ok_or("the history does not show which commit removed a test")?;
        lines.push((test.0, test.1, commit));
    }
    Ok(lines)
}
