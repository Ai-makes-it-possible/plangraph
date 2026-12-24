//! `settings.json`, published beside the page: every listed setting with its value, its source
//! and whether the running service uses it. It reads only and changes no setting.
use chrono::{DateTime, Utc};
use list::{Entry, Format, List, Source};
use pg_worker_core::private_words::PrivateWords;
use running::{Report, Services};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
};

mod command;
mod compare;
mod defaults;
mod hide;
mod list;
mod read;
mod running;
pub use command::run;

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

#[derive(Debug, Serialize)]
struct Row {
    id: String,
    subject: String,
    name: String,
    value: Option<String>,
    default: Option<String>,
    hidden: bool,
    file: String,
    line: Option<usize>,
    hosts: String,
    projects: String,
    in_force: &'static str,
    running: Option<String>,
    reason: Option<String>,
    answered_at: Option<String>,
}

impl Row {
    /// Take what the service said.
    fn report(&mut self, report: Report) {
        match report {
            Ok((value, at)) => {
                self.running = Some(value);
                self.answered_at = Some(at);
            }
            Err((reason, at)) => {
                self.reason = Some(reason);
                self.answered_at = at;
            }
        }
    }

    /// Apply the mask of private words and secrets.
    fn mask(&mut self, words: &PrivateWords) {
        // Every field is named, so that a new one cannot pass unmasked by omission.
        let Row {
            id,
            subject,
            name,
            value,
            default,
            hidden: _,
            file,
            line: _,
            hosts,
            projects,
            in_force: _,
            running,
            reason,
            answered_at: _,
        } = self;
        for text in [id, subject, name, file, hosts, projects] {
            *text = words.mask(text);
        }
        for text in [value, default, running, reason].into_iter().flatten() {
            *text = words.mask(text);
        }
    }

