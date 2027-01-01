//! Settings rows from the catalogue and live reports.
use super::{
    compare, defaults, hide,
    list::{Entry, Source},
    read,
    running::{self, Report, Services},
    Registry, UNREPORTED,
};
use pg_worker_core::private_words::PrivateWords;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Debug, Serialize)]
pub(super) struct Row {
    pub(super) id: String,
    pub(super) subject: String,
    pub(super) name: String,
    pub(super) value: Option<String>,
    pub(super) default: Option<String>,
    pub(super) hidden: bool,
    pub(super) file: String,
    pub(super) line: Option<usize>,
    pub(super) hosts: String,
    pub(super) projects: String,
    pub(super) in_force: &'static str,
    pub(super) running: Option<String>,
    pub(super) reason: Option<String>,
    pub(super) answered_at: Option<String>,
    /// The computer whose service said `running`: `in_force` holds for that one.
    pub(super) seen_on: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) registry: bool,
    /// The retained answer time came from a service receipt.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) registry_answer: bool,
}

impl Row {
    /// Keep the time of the registry answer when its value cannot be used.
    pub(super) fn registry_unknown(&mut self, reason: &str) {
        self.in_force = "unknown";
        self.running = None;
        self.seen_on = None;
        self.reason = Some(reason.into());
    }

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
    pub(super) fn mask(&mut self, words: &PrivateWords) {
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
            registry: _,
            registry_answer: _,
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
pub(super) fn public(words: &PrivateWords, name: &str) -> String {
    if hide::private(name) {
        hide::HIDDEN.into()
    } else {
        words.mask(name)
    }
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
pub(super) fn row(
    source: &Source,
    entry: &Entry,
    (key, captured): (&[String], &[&str]),
    leaf: Option<&read::Leaf>,
    services: &Services,
    words: &PrivateWords,
    registry: Option<&Registry>,
) -> Row {
    let from_registry = entry.uses_registry_receipt(&source.file, key);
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
        registry: from_registry,
        registry_answer: false,
    };
    let running = entry.running.clone().unwrap_or_default();
    // Looked up under the name itself; what is shown of it is masked.
    let host = running.host.as_deref().map(|host| filled(host, captured));
    let mut loaded_on = None;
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
    } else if let Some((host, at, value)) = registry
        .filter(|_| from_registry)
        .and_then(|registry| registry.answer(&source.file, key))
    {
        row.answered_at = Some(at);
        row.registry_answer = true;
        if let Some(value) = value {
            row.running = Some(shown_value(&value.to_string()));
            loaded_on = Some(host);
            if registry.is_some_and(|registry| !registry.validated) {
                row.reason = Some("the admission registry could not be validated".into());
            } else if let Some(configured) = leaf.and_then(|leaf| leaf.unsigned) {
                row.in_force = if configured == value { "yes" } else { "no" };
            } else {
                row.reason = Some("the file has no unsigned integer for this limit".into());
            }
        } else {
            row.reason = Some("the computer's last registry answer is stale".into());
        }
    } else if from_registry {
        row.reason = Some("the admission service has not reported this limit".into());
    } else {
        row.reason = Some(UNREPORTED.into());
    }
    if row.running.is_some() {
        let seen = if running.feeder.is_some() {
            services.feeder_host()
        } else if running.places {
            host.as_deref()
        } else {
            loaded_on.or(Some(services.here()))
        };
        row.seen_on = seen.map(|seen| public(words, seen));
    }
    if !from_registry {
        compare::judge(&mut row, running.systemd.as_deref(), services);
    }
    row.hide(entry.hidden);
    row
}

/// A key the list does not name is shown without its value.
pub(super) fn unlisted(
    source: &Source,
    leaf: &read::Leaf,
    number: usize,
    words: &PrivateWords,
) -> Row {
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
        registry: false,
        registry_answer: false,
    }
}

/// The rows that only the agent list gives: places and models per computer.
pub(super) fn computers(
    source: &Source,
    services: &Services,
    words: &PrivateWords,
    rows: &mut Vec<Row>,
) {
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
            let mut row = row(
                source,
                setting,
                (&key, &[host]),
                None,
                services,
                words,
                None,
            );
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
