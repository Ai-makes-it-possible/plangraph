//! `settings.json`, published beside the page: every listed setting with its value, its source
//! and whether the running service uses it. It reads only and changes no setting.
use chrono::{DateTime, Utc};
use computer::Computer;
use list::{Entry, Format, List, Source};
use pg_worker_core::private_words::{PrivateWords, MASK};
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
mod computer;
mod defaults;
mod hide;
pub(crate) mod list;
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
    /// The computer whose service said `running`: `in_force` holds for that one.
    seen_on: Option<String>,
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
            seen_on,
        } = self;
        for text in [id, subject, name, file, hosts, projects] {
            *text = words.mask(text);
        }
        for text in [value, default, running].into_iter().flatten() {
            *text = mask_list(words, text);
        }
        for text in [reason, seen_on].into_iter().flatten() {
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

/// A list is masked name by name, so that a word anchored to a whole name finds each.
fn mask_list(words: &PrivateWords, text: &str) -> String {
    let masked: Vec<String> = text
        .split("; ")
        .map(|part| {
            let names: Vec<String> = part.split(", ").map(|name| words.mask(name)).collect();
            names.join(", ")
        })
        .collect();
    words.mask(&masked.join("; "))
}

/// A name as a label or an id may hold it: a computer or a project may itself be private.
fn public(words: &PrivateWords, name: &str) -> String {
    if hide::private(name) {
        hide::HIDDEN.into()
    } else {
        words.mask(name)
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

/// `{1}` and `{2}` stand for what the `*` of the key matched.
fn filled(template: &str, captured: &[&str]) -> String {
    captured
        .iter()
        .enumerate()
        .fold(template.to_owned(), |text, (index, part)| {
            text.replace(&format!("{{{}}}", index + 1), part)
        })
}

/// Build a setting row with the file value and any live report the catalogue names.
fn row(
    source: &Source,
    entry: &Entry,
    key: &[String],
    captured: &[&str],
    leaf: Option<&read::Leaf>,
    services: &Services,
    words: &PrivateWords,
) -> Row {
    // Masked before they are put into a text, where an anchored word would not find them.
    let shown: Vec<String> = captured.iter().map(|part| public(words, part)).collect();
    let shown: Vec<&str> = shown.iter().map(String::as_str).collect();
    let label = |template: &str| filled(template, &shown);
    let id: Vec<String> = key.iter().map(|part| public(words, part)).collect();
    let id = id.join(".");
    let default = entry
        .default
        .clone()
        .or_else(|| defaults::of(&source.file, key));
    let shown_value = |value: &str| {
        if entry.presence_only {
            running::presence(Some(value)).into()
        } else {
            value.to_owned()
        }
    };
    let mut row = Row {
        id: format!("{}#{id}", source.file),
        subject: entry.subject.clone().unwrap_or_default(),
        name: label(entry.name.as_deref().unwrap_or_default()),
        value: leaf.map(|leaf| shown_value(&leaf.value)),
        default: default.as_deref().map(shown_value),
        hidden: false,
        file: source.shown().to_owned(),
        line: leaf.and_then(|leaf| leaf.line),
        hosts: label(entry.hosts.as_deref().unwrap_or(&source.hosts)),
        projects: label(entry.projects.as_deref().unwrap_or(&source.projects)),
        in_force: "unknown",
        running: None,
        reason: None,
        answered_at: None,
        seen_on: None,
    };
    let running = entry.running.clone().unwrap_or_default();
    // Looked up under the name itself; what is shown of it is masked.
    let host = running.host.as_deref().map(|host| filled(host, captured));
    if let Some(pointer) = &running.feeder {
        row.report(match running.starts {
            true => services.starts(pointer, host.as_deref()),
            false => services.feeder(pointer, host.as_deref()),
        });
    } else if let (Some(property), Some(unit)) = (&running.systemd, &running.unit) {
        row.report(services.systemd(unit, property));
    } else if let Some(name) = &running.env {
        row.report(services.env(name, default.as_deref(), entry.presence_only));
    } else if running.places {
        row.report(services.places(host.as_deref().unwrap_or_default()));
    } else {
        row.reason = Some(UNREPORTED.into());
    }
    if row.running.is_some() {
        let seen = if running.feeder.is_some() {
            services.feeder_host()
        } else if running.places {
            host.as_deref()
        } else {
            Some(services.here())
        };
        row.seen_on = seen.map(|seen| public(words, seen));
    }
    compare::judge(&mut row, running.systemd.as_deref(), services);
    row.hide(entry.hidden);
    row
}

/// A key the list does not name is shown without its value.
fn unlisted(source: &Source, leaf: &read::Leaf, number: usize, words: &PrivateWords) -> Row {
    let joined = leaf.key.join(".");
    let key = if leaf.key.iter().any(|part| hide::private(part)) || hide::private(&joined) {
        format!("{} {number}", hide::HIDDEN)
    } else {
        let parts: Vec<String> = leaf.key.iter().map(|part| words.mask(part)).collect();
        parts.join(".")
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
        seen_on: None,
    }
}

/// The rows that only the agent list gives: places and models per computer.
fn computers(source: &Source, services: &Services, words: &PrivateWords, rows: &mut Vec<Row>) {
    for (host, entry) in services.computers() {
        for kind in ["places", "writer_model", "reviewer_model"] {
            let key = [host.to_owned(), kind.to_owned()];
            let Some(setting) = source.entry(&key) else {
                continue;
            };
            let report = match kind {
                // Of this row's own computer: two may be masked to one name.
                "places" => services.places_of(entry),
                _ => models(entry, kind == "reviewer_model"),
            };
            let mut row = row(source, setting, &key, &[host], None, services, words);
            row.reason = None;
            row.report(report);
            row.seen_on = row.running.as_ref().map(|_| public(words, host));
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

/// The sources of the agent list that read records.
const RECORD_SOURCES: [&str; 5] = [
    "runs",
    "sessions",
    "claude-jobs",
    "opencode-lanes",
    "claude-roster",
];

/// The models of the computer's writing or reviewing agents. What the list cannot tell of them
/// is said beside the models it names, and nothing named with such a gap is no "none".
fn models(host: &Value, reviewing: bool) -> Report {
    let at = running::reached(host)?;
    let Some(agents) = host["agents"].as_array() else {
        return Err(("the computer did not report its agents".into(), Some(at)));
    };
    let mut models = BTreeSet::new();
    let (mut roleless, mut modelless, mut unproven) = (0, 0, 0);
    for agent in agents {
        let counted = match agent["role"].as_str() {
            Some("review") => reviewing,
            Some("implement" | "writer" | "fix") => !reviewing,
            Some(_) => false,
            None => {
                roleless += 1;
                false
            }
        };
        if counted && agent["state"] == "unknown" {
            unproven += 1;
        } else if counted {
            match agent["model"].as_str() {
                Some(model) => _ = models.insert(model),
                None => modelless += 1,
            }
        }
    }
    let counts = [
        (roleless, "without a role"),
        (modelless, "without a model"),
        (unproven, "not known to be running"),
    ];
    let mut gaps: Vec<String> = counts
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, what)| {
            let agents = if count == 1 { "agent" } else { "agents" };
            format!("{count} listed {agents} {what}")
        })
        .collect();
    let mut failed = host["failed_sources"].as_array().into_iter().flatten();
    // Missing record folders can be empty by design. A missing process table leaves a gap.
    let unread = |row: &Value| {
        row["source"] == "processes"
            || (row["reason"] != "missing"
                && RECORD_SOURCES.iter().any(|source| row["source"] == *source))
    };
    if failed.any(unread) {
        gaps.push("a part of the agent list could not be read".into());
    }
    let named = models.into_iter().collect::<Vec<_>>().join(", ");
    match (named.is_empty(), gaps.is_empty()) {
        (true, true) => Ok(("none at work".into(), at)),
        (true, false) => Err((gaps.join("; "), Some(at))),
        (false, true) => Ok((named, at)),
        (false, false) => Ok((format!("{named}; {}", gaps.join("; ")), at)),
    }
}

/// The rows of the document published before.
fn previous_rows(previous: Option<&[u8]>) -> Vec<Value> {
    previous
        .and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok())
        .and_then(|mut document| match document["settings"].take() {
            Value::Array(rows) => Some(rows),
            _ => None,
        })
        .unwrap_or_default()
}

/// A silent source keeps earlier rows as unknown and omits keys the catalogue now excludes.
fn lost(
    previous: &[Value],
    source: &Source,
    reason: &str,
    words: &PrivateWords,
    rows: &mut Vec<Row>,
) {
    let own = format!("{}#", source.file);
    let kept = previous.iter().filter_map(|row| {
        let text = |name: &str| row[name].as_str().map(str::to_owned);
        let id = text("id")?;
        let key: Vec<_> = id
            .strip_prefix(&own)?
            .split('.')
            .map(str::to_owned)
            .collect();
        if source
            .entry(&key)
            .is_some_and(|entry| entry.not_a_setting.is_some())
        {
            return None;
        }
        Some(Row {
            id,
            subject: text("subject")?,
            name: text("name")?,
            value: None,
            default: None,
            hidden: row["hidden"] == true,
            file: source.shown().to_owned(),
            line: None,
            hosts: text("hosts")?,
            projects: text("projects")?,
            in_force: "unknown",
            running: None,
            reason: Some(reason.into()),
            answered_at: None,
            seen_on: None,
        })
    });
    rows.extend(kept.map(|mut row| {
        mask_names(&mut row, &own, words);
        row
    }));
}

/// A kept row was labelled under the words of its day: a name they mask now is taken out of
/// every text that was made from it.
fn mask_names(row: &mut Row, own: &str, words: &PrivateWords) {
    let key = row.id.strip_prefix(own).unwrap_or_default().split('.');
    let names: Vec<String> = key
        .map(|part| part.split(" (").next().unwrap_or(part))
        .chain([row.hosts.as_str(), row.projects.as_str()])
        .filter(|name| !name.is_empty() && words.mask(name) != *name)
        .map(str::to_owned)
        .collect();
    for name in &names {
        let texts = [
            &mut row.id,
            &mut row.name,
            &mut row.file,
            &mut row.hosts,
            &mut row.projects,
        ];
        for text in texts {
            *text = text.replace(name.as_str(), MASK);
        }
    }
}

/// A service that is silent now keeps the time of its last answer.
fn remember(rows: &mut [Row], previous: &[Value]) {
    let answered: BTreeMap<&str, &str> = previous
        .iter()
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
        // The list may have been readable when this publication began.
        withdraw(out)
            .map_err(|_| "the settings kept by earlier releases could not be withdrawn")?;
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
