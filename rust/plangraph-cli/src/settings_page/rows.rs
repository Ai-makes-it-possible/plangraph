//! Rows that compare configured settings to observations of the running service.
use super::{
    compare, defaults, hide,
    list::{Entry, Source},
    read,
    running::{self, Report, Services},
    UNREPORTED,
};
use pg_worker_core::private_words::PrivateWords;
use serde::Serialize;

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
}

impl Row {
    /// Take what the service said.
    pub(super) fn report(&mut self, report: Report) {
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
    pub(super) fn hide(&mut self, always: bool) {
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
    } else if !entry.hidden {
        if let Some((report, seen)) = services.loaded(source, key) {
            row.report(report);
            row.seen_on = seen.map(|name| public(words, name));
            if let Some(value) = &row.running {
                row.in_force = if row.value.as_ref().or(row.default.as_ref()) == Some(value) {
                    "yes"
                } else {
                    "no"
                };
            }
            row.hide(false);
            return row;
        }
        row.reason = Some(UNREPORTED.into());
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
    }
}
