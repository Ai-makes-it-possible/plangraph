//! The pinned listing of one commit and the bounded Git reads over it.
use super::{compare, spec_paths, Slots};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

type Files = Arc<BTreeMap<String, String>>;
pub(super) type Changes = Arc<Vec<(char, String, String)>>;

/// The listing of one commit, read once per repository and tip.
#[derive(Clone)]
pub struct Tree {
    pub(crate) repo: PathBuf,
    pub tip: String,
    files: Files,
}

/// Name status by repository, base and tip.
type DiffCache = Mutex<HashMap<(PathBuf, String, String), Changes>>;

/// Run one bounded Git read and return its exit status with its output.
pub(crate) fn git(repo: &Path, args: &[&str]) -> Result<(Option<i32>, Vec<u8>), String> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .stdin(Stdio::null());
    let end = Instant::now() + Duration::from_secs(30);
    let mut started = false;
    pg_worker_core::host_command::capture_until(
        &mut command,
        Some((end, end)),
        &mut started,
        false,
        |output| Ok((output.status.code(), output.stdout)),
    )
    .map_err(|error| format!("git {}: {error}", args.first().unwrap_or(&"")))
}

/// Output of a Git read that must succeed.
fn read(repo: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    match git(repo, args)? {
        (Some(0), output) => Ok(output),
        _ => Err(format!("git {} failed", args.first().unwrap_or(&""))),
    }
}

/// Process-wide memo of immutable Git answers.
fn memo<K, V>(
    cache: &'static OnceLock<Mutex<HashMap<K, V>>>,
    key: K,
    load: impl FnOnce() -> Result<V, String>,
) -> Result<V, String>
where
    K: std::hash::Hash + Eq,
    V: Clone,
{
    let cache = cache.get_or_init(Default::default);
    if let Some(found) = cache.lock().map_err(|_| "spec cache poisoned")?.get(&key) {
        return Ok(found.clone());
    }
    let value = load()?;
    let mut entries = cache.lock().map_err(|_| "spec cache poisoned")?;
    if entries.len() >= 20_000 {
        entries.clear();
    }
    entries.insert(key, value.clone());
    Ok(value)
}

impl Tree {
    /// Pin `rev` of `repo` and list every file of that commit.
    pub fn read(repo: &Path, rev: &str) -> Result<Self, String> {
        static TREES: OnceLock<Mutex<HashMap<(PathBuf, String), Files>>> = OnceLock::new();
        let commit = format!("{rev}^{{commit}}");
        let tip = read(
            repo,
            &["rev-parse", "--verify", "--end-of-options", &commit],
        )?;
        let tip = String::from_utf8_lossy(&tip).trim().to_owned();
        let files = memo(&TREES, (repo.to_owned(), tip.clone()), || {
            let listing = read(repo, &["ls-tree", "-r", "-z", "--full-tree", &tip])?;
            Ok(Arc::new(
                String::from_utf8_lossy(&listing)
                    .split('\0')
                    .filter_map(|row| row.split_once('\t'))
                    .map(|(identity, path)| (path.to_owned(), identity.to_owned()))
                    .collect(),
            ))
        })?;
        Ok(Self {
            repo: repo.to_owned(),
            tip,
            files,
        })
    }

    /// Whether a file or a directory of that name exists at the tip.
    pub fn has(&self, path: &str) -> bool {
        let prefix = format!("{path}/");
        self.files.contains_key(path)
            || self
                .files
                .range(prefix.clone()..)
                .next()
                .is_some_and(|(name, _)| name.starts_with(&prefix))
    }

    fn blob(&self, path: &str) -> Option<String> {
        self.files.get(path)?.rsplit(' ').next().map(str::to_owned)
    }

    /// The content of a file at the tip; `None` is an absent file, an error an unreadable one.
    pub fn text(&self, path: &str) -> Result<Option<String>, String> {
        static BLOBS: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
        let Some(oid) = self.blob(path) else {
            return Ok(None);
        };
        memo(&BLOBS, oid.clone(), || {
            read(&self.repo, &["cat-file", "blob", &oid])
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        })
        .map(Some)
    }

