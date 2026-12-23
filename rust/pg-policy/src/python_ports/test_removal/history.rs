//! Read the committed range: which test cases each revision holds and which each commit removes.
use super::cases::{self, Inventory};
use super::inspected;
use pg_worker_core::git::{git_bytes, GitError};

mod objects;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::rc::Rc;

/// A case across renames: the path it started at, its test, its bound values and, for equal
/// values, which occurrence.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Identity {
    pub origin: String,
    pub test: String,
    key: String,
    nth: usize,
}

/// Where one revision holds a case.
#[derive(Debug, Clone)]
pub(super) struct Seen {
    pub path: String,
    pub label: String,
    /// Why the case list cannot be read.
    pub unknown: Option<String>,
}

pub(super) type Presence = BTreeMap<Identity, Seen>;

pub(super) struct Commit {
    pub id: String,
    pub parents: Vec<String>,
}

pub(super) struct History<'r> {
    repo: &'r Path,
    /// A renamed path to the path it had first.
    origins: HashMap<String, String>,
    /// Every Python test path the range touches, by any of its names.
    touched: BTreeSet<String>,
    /// One listing per revision and one read per blob.
    trees: RefCell<HashMap<String, Rc<HashMap<String, String>>>>,
    blobs: RefCell<HashMap<String, Rc<String>>>,
}

/// Whether pytest collects this file by its name.
fn collected(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.ends_with(".py") && (name.starts_with("test_") || name.ends_with("_test.py"))
}

impl<'r> History<'r> {
    /// Start with empty caches for one repository.
    pub(super) fn new(repo: &'r Path) -> Self {
        History {
            repo,
            origins: HashMap::new(),
            touched: BTreeSet::new(),
            trees: RefCell::default(),
            blobs: RefCell::default(),
        }
    }

    /// The path a file had before the renames of the range.
    fn origin(&self, path: &str) -> String {
        self.origins
            .get(path)
            .map_or_else(|| path.to_owned(), Clone::clone)
    }

    /// An identity recorded before a later rename was known, under its first path.
    pub(super) fn settle(&self, id: &Identity) -> Identity {
        Identity {
            origin: self.origin(&id.origin),
            ..id.clone()
        }
    }

    /// Python test paths that differ between two revisions, recording renames on the way.
    fn changed(&mut self, parent: &str, commit: &str) -> Result<BTreeSet<String>, String> {
        let out = self.run(&[
            "diff",
            "--no-ext-diff",
            "--find-renames",
            "--name-status",
            "-z",
            parent,
            commit,
            "--",
        ])?;
        let mut fields = out.split_terminator('\0');
        let mut paths = BTreeSet::new();
        while let Some(status) = fields.next() {
            let old = fields.next().ok_or("malformed diff")?;
            if status.starts_with(['R', 'C']) {
                let new = fields.next().ok_or("malformed rename")?;
                if status.starts_with('R') && inspected(old) {
                    let first = self.origin(old);
                    if first != new {
                        self.origins.insert(new.to_owned(), first);
                    }
                    paths.extend([old.to_owned(), new.to_owned()]);
                } else if inspected(new) {
                    paths.insert(new.to_owned());
                }
            } else if inspected(old) {
                paths.insert(old.to_owned());
            }
        }
        Ok(paths)
    }

    /// Test files that import one of these modules, so a shared case list is read again.
    fn importers(
        &self,
        revision: &str,
        paths: &BTreeSet<String>,
    ) -> Result<BTreeSet<String>, String> {
        let stems: BTreeSet<_> = paths
            .iter()
            .filter_map(|path| path.rsplit('/').next())
            .map(|name| name.trim_end_matches(".py"))
            .filter(|stem| *stem != "conftest")
            .collect();
        let args = [
            "grep",
            "-z",
            "-E",
            "-e",
            "^[[:space:]]*(from|import)[[:space:]]",
            revision,
            "--",
            "*.py",
        ];
        let out = match git_bytes(self.repo, &args) {
            Ok(out) => out,
            Err(GitError::Failed { code: Some(1), .. }) => return Ok(BTreeSet::new()),
            Err(error) => return Err(error.to_string()),
        };
        let mut found = BTreeSet::new();
        // Each record is `revision:path`, NUL, the line.
        for record in String::from_utf8_lossy(&out).lines() {
            let Some((name, line)) = record.split_once('\0') else {
                continue;
            };
            let Some((_, path)) = name.split_once(':') else {
                continue;
            };
            let module = line.split_whitespace().nth(1).unwrap_or_default();
            let last = module.rsplit('.').next().unwrap_or_default();
            if stems.contains(last.trim_end_matches([',', ';'])) && inspected(path) {
                found.insert(path.to_owned());
            }
        }
        Ok(found)
    }

