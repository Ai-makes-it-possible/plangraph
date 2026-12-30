//! `settings.json`, published beside the page: every listed setting with its value, its source
//! and whether the running service uses it. It reads only and changes no setting.
use chrono::{DateTime, Utc};
use computer::Computer;
use list::{Format, List, Source};
use pg_worker_core::private_words::PrivateWords;
use pg_worker_core::settings_receipt::REGISTRY;
use previous::{lost, previous_rows, registry_rows, remember, PriorLimit};
use registry::Registry;
use rows::{computers, public, row, unlisted, Row};
use running::Services;
use serde_json::{json, Value};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
};

mod command;
mod compare;
mod computer;
mod defaults;
mod hide;
pub(crate) mod list;
mod previous;
mod read;
mod registry;
mod rows;
mod running;
pub use command::run;
pub(crate) use registry::strip_inventory;

const UNREPORTED: &str = "no running service reports this value";
const UNMASKED: &str = "the private word list cannot be read";
const NAME: &str = "settings.json";

/// What one document is made from.
pub struct Inputs<'a> {
    /// The repository files.
    pub tree: &'a Path,
    /// The publisher's environment; `HOME` holds the computer's own files.
    pub env: &'a BTreeMap<String, String>,
    /// The agent list as published.
    pub agents: Option<&'a [u8]>,
    /// The document published before, for the time of a silent service's last answer.
    pub previous: Option<&'a [u8]>,
    pub now: DateTime<Utc>,
    /// The mask of the published agent list; without one there is no document.
    pub words: &'a PrivateWords,
}

/// The mask of a program with these variables; `None` where its word list cannot be read.
pub fn words(env: &BTreeMap<String, String>) -> Option<PrivateWords> {
    let get = |name: &str| env.get(name).map(OsStr::new);
    let home = get("HOME").filter(|home| !home.is_empty()).map(Path::new);
    let named = get("PLANGRAPH_SCRUB_WORDS");
    PrivateWords::read(&PrivateWords::path(named, home, get("XDG_CONFIG_HOME"))?)
}

/// The document, or `None` where the tree has no list.
pub fn document(inputs: &Inputs) -> Option<Value> {
    document_with_inventory(inputs, inputs.agents)
}

/// Build a masked document from the catalogue and the publisher's private readings.
fn document_with_inventory(inputs: &Inputs, private_inventory: Option<&[u8]>) -> Option<Value> {
    let list = match List::load(inputs.tree) {
        Ok(list) => list?,
        Err(fault) => {
            return Some(json!({"schema":1,"generated_at":running::stamp(inputs.now),
                "settings":[],"faults":[inputs.words.mask(&fault)]}))
        }
    };
    let computer = Computer::read(inputs.env);
    let home = inputs.env.get("HOME").map_or("", String::as_str);
    let policy = inputs.tree.join("deploy/feeder/policy.toml");
    let names = crate::feeder::names_policy(&policy, Path::new(home));
    let services = Services::new(
        inputs.env,
        computer.shown().to_owned(),
        inputs.agents,
        inputs.now,
        list.feeder_stale_seconds,
        list.agents_stale_seconds,
        names,
    );
    let registry = Registry::read(
        private_inventory,
        inputs.now,
        list.agents_stale_seconds,
        computer.admission.as_ref(),
    );
    let previous = previous_rows(inputs.previous);
    let prior_limits = registry_rows(&previous, computer.admission.as_ref());
    let mut rows = Vec::new();
    let mut faults = BTreeSet::new();
    for listed in &list.source {
        let source = &*computer.resolve(listed, inputs);
        if source.format == Format::Agents {
            if services.listed() {
                computers(source, &services, inputs.words, &mut rows);
            } else {
                let reason = "no agent list was published";
                lost(&previous, source, reason, inputs.words, &mut rows);
            }
        } else {
            let contents =
                location(source, inputs, &computer).map(|path| computer.read_text(&path));
            let other_registry = (source.file == REGISTRY
                && registry.validated
                && !contents
                    .as_ref()
                    .and_then(|text| text.as_deref().ok())
                    .is_some_and(|text| computer.admitted_text(text)))
            .then(|| {
                Registry::read(
                    private_inventory,
                    inputs.now,
                    list.agents_stale_seconds,
                    None,
                )
            });
            let registry = other_registry.as_ref().unwrap_or(&registry);
            let leaves = file_rows(source, inputs, &services, registry, contents, &mut rows);
            report_only_rows(
                source,
                inputs,
                &services,
                registry,
                leaves.as_deref(),
                &prior_limits,
                &mut rows,
            );
            if leaves.is_none() {
                faults.insert(format!("{}: could not be read", source.shown()));
                let reason = "the file could not be read";
                lost(&previous, source, reason, inputs.words, &mut rows);
            }
        }
    }
    rows.iter_mut().for_each(|row| row.mask(inputs.words));
    number_repeats(&mut rows);
    remember(&mut rows, &previous, &prior_limits);
    let faults: Vec<String> = faults.iter().map(|f| inputs.words.mask(f)).collect();
    Some(json!({"schema":1,"generated_at":running::stamp(inputs.now),
        "settings":rows,"faults":faults}))
}

