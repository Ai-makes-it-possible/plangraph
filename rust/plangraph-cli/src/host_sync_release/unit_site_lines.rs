//! Keep what this computer added to a unit file when a release replaces it.
//!
//! Messages name keys and environment variables only, never a value.
use super::{stamp_path, state_path, unit_files::queue_file, ReleaseReceipt, ReleaseStamp};
use crate::deploy_manifest::stamp::{committed_blob, git, UnitRecord, UnitRecords};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};

const DROP_IN: &str = "50-host.conf";
/// The reason prefix of a unit file the release left as this computer has it.
const KEPT: &str = "host_lines";

/// One setting of a unit file, with continued lines joined.
#[derive(Clone, PartialEq, Eq)]
struct Line {
    section: String,
    key: String,
    value: String,
}

fn parse(text: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut section = String::new();
    let mut pending = String::new();
    for raw in text.lines() {
        let trimmed = raw.trim();
        if trimmed.starts_with(['#', ';']) {
            continue;
        }
        if let Some(part) = trimmed.strip_suffix('\\') {
            pending.push_str(part);
            pending.push(' ');
            continue;
        }
        let line = std::mem::take(&mut pending) + trimmed;
        if line.starts_with('[') && line.ends_with(']') {
            section = line;
        } else if let Some((key, value)) = line.split_once('=') {
            lines.push(Line {
                section: section.clone(),
                key: key.trim().into(),
                value: value.trim().into(),
            });
        }
    }
    lines
}