    /// The test cases one revision holds in one file.
    fn inventory(&self, revision: &str, path: &str) -> Result<Option<Inventory>, String> {
        let Some(source) = self.text(revision, path)? else {
            return Ok(None);
        };
        let directory = path.rsplit_once('/').map_or("", |(directory, _)| directory);
        let mut conftests = Vec::new();
        let mut enclosing = String::new();
        let mut segments = directory.split('/').filter(|segment| !segment.is_empty());
        loop {
            if let Some(text) = self.text(revision, &format!("{enclosing}conftest.py"))? {
                if format!("{enclosing}conftest.py") != path {
                    conftests.push(text.to_string());
                }
            }
            let Some(segment) = segments.next() else {
                break;
            };
            enclosing = format!("{enclosing}{segment}/");
        }
        let load = |module: &str| {
            let file = format!("{}.py", module.replace('.', "/"));
            [format!("{directory}/{file}"), format!("tests/{file}"), file]
                .iter()
                .filter(|candidate| !candidate.starts_with('/'))
                .find_map(|candidate| self.text(revision, candidate).ok().flatten())
                .map(|text| text.to_string())
        };
        cases::inventory(&source, &conftests, &load)
            .map(Some)
            .map_err(|why| format!("{path} at {revision}: the tests cannot be read: {why}"))
    }

    /// The cases these paths hold at a revision.
    fn presence(&self, revision: &str, paths: &BTreeSet<String>) -> Result<Presence, String> {
        let mut presence = Presence::new();
        for path in paths {
            let origin = self.origin(path);
            // A test moved to a name pytest skips is a deleted test.
            if collected(&origin) && !collected(path) {
                continue;
            }
            let Some(inventory) = self.inventory(revision, path)? else {
                continue;
            };
            for (test, function) in inventory.tests {
                let mut add = |key: String, label: String, unknown: Option<String>| {
                    let mut id = Identity {
                        origin: origin.clone(),
                        test: test.clone(),
                        key,
                        nth: 0,
                    };
                    while presence.contains_key(&id) {
                        id.nth += 1;
                    }
                    presence.insert(
                        id,
                        Seen {
                            path: path.clone(),
                            label,
                            unknown,
                        },
                    );
                };
                match function.cases {
                    Ok(cases) => {
                        for case in cases {
                            add(case.key, case.label, None);
                        }
                    }
                    Err(why) => add(format!("?{}", function.fingerprint), "?".into(), Some(why)),
                }
            }
        }
        Ok(presence)
    }

    /// Every case of the touched paths at a revision.
    pub(super) fn present(&self, revision: &str) -> Result<Presence, String> {
        let mut paths = self.touched.clone();
        paths.extend(self.touched.iter().map(|path| self.origin(path)));
        for (renamed, first) in &self.origins {
            if paths.contains(first) {
                paths.insert(renamed.clone());
            }
        }
        self.presence(revision, &paths)
    }

    /// A parametrized fixture that lost rows changes cases this reader cannot list.
    fn narrowed_fixtures(
        &self,
        commit: &Commit,
        paths: &BTreeSet<String>,
    ) -> Result<Vec<String>, String> {
        let mut refusals = Vec::new();
        for path in paths {
            let Some(after) = self.inventory(&commit.id, path)? else {
                continue;
            };
            let mut before = Vec::new();
            for parent in &commit.parents {
                if let Some(inventory) = self.inventory(parent, path)? {
                    before.push(inventory.fixtures);
                }
            }
            let names: BTreeSet<_> = before.iter().flat_map(BTreeMap::keys).collect();
            for name in names {
                let now = after.fixtures.get(name);
                if before.iter().all(|fixtures| fixtures.get(name) != now) {
                    refusals.push(format!(
                        "{path}: the parameter list of fixture {name} changed; its cases cannot be read"
                    ));
                }
            }
        }
        Ok(refusals)
    }

    /// The cases a commit removes. A merge removes what a parent held, unless every merge base
    /// held it and another parent had already deleted it.
    pub(super) fn removals(&mut self, commit: &Commit) -> Result<(Presence, Vec<String>), String> {
        let mut paths = BTreeSet::new();
        for parent in &commit.parents {
            paths.extend(self.changed(parent, &commit.id)?);
        }
        if let Some(parent) = commit.parents.first() {
            paths.extend(self.importers(parent, &paths)?);
        }
        if paths.is_empty() {
            return Ok((Presence::new(), Vec::new()));
        }
        self.touched.extend(paths.iter().cloned());
        let refusals = self.narrowed_fixtures(commit, &paths)?;
        let after = self.presence(&commit.id, &paths)?;
        let mut sides = Vec::new();
        for parent in &commit.parents {
            sides.push(self.presence(parent, &paths)?);
        }
        let mut bases = Vec::new();
        if commit.parents.len() > 1 {
            let mut args = vec!["merge-base", "--all"];
            if commit.parents.len() > 2 {
                args.push("--octopus");
            }
            args.extend(commit.parents.iter().map(String::as_str));
            for base in self.run(&args)?.lines() {
                bases.push(self.presence(base, &paths)?);
            }
        }
        let mut removed = Presence::new();
        for side in &sides {
            for (id, seen) in side {
                let inherited = !bases.is_empty()
                    && bases.iter().all(|base| base.contains_key(id))
                    && sides.iter().any(|other| !other.contains_key(id));
                if !after.contains_key(id) && !inherited {
                    removed.entry(id.clone()).or_insert_with(|| seen.clone());
                }
            }
        }
        Ok((removed, refusals))
    }
}