/// Rows whose names were masked may share an id; the page needs each to be its own.
fn number_repeats(rows: &mut [Row]) {
    let mut seen = BTreeMap::<String, usize>::new();
    for row in rows {
        let count = seen.entry(row.id.clone()).or_default();
        *count += 1;
        if *count > 1 {
            row.id = format!("{} ({count})", row.id);
        }
    }
}

/// The file the values are read from, or `None` for a computer's file without a home.
fn location(source: &Source, inputs: &Inputs, computer: &Computer) -> Option<PathBuf> {
    if source.profile {
        return computer.profile(inputs.tree);
    }
    let Some(path) = &source.installed else {
        return Some(inputs.tree.join(&source.file));
    };
    // As the service that uses the file finds it.
    let get = |name: &str| inputs.env.get(name).filter(|value| !value.is_empty());
    if let Some(named) = source.named_by.as_deref().and_then(get) {
        return Some(named.into());
    }
    let below = path.strip_prefix(".config/").filter(|_| source.xdg);
    if let (Some(below), Some(config)) = (below, get("XDG_CONFIG_HOME")) {
        return Some(Path::new(config).join(below));
    }
    Some(Path::new(get("HOME")?).join(path))
}

/// The rows of one file; `None` where it cannot be read. A computer's own file may be absent.
fn file_rows(
    source: &Source,
    inputs: &Inputs,
    services: &Services,
    registry: &Registry,
    contents: Option<Result<Cow<'_, str>, io::ErrorKind>>,
    rows: &mut Vec<Row>,
) -> Option<Vec<read::Leaf>> {
    let leaves = match contents {
        Some(Ok(text)) => read::leaves(source, &text, false)?,
        Some(Err(io::ErrorKind::NotFound)) => {
            if source.file == REGISTRY || (source.installed.is_none() && !source.profile) {
                return None;
            }
            Vec::new()
        }
        Some(Err(_)) => return None,
        None if source.file == REGISTRY => return None,
        None => Vec::new(),
    };
    let mut unnamed = 0;
    for leaf in &leaves {
        let Some(entry) = source.entry(&leaf.key) else {
            unnamed += 1;
            rows.push(unlisted(source, leaf, unnamed, inputs.words));
            continue;
        };
        if entry.not_a_setting.is_none() {
            let captured = entry.matches(&leaf.key)?;
            let (key, words) = (&leaf.key, inputs.words);
            rows.push(row(
                source,
                entry,
                (key, &captured),
                Some(leaf),
                services,
                words,
                Some(registry),
            ));
        }
    }
    // A listed key that the file does not name still has its default.
    for entry in &source.setting {
        let key: Vec<String> = entry.key.split('.').map(str::to_owned).collect();
        let named = entry.not_a_setting.is_none() && !entry.key.contains('*');
        let retired = registry.validated
            && entry.default.is_none()
            && entry.uses_registry_receipt(&source.file, &key);
        if named && !retired && !leaves.iter().any(|leaf| leaf.key == key) {
            rows.push(row(
                source,
                entry,
                (&key, &[]),
                None,
                services,
                inputs.words,
                Some(registry),
            ));
        }
    }
    Some(leaves)
}