    /// The blob IDs of the three spec slots of `id`, absent ones as `None`.
    pub fn slots(&self, id: &str) -> Slots {
        let [md, card, tree] = spec_paths(id).map(|path| self.blob(&path));
        Slots { md, card, tree }
    }

    /// Declared paths that vanished since `base`. Without a usable base the whole history
    /// tells a removed path from a planned one, so a shallow history must first be filled.
    pub(crate) fn vanished(
        &self,
        base: Option<&str>,
        scope: &BTreeSet<String>,
    ) -> Result<Vec<String>, String> {
        if let Some(base) = base.filter(|base| self.ancestor(base).is_ok()) {
            let [_, missing] = compare(self, &self.changes(base)?, scope);
            return Ok(missing);
        }
        let shallow = || {
            read(&self.repo, &["rev-parse", "--is-shallow-repository"])
                .map(|answer| answer.starts_with(b"true"))
        };
        if shallow()? {
            let _ = git(&self.repo, &["fetch", "--quiet", "--unshallow", "origin"]);
            if shallow()? {
                return Err("shallow history cannot rule out a removed path".into());
            }
        }
        let mut missing = Vec::new();
        for path in scope.iter().filter(|path| !self.has(path)) {
            let seen = read(
                &self.repo,
                &["log", "-1", "--format=%H", &self.tip, "--", path],
            )?;
            if !seen.is_empty() {
                missing.push(path.clone());
            }
        }
        Ok(missing)
    }

    /// Require `base` to be a real ancestor, filling a shallow history with one bounded fetch.
    pub(super) fn ancestor(&self, base: &str) -> Result<(), &'static str> {
        let present = || {
            let object = format!("{base}^{{commit}}");
            matches!(
                git(&self.repo, &["cat-file", "-e", &object]),
                Ok((Some(0), _))
            )
        };
        if !present() {
            let _ = git(
                &self.repo,
                &["fetch", "--quiet", "--no-tags", "origin", base],
            );
            if !present() {
                return Err("spec_base_unavailable");
            }
        }
        let related = || {
            git(
                &self.repo,
                &["merge-base", "--is-ancestor", base, &self.tip],
            )
        };
        match related() {
            Ok((Some(0), _)) => Ok(()),
            _ => {
                let shallow = read(&self.repo, &["rev-parse", "--is-shallow-repository"])
                    .is_ok_and(|answer| answer.starts_with(b"true"));
                if shallow {
                    let _ = git(&self.repo, &["fetch", "--quiet", "--unshallow", "origin"]);
                    if matches!(related(), Ok((Some(0), _))) {
                        return Ok(());
                    }
                }
                Err("spec_base_not_ancestor")
            }
        }
    }

    /// Name status of every path between `base` and the tip, with renames.
    pub(super) fn changes(&self, base: &str) -> Result<Changes, String> {
        static DIFFS: OnceLock<DiffCache> = OnceLock::new();
        let key = (self.repo.clone(), base.to_owned(), self.tip.clone());
        memo(&DIFFS, key, || {
            let output = read(
                &self.repo,
                &["diff", "--name-status", "-M", "-z", base, &self.tip, "--"],
            )?;
            let text = String::from_utf8_lossy(&output);
            let mut fields = text.split('\0').filter(|field| !field.is_empty());
            let mut changes = Vec::new();
            while let Some(status) = fields.next() {
                let status = status.chars().next().unwrap_or('M');
                let old = fields.next().ok_or("truncated Git diff")?.to_owned();
                let new = if matches!(status, 'R' | 'C') {
                    fields.next().ok_or("truncated Git diff")?.to_owned()
                } else {
                    old.clone()
                };
                changes.push((status, old, new));
            }
            Ok(Arc::new(changes))
        })
    }
}
