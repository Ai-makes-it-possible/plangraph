//! `settings.json`, published beside the page: every listed setting with its value, its source
//! and whether the running service uses it. It reads only and changes no setting.
use chrono::{DateTime, Utc};
use computer::Computer;
use list::{Format, List, Source};
use pg_worker_core::private_words::PrivateWords;
use running::Services;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
};

mod agent_rows;
mod command;
mod compare;
mod computer;
mod defaults;
pub(crate) use pg_worker_core::settings_report::list;
use pg_worker_core::settings_report::{hide, read};
mod loaded;
mod previous;
mod publication;
mod rows;
mod running;
use agent_rows::computers;
pub use command::run;
use previous::{lost, previous_rows, remember};
pub(crate) use publication::{protect_published, published};
use rows::{public, row, unlisted, Row};

const UNREPORTED: &str = "no running service reports this value";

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
        &list,
        names,
        inputs.words,
    );
    let previous = previous_rows(inputs.previous);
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
        } else if file_rows(source, inputs, &computer, &services, &mut rows).is_none() {
            faults.insert(format!("{}: could not be read", source.shown()));
            let reason = "the file could not be read";
            lost(&previous, source, reason, inputs.words, &mut rows);
        }
    }
    rows.iter_mut().for_each(|row| row.mask(inputs.words));
    number_repeats(&mut rows);
    remember(&mut rows, &previous);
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
    computer: &Computer,
    services: &Services,
    rows: &mut Vec<Row>,
) -> Option<()> {
    let leaves = match location(source, inputs, computer).map(fs::read_to_string) {
        Some(Ok(text)) => read::leaves(source, &text, false)?,
        Some(Err(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            if source.installed.is_none() && !source.profile {
                return None;
            }
            Vec::new()
        }
        Some(Err(_)) => return None,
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
                key,
                &captured,
                Some(leaf),
                services,
                words,
            ));
        }
    }
    // A listed key that the file does not name still has its default.
    for entry in &source.setting {
        let key: Vec<String> = entry.key.split('.').map(str::to_owned).collect();
        let named = entry.not_a_setting.is_none() && !entry.key.contains('*');
        if named && !leaves.iter().any(|leaf| leaf.key == key) {
            rows.push(row(source, entry, &key, &[], None, services, inputs.words));
        }
    }
    Some(())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "settings_page/tests/loaded.rs"]
mod loaded_tests;