/// The publisher's data file; `None` where the tree has no list. Why there is none otherwise.
pub(crate) fn published(
    tree: &Path,
    out: &Path,
    env: &BTreeMap<String, String>,
    agents: Option<&[u8]>,
    private_inventory: Option<&[u8]>,
) -> Result<Option<Vec<u8>>, &'static str> {
    let Some(words) = words(env) else {
        // The list may have been readable when this publication began.
        withdraw(out)
            .map_err(|_| "the settings kept by earlier releases could not be withdrawn")?;
        return match tree.join(list::PATH).exists() {
            true => Err(UNMASKED),
            false => Ok(None),
        };
    };
    let previous = fs::read(out.join("site/current").join(NAME)).ok();
    let document = document_with_inventory(
        &Inputs {
            tree,
            env,
            agents,
            previous: previous.as_deref(),
            now: Utc::now(),
            words: &words,
        },
        private_inventory,
    );
    Ok(document.map(|document| document.to_string().into_bytes()))
}

/// Without a readable word list no release, served or kept, may hold settings: they were
/// masked with a list that may no longer be complete.
pub(crate) fn withdraw_unmasked(out: &Path, env: &BTreeMap<String, String>) -> io::Result<()> {
    if words(env).is_some() {
        return Ok(());
    }
    withdraw(out)
}

/// Remove the settings of every release folder. A link may lead into a folder that is not the
/// publisher's, so none is followed.
fn withdraw(out: &Path) -> io::Result<()> {
    let site = out.join("site");
    for folder in [&site, &site.join("releases")] {
        match fs::symlink_metadata(folder) {
            Ok(found) if found.is_dir() => {}
            Ok(_) => return Err(io::Error::other("a release path is not a real folder")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        }
    }
    for release in fs::read_dir(site.join("releases"))? {
        let release = release?;
        if !release.file_type()?.is_dir() {
            continue;
        }
        match fs::remove_file(release.path().join(NAME)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;

/// Keep catalogued readings and unambiguous prior registry rows if their file keys are absent.
fn report_only_rows(
    source: &Source,
    inputs: &Inputs,
    services: &Services,
    registry: &Registry,
    leaves: Option<&[read::Leaf]>,
    prior_limits: &BTreeMap<String, PriorLimit<'_>>,
    rows: &mut Vec<Row>,
) {
    if source.file != REGISTRY {
        return;
    }
    let present: BTreeSet<_> = leaves
        .into_iter()
        .flatten()
        .map(|leaf| leaf.key.as_slice())
        .collect();
    let prior = prior_limits
        .values()
        .filter(|_| !registry.validated || leaves.is_none());
    let known: BTreeSet<_> = registry
        .keys()
        .chain(prior.map(|limit| limit.key.as_slice()))
        .collect();
    for key in known.difference(&present).copied() {
        if let Some(entry) = source.entry(key).filter(|entry| {
            entry.not_a_setting.is_none() && entry.uses_registry_receipt(&source.file, key)
        }) {
            if leaves.is_some() && !entry.key.contains('*') {
                continue;
            }
            if let Some(captured) = entry.matches(key) {
                let mut limit = row(
                    source,
                    entry,
                    (key, &captured),
                    None,
                    services,
                    inputs.words,
                    Some(registry),
                );
                if leaves.is_none() {
                    limit.registry_unknown("the file could not be read");
                }
                rows.push(limit);
            }
        }
    }
}
