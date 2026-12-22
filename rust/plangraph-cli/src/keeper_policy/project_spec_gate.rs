//! Judge whether an item's spec on a pinned main tip still describes the code it names.
mod confirmation;
pub mod migrate;
pub mod store;
pub use confirmation::Confirmation;

use saphyr::{LoadableYamlNode, Yaml};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

use crate::runner::download::sha256_bytes;

/// A confirmation admits claims and first starts for this long.
pub const CONFIRMATION_SECONDS: f64 = 86_400.0;
const TREE_HEADER: &str = "path\tdisposition\trequired\trow IDs\tlabel";
type Files = Arc<BTreeMap<String, String>>;
type Changes = Arc<Vec<(char, String, String)>>;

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

    /// The content of a file at the tip.
    pub fn text(&self, path: &str) -> Option<String> {
        static BLOBS: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
        let oid = self.files.get(path)?.rsplit(' ').next()?.to_owned();
        memo(&BLOBS, oid.clone(), || {
            read(&self.repo, &["cat-file", "blob", &oid])
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        })
        .ok()
    }

    /// The identities of the three spec slots of `id`, absent ones as `None`.
    pub fn slots(&self, id: &str) -> Slots {
        let [md, card, tree] = spec_paths(id).map(|path| self.files.get(&path).cloned());
        Slots { md, card, tree }
    }

    /// Require `base` to be a real ancestor, filling a shallow history with one bounded fetch.
    fn ancestor(&self, base: &str) -> Result<(), &'static str> {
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
    fn changes(&self, base: &str) -> Result<Changes, String> {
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

/// The canonical Markdown, card and tree paths of a spec.
pub fn spec_paths(id: &str) -> [String; 3] {
    ["md", "card.yaml", "tree.tsv"].map(|extension| format!("docs/specs/{id}.{extension}"))
}

/// Git identity of each canonical spec file; `None` records an absent companion.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Slots {
    pub md: Option<String>,
    pub card: Option<String>,
    pub tree: Option<String>,
}

/// What a full evaluation found.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Evaluation {
    /// `None` for a current spec, else `needs_spec` or `spec_stale`.
    pub code: Option<&'static str>,
    pub reason: String,
    pub changed: Vec<String>,
    pub missing: Vec<String>,
    pub slots: Slots,
    pub base: Option<String>,
    /// Declared paths that exist at the tip.
    pub present: Vec<String>,
}

impl Evaluation {
    /// One line naming the reason with the moved and missing files.
    pub fn detail(&self) -> String {
        let mut detail = self.reason.clone();
        for (label, paths) in [("changed", &self.changed), ("missing", &self.missing)] {
            if !paths.is_empty() {
                detail.push_str(&format!("; {label}: {}", paths.join(", ")));
            }
        }
        detail
    }
}

/// Content changes in these files do not make a spec stale.
fn shared(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    path.starts_with("docs/")
        || path.starts_with("docs-map.d/")
        || path.starts_with("changelog.d/")
        || path.ends_with(".md")
        || path.ends_with(".toml")
        || matches!(name, ".docs-map" | "main.rs" | "lib.rs" | "mod.rs")
}

/// The single value of a `- label. value` header line.
pub(crate) fn header<'a>(spec: &'a str, label: &str) -> Option<&'a str> {
    let prefix = format!("- {label}. ");
    spec.lines()
        .find_map(|line| line.strip_prefix(&prefix))
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

/// The declared read and write paths of a card, or `None` when it names no write set for `id`.
pub(crate) fn card_scope(card: &str, id: &str) -> Option<BTreeSet<String>> {
    let documents = Yaml::load_from_str(card).ok()?;
    let facts = documents
        .first()?
        .as_mapping_get("cards")?
        .as_mapping_get(id)?;
    facts.as_mapping_get("write_set")?.as_sequence()?;
    Some(
        ["read_set", "write_set"]
            .iter()
            .filter_map(|field| facts.as_mapping_get(field)?.as_sequence())
            .flatten()
            .filter_map(Yaml::as_str)
            .map(|path| path.trim_end_matches('/').to_owned())
            .filter(|path| !path.is_empty() && !path.contains(['<', '*']))
            .collect(),
    )
}

/// Whether the tree file has the canonical header.
pub(crate) fn tree_current(tree: &str) -> bool {
    tree.lines().next() == Some(TREE_HEADER)
}

fn under(declared: &str, path: &str) -> bool {
    path.strip_prefix(declared)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Split the changes under the declared scope into changed code and vanished paths.
fn compare(tree: &Tree, changes: &Changes, scope: &BTreeSet<String>) -> [Vec<String>; 2] {
    let (mut changed, mut missing) = (BTreeSet::new(), BTreeSet::new());
    for (status, old, new) in changes.iter() {
        for declared in scope {
            let (hit_old, hit_new) = (under(declared, old), under(declared, new));
            if matches!(status, 'D' | 'R') && hit_old && !tree.has(declared) {
                missing.insert(if *status == 'R' {
                    format!("{old} -> {new}")
                } else {
                    old.clone()
                });
            } else if hit_old && !shared(old) || hit_new && !shared(new) {
                changed.insert(new.clone());
            }
        }
    }
    [changed, missing].map(|paths| paths.into_iter().collect())
}

/// Read the packet of `id` at the tip and compare its declared code against its recorded base.
pub fn evaluate(tree: &Tree, id: &str) -> Evaluation {
    let [md_path, card_path, tree_path] = spec_paths(id);
    let mut found = Evaluation {
        code: Some("spec_stale"),
        reason: String::new(),
        changed: Vec::new(),
        missing: Vec::new(),
        slots: tree.slots(id),
        base: None,
        present: Vec::new(),
    };
    let Some(md) = tree.text(&md_path) else {
        found.code = Some("needs_spec");
        found.reason = format!("{md_path} is not on main");
        return found;
    };
    let card = tree.text(&card_path);
    let rows = tree.text(&tree_path);
    let digest = |label: &str, text: &Option<String>| {
        text.as_ref()
            .is_some_and(|text| header(&md, label) == Some(&sha256_bytes(text.as_bytes())))
    };
    let scope = card.as_deref().and_then(|card| card_scope(card, id));
    let base = header(&md, "base commit")
        .filter(|base| base.len() == 40 && base.bytes().all(|byte| byte.is_ascii_hexdigit()));
    found.base = base.map(str::to_owned);
    let metadata = if base.is_none() {
        Some("spec_base_missing")
    } else if scope.is_none() || !digest("card SHA-256", &card) {
        Some("spec_card_incomplete")
    } else if !rows.as_deref().is_some_and(tree_current) || !digest("tree SHA-256", &rows) {
        Some("spec_tree_incomplete")
    } else {
        None
    };
    if let (Some(base), Some(scope)) = (base, &scope) {
        found.present = scope
            .iter()
            .filter(|path| tree.has(path))
            .cloned()
            .collect();
        match tree.ancestor(base) {
            Err(reason) => found.reason = reason.into(),
            Ok(()) => match tree.changes(base) {
                Err(reason) => found.reason = reason,
                Ok(changes) => {
                    [found.changed, found.missing] = compare(tree, &changes, scope);
                    if !found.changed.is_empty() || !found.missing.is_empty() {
                        found.reason = "spec_moved".into();
                    }
                }
            },
        }
    }
    if let Some(metadata) = metadata {
        found.reason = metadata.into();
    }
    if found.reason.is_empty() {
        found.code = None;
        found.reason = "current".into();
    }
    found
}