/// The variable names of an `Environment=` value, split as systemd splits its words.
fn variables(value: &str) -> Vec<String> {
    let mut words = vec![String::new()];
    let mut quote = None;
    for c in value.chars() {
        match (quote, c) {
            (Some(open), c) if c == open => quote = None,
            (None, '"' | '\'') => quote = Some(c),
            (None, c) if c.is_whitespace() => words.push(String::new()),
            (_, c) => words.last_mut().expect("one word").push(c),
        }
    }
    words
        .iter()
        .filter_map(|word| word.split_once('='))
        .map(|(name, _)| name)
        .filter(|name| {
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
        .map(str::to_owned)
        .collect()
}

/// Commands a drop-in replaces as a whole list, after an empty assignment.
fn command(key: &str) -> bool {
    matches!(key, "ExecStart" | "ExecStartPre" | "ExecStartPost")
}

/// Settings a drop-in adds to or overrides without touching the unit file.
fn expressible(line: &Line) -> bool {
    line.section == "[Service]"
        && (command(&line.key)
            || line.key.starts_with("Limit")
            || matches!(
                line.key.as_str(),
                "Environment"
                    | "EnvironmentFile"
                    | "WorkingDirectory"
                    | "MemoryMax"
                    | "MemoryHigh"
                    | "CPUQuota"
                    | "CPUWeight"
                    | "TasksMax"
                    | "TimeoutStartSec"
                    | "TimeoutStopSec"
                    | "RuntimeMaxSec"
                    | "Nice"
            ))
}

/// Whether the added lines override a release line this computer no longer has.
fn covered(removed: &Line, added: &[Line]) -> bool {
    let same = || {
        added
            .iter()
            .filter(|line| line.section == removed.section && line.key == removed.key)
    };
    match removed.key.as_str() {
        "EnvironmentFile" => false,
        "Environment" => {
            let set: Vec<_> = same().flat_map(|line| variables(&line.value)).collect();
            variables(&removed.value)
                .iter()
                .all(|name| set.contains(name))
        }
        _ => expressible(removed) && same().next().is_some(),
    }
}

/// Name each line by its key, and an environment line by its variables.
fn names<'a>(lines: impl IntoIterator<Item = &'a Line>) -> Vec<String> {
    let mut names = Vec::new();
    for line in lines {
        let found = match line.key.as_str() {
            "Environment" => variables(&line.value)
                .iter()
                .map(|name| format!("Environment {name}"))
                .collect(),
            _ => Vec::new(),
        };
        // A malformed line could carry a value before its `=`, so only a plain key is printed.
        let plain = line.key.bytes().all(|byte| byte.is_ascii_alphanumeric());
        let found = if !found.is_empty() {
            found
        } else if plain {
            vec![line.key.clone()]
        } else {
            vec!["an unreadable line".into()]
        };
        for name in found {
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

/// The names of environment lines and another program that only the installed file has.
pub(crate) fn site_only(installed: &str, shipped: &str) -> Vec<String> {
    let shipped = parse(shipped);
    let program = |line: &Line| line.value.split_whitespace().next().map(str::to_owned);
    let added = without(&parse(installed), &shipped);
    names(added.iter().filter(|line| {
        match line.key.as_str() {
            "Environment" | "EnvironmentFile" => true,
            "ExecStart" => !shipped
                .iter()
                .any(|other| other.key == line.key && program(other) == program(line)),
            _ => false,
        }
    }))
}

/// What to do with a unit file that differs from the release that installed it.
enum Judgement {
    Replace,
    DropIn { body: String, names: Vec<String> },
    Keep(Vec<String>),
}

fn without(lines: &[Line], others: &[Line]) -> Vec<Line> {
    let mut others = others.to_vec();
    lines
        .iter()
        .filter(
            |line| match others.iter().position(|other| other == *line) {
                Some(index) => {
                    others.remove(index);
                    false
                }
                None => true,
            },
        )
        .cloned()
        .collect()
}

fn judge(installed: &str, previous: &str) -> Judgement {
    let installed = parse(installed);
    let previous = parse(previous);
    let added = without(&installed, &previous);
    let removed = without(&previous, &installed);
    if added.is_empty() && removed.is_empty() {
        return Judgement::Replace;
    }
    if !added.iter().all(expressible) || !removed.iter().all(|line| covered(line, &added)) {
        return Judgement::Keep(names(added.iter().chain(&removed)));
    }
    let mut body = String::from("[Service]\n");
    for line in added.iter().filter(|line| !command(&line.key)) {
        body.push_str(&format!("{}={}\n", line.key, line.value));
    }
    for key in ["ExecStartPre", "ExecStart", "ExecStartPost"] {
        if added.iter().any(|line| line.key == key) {
            body.push_str(&format!("{key}=\n"));
            for line in installed
                .iter()
                .filter(|line| line.section == "[Service]" && line.key == key)
            {
                body.push_str(&format!("{key}={}\n", line.value));
            }
        }
    }
    Judgement::DropIn {
        body,
        names: names(&added),
    }
}

/// The release revision this computer last activated, from the newer of its two release profiles.
fn previous_release(home: &Path) -> Option<String> {
    let state = state_path(home);
    [false, true]
        .into_iter()
        .filter_map(|keeper| {
            let stamp = stamp_path(&state, keeper);
            let written = fs::metadata(stamp.with_extension("json"))
                .and_then(|metadata| metadata.modified())
                .ok()?;
            let receipt = ReleaseReceipt::read(&stamp).ok()?;
            Some((written, receipt.activated_head().to_owned()))
        })
        .max()
        .map(|(_, head)| head)
}

/// Every content the release history has shipped at one source path, newest first.
fn shipped(repo: &Path, head: &str, source: &str) -> io::Result<Vec<Vec<u8>>> {
    let mut versions = Vec::new();
    for commit in git(repo, &["log", "--format=%H", head, "--", source])?.lines() {
        if let Some(bytes) = committed_blob(repo, commit, source)? {
            versions.push(bytes);
        }
    }
    Ok(versions)
}

/// The writes, kept files and messages one plan collects for hand-changed units.
#[derive(Default)]
pub(super) struct SiteLines {
    /// Unit file names left as they are, with the reason recorded in the receipt.
    pub(super) kept: BTreeMap<String, String>,
    /// Drop-in files that carry this computer's lines.
    pub(super) drop_ins: BTreeMap<PathBuf, Vec<u8>>,
    pub(super) notes: Vec<String>,
    /// Members whose copy was asked for by name.
    pub(super) explicit: BTreeSet<String>,
}

impl SiteLines {
    /// Record the unit files this computer keeps as not installed by the release.
    pub(super) fn apply(&self, records: &mut UnitRecords) {
        for family in records.values_mut() {
            for (name, record) in family {
                if let Some(reason) = self.kept.get(name) {
                    *record = UnitRecord::skipped(reason);
                    record.explicit_copy_requested = self.explicit.contains(name);
                }
            }
        }
    }

    /// Decide whether the release file may replace `target`, preparing a drop-in if it must.
    pub(super) fn admit(
        &mut self,
        repo: &Path,
        home: &Path,
        head: &str,
        source: &str,
        release: &[u8],
        target: &Path,
    ) -> io::Result<bool> {
        if !fs::symlink_metadata(target).is_ok_and(|metadata| metadata.is_file()) {
            return Ok(true);
        }
        let installed = fs::read(target)?;
        if installed == release {
            return Ok(true);
        }
        let versions = shipped(repo, head, source)?;
        if versions.contains(&installed) {
            return Ok(true);
        }
        let name = target
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| io::Error::other("invalid unit path"))?;
        let Ok(text) = String::from_utf8(installed) else {
            self.keep(name, &["content that is not text".into()]);
            return Ok(false);
        };
        let previous = previous_release(home)
            .and_then(|head| committed_blob(repo, &head, source).ok().flatten());
        // Without a receipt, the shipped version nearest to the file is its origin.
        let previous = previous.or_else(|| {
            let changes = |bytes: &Vec<u8>| {
                let installed = parse(&text);
                let shipped = parse(&String::from_utf8_lossy(bytes));
                without(&installed, &shipped).len() + without(&shipped, &installed).len()
            };
            versions.iter().min_by_key(|bytes| changes(bytes)).cloned()
        });
        let previous = String::from_utf8_lossy(previous.as_deref().unwrap_or(release)).into_owned();
        match judge(&text, &previous) {
            Judgement::Replace => Ok(true),
            Judgement::DropIn { body, names } => {
                let path = target.with_file_name(format!("{name}.d")).join(DROP_IN);
                let mut contents = match fs::read(&path) {
                    Ok(bytes) => bytes,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
                    Err(error) => return Err(error),
                };
                contents.extend_from_slice(body.as_bytes());
                self.drop_ins.insert(path, contents);
                self.notes.push(format!(
                    "KEPT {name}: {} moved into {name}.d/{DROP_IN}",
                    names.join(", ")
                ));
                Ok(true)
            }
            Judgement::Keep(names) => {
                self.keep(name, &names);
                Ok(false)
            }
        }
    }

    fn keep(&mut self, name: &str, names: &[String]) {
        let names = names.join(", ");
        self.notes.push(format!(
            "NOT INSTALLED {name}: this computer changed {names}; the file is left as it is"
        ));
        self.kept.insert(
            name.into(),
            format!("{KEPT}: this computer changed {names}"),
        );
    }
}

/// The unit files an earlier install left as this computer has them.
pub(super) fn held(records: &UnitRecords) -> BTreeMap<String, String> {
    records
        .values()
        .flatten()
        .filter_map(|(name, record)| {
            let reason = record.skipped.as_ref()?;
            (reason.starts_with(KEPT) || reason.starts_with(super::unit_check::FAILED))
                .then(|| (name.clone(), reason.clone()))
        })
        .collect()
}

/// Queue one unit file unless this computer changed it in a way only it can keep.
pub(super) fn queue_unit(
    (site, writes): (&mut SiteLines, &mut BTreeMap<PathBuf, Vec<u8>>),
    repo: &Path,
    release: &ReleaseStamp,
    home: &Path,
    source: &str,
    bytes: Vec<u8>,
    target: PathBuf,
) -> io::Result<()> {
    let kept = target
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| site.kept.contains_key(name));
    if !kept && site.admit(repo, home, &release.head, source, &bytes, &target)? {
        queue_file(bytes, target, writes)?;
    }
    Ok(())
}
