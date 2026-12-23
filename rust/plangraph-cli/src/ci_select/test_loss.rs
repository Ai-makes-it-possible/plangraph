//! The TEST-DROP notice: Rust tests a pull request has at its merge base with main and lacks at
//! its head, each with the commit that removed it. It warns on stderr and decides nothing.
use pg_worker_core::{git::git_bytes, rust_test_inventory};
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
    /// Per commit of the range: a renamed path to the path it has at the merge base.
    origins: HashMap<String, HashMap<String, String>>,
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

    /// Whether a commit holds a test under its first path or any name it was renamed to.
    fn present(&self, commit: &str, (origin, name): &Identity) -> Result<bool, String> {
        let renames = self.origins.get(commit);
        let mut paths: Vec<&str> = renames
            .into_iter()
            .flatten()
            .filter(|(_, first)| *first == origin)
            .map(|(path, _)| path.as_str())
            .collect();
        if renames.is_none_or(|renames| renames.get(origin).is_none_or(|first| first == origin)) {
            paths.push(origin);
        }
        for path in paths {
            if self.names(commit, path)?.contains(name) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether the history of `commit` inside the range holds `ancestor`.
    fn descends(&self, commit: &str, ancestor: &str) -> bool {
        let (mut queue, mut seen) = (vec![commit], BTreeSet::new());
        while let Some(next) = queue.pop() {
            if next == ancestor {
                return true;
            }
            if seen.insert(next) {
                let parents = self.parents.get(next).into_iter().flatten();
                queue.extend(parents.map(String::as_str));
            }
        }
        false
    }

    /// The last commit on the head's lineage where the test went from present to absent.
    /// `commit` lacks the test. It removed it when its first parent holds it, or when another
    /// parent restored it after an earlier removal; otherwise that removal stands.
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
        let (mut holders, mut lacking) = (Vec::new(), Vec::new());
        for (side, parent) in parents.iter().enumerate() {
            if self.present(parent, test)? {
                if side == 0 {
                    return Ok(Some(commit.to_owned()));
                }
                holders.push(parent);
            } else if self.parents.contains_key(parent) {
                lacking.push(parent);
            }
        }
        for parent in lacking {
            if let Some(found) = self.dropped_by(parent, test, seen)? {
                // A side that holds the test and descends from that removal restored it.
                let restored = holders.iter().any(|side| self.descends(side, &found));
                return Ok(Some(if restored { commit.to_owned() } else { found }));
            }
        }
        Ok((!holders.is_empty()).then(|| commit.to_owned()))
    }
}

/// The tests the head lost against the merge base, each with the commit that removed it.
fn losses(root: &Path, base: &str, head: &str) -> Result<Vec<String>, String> {
    let mut repo = Repository {
        root,
        origins: HashMap::new(),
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
            origins.extend(repo.origins.get(parent).cloned().unwrap_or_default());
        }
        for parent in &parents {
            for (status, old, new) in repo.changes(parent, &commit)? {
                if status == b'R' {
                    let first = repo
                        .origins
                        .get(parent)
                        .and_then(|renames| renames.get(&old))
                        .unwrap_or(&old)
                        .clone();
                    // The old path no longer stands for the renamed file.
                    origins.remove(&old);
                    origins.insert(new, first);
                }
            }
        }
        repo.origins.insert(commit.clone(), origins);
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
        lines.push(format!(
            "TEST-DROP {}::{} dropped by {commit}",
            test.0.escape_debug().to_string().replace(':', "\\:"),
            test.1
        ));
    }
    Ok(lines)
}