    /// Leave out every text that may not be published.
    fn hide(&mut self, always: bool) {
        let texts = [&self.value, &self.default, &self.running];
        self.hidden = always
            || texts
                .iter()
                .any(|text| text.as_deref().is_some_and(hide::private));
        if self.hidden {
            for text in [&mut self.value, &mut self.default, &mut self.running] {
                if text.is_some() {
                    *text = Some(hide::HIDDEN.into());
                }
            }
        }
    }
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
    let services = Services::new(
        inputs.env,
        inputs.agents,
        inputs.now,
        list.feeder_stale_seconds,
    );
    let mut rows = Vec::new();
    let mut faults = BTreeSet::new();
    for source in &list.source {
        if source.format == Format::Agents {
            computers(source, &services, &mut rows);
        } else if file_rows(source, inputs, &services, &mut rows).is_none() {
            faults.insert(format!("{}: could not be read", source.shown()));
        }
    }
    rows.iter_mut().for_each(|row| row.mask(inputs.words));
    number_repeats(&mut rows);
    remember(&mut rows, inputs.previous);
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
fn location(source: &Source, inputs: &Inputs) -> Option<PathBuf> {
    match &source.installed {
        Some(path) => {
            let home = inputs.env.get("HOME").filter(|home| !home.is_empty())?;
            Some(Path::new(home).join(path))
        }
        None => Some(inputs.tree.join(&source.file)),
    }
}

/// The rows of one file; `None` where it cannot be read. A computer's own file may be absent.
fn file_rows(
    source: &Source,
    inputs: &Inputs,
    services: &Services,
    rows: &mut Vec<Row>,
) -> Option<()> {
    let leaves = match location(source, inputs).map(fs::read_to_string) {
        Some(Ok(text)) => read::leaves(source, &text, false)?,
        Some(Err(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            source.installed.as_ref()?;
            Vec::new()
        }
        Some(Err(_)) => return None,
        None => Vec::new(),
    };
    let mut unnamed = 0;
    for leaf in &leaves {
        let Some(entry) = source.entry(&leaf.key) else {
            unnamed += 1;
            rows.push(unlisted(source, leaf, unnamed));
            continue;
        };
        if entry.not_a_setting.is_none() {
            let captured = entry.matches(&leaf.key)?;
            let value = Some(leaf.value.clone());
            rows.push(row(
                source, entry, &leaf.key, &captured, value, leaf.line, services,
            ));
        }
    }
    // A listed key that the file does not name still has its default.
    for entry in &source.setting {
        let key: Vec<String> = entry.key.split('.').map(str::to_owned).collect();
        let named = entry.not_a_setting.is_none() && !entry.key.contains('*');
        if named && !leaves.iter().any(|leaf| leaf.key == key) {
            rows.push(row(source, entry, &key, &[], None, None, services));
        }
    }
    Some(())
}

/// `{1}` and `{2}` stand for what the `*` of the key matched.
fn filled(template: &str, captured: &[&str]) -> String {
    captured
        .iter()
        .enumerate()
        .fold(template.to_owned(), |text, (index, part)| {
            text.replace(&format!("{{{}}}", index + 1), part)
        })
}

fn row(
    source: &Source,
    entry: &Entry,
    key: &[String],
    captured: &[&str],
    value: Option<String>,
    line: Option<usize>,
    services: &Services,
) -> Row {
    // A captured name may itself be private: a key is as public as its file.
    let captured: Vec<&str> = captured
        .iter()
        .map(|part| {
            if hide::private(part) {
                hide::HIDDEN
            } else {
                *part
            }
        })
        .collect();
    let words = |template: &str| filled(template, &captured);
    let id = key
        .iter()
        .map(|part| {
            if hide::private(part) {
                hide::HIDDEN
            } else {
                part
            }
        })
        .collect::<Vec<_>>()
        .join(".");
    let default = entry
        .default
        .clone()
        .or_else(|| defaults::of(&source.file, key));
    let mut row = Row {
        id: format!("{}#{id}", source.file),
        subject: entry.subject.clone().unwrap_or_default(),
        name: words(entry.name.as_deref().unwrap_or_default()),
        value,
        default,
        hidden: false,
        file: source.shown().to_owned(),
        line,
        hosts: words(entry.hosts.as_deref().unwrap_or(&source.hosts)),
        projects: words(entry.projects.as_deref().unwrap_or(&source.projects)),
        in_force: "unknown",
        running: None,
        reason: None,
        answered_at: None,
    };
    let running = entry.running.clone().unwrap_or_default();
    let host = running.host.as_deref().map(words);
    if let Some(pointer) = &running.feeder {
        row.report(services.feeder(pointer, host.as_deref()));
    } else if let (Some(property), Some(unit)) = (&running.systemd, &running.unit) {
        row.report(services.systemd(unit, property));
    } else if let Some(name) = &running.env {
        row.report(services.env(name, row.default.as_deref()));
    } else if running.places {
        row.report(services.places(host.as_deref().unwrap_or_default()));
    } else {
        row.reason = Some(UNREPORTED.into());
    }
    compare::judge(&mut row, running.systemd.as_deref(), services);
    row.hide(entry.hidden);
    row
}

/// A key the list does not name is shown without its value.
fn unlisted(source: &Source, leaf: &read::Leaf, number: usize) -> Row {
    let key = leaf.key.join(".");
    let key = if leaf.key.iter().any(|part| hide::private(part)) || hide::private(&key) {
        format!("{} {number}", hide::HIDDEN)
    } else {
        key
    };
    Row {
        id: format!("{}#{key}", source.file),
        subject: "Not in the list".into(),
        name: format!("Unlisted key {key}"),
        value: Some(hide::HIDDEN.into()),
        default: None,
        hidden: true,
        file: source.shown().to_owned(),
        line: leaf.line,
        hosts: source.hosts.clone(),
        projects: source.projects.clone(),
        in_force: "unknown",
        running: None,
        reason: Some(UNREPORTED.into()),
        answered_at: None,
    }
}

/// The rows that only the agent list gives: places and models per computer.
fn computers(source: &Source, services: &Services, rows: &mut Vec<Row>) {
    for (host, entry) in services.computers() {
        for kind in ["places", "writer_model", "reviewer_model"] {
            let key = [host.to_owned(), kind.to_owned()];
            let Some(setting) = source.entry(&key) else {
                continue;
            };
            let report = match kind {
                "places" => services.places(host),
                _ => models(entry, kind == "reviewer_model"),
            };
            let mut row = row(source, setting, &key, &[host], None, None, services);
            row.reason = None;
            row.report(report);
            row.in_force = if row.running.is_some() {
                "yes"
            } else {
                "unknown"
            };
            row.hide(setting.hidden);
            row.value.clone_from(&row.running);
            rows.push(row);
        }
    }
}

/// The models of the computer's writing or reviewing agents.
fn models(host: &Value, reviewing: bool) -> Report {
    let at = running::reached(host)?;
    let Some(agents) = host["agents"].as_array() else {
        return Err(("the computer did not report its agents".into(), Some(at)));
    };
    let models: BTreeSet<&str> = agents
        .iter()
        .filter(|agent| match agent["role"].as_str() {
            Some("review") => reviewing,
            Some("implement" | "writer" | "fix") => !reviewing,
            _ => false,
        })
        .filter_map(|agent| agent["model"].as_str())
        .collect();
    let value = if models.is_empty() {
        "none at work".into()
    } else {
        models.into_iter().collect::<Vec<_>>().join(", ")
    };
    Ok((value, at))
}

/// A service that is silent now keeps the time of its last answer.
fn remember(rows: &mut [Row], previous: Option<&[u8]>) {
    let Some(previous) = previous.and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok())
    else {
        return;
    };
    let answered: BTreeMap<&str, &str> = previous["settings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| Some((row["id"].as_str()?, row["answered_at"].as_str()?)))
        .collect();
    for row in rows.iter_mut().filter(|row| row.answered_at.is_none()) {
        row.answered_at = answered.get(row.id.as_str()).map(|&at| at.to_owned());
    }
}

/// The publisher's data file; `None` where the tree has no list. Why there is none otherwise.
pub(crate) fn published(
    tree: &Path,
    out: &Path,
    env: &BTreeMap<String, String>,
    found: &[(&str, Option<Vec<u8>>)],
) -> Result<Option<Vec<u8>>, &'static str> {
    let Some(words) = words(env) else {
        return match tree.join(list::PATH).exists() {
            true => Err(UNMASKED),
            false => Ok(None),
        };
    };
    let previous = fs::read(out.join("site/current").join(NAME)).ok();
    let agents = found
        .iter()
        .find_map(|(name, bytes)| bytes.as_deref().filter(|_| *name == "agents.json"));
    let document = document(&Inputs {
        tree,
        env,
        agents,
        previous: previous.as_deref(),
        now: Utc::now(),
        words: &words,
    });
    Ok(document.map(|document| document.to_string().into_bytes()))
}

/// Without a readable word list no release, served or kept, may hold settings: they were
/// masked with a list that may no longer be complete.
pub(crate) fn withdraw_unmasked(out: &Path, env: &BTreeMap<String, String>) -> io::Result<()> {
    if words(env).is_some() {
        return Ok(());
    }
    let releases = match fs::read_dir(out.join("site/releases")) {
        Ok(releases) => releases,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for release in releases {
        match fs::remove_file(release?.path().join(NAME)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
