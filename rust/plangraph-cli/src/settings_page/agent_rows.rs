//! Settings derived from the agent inventory.
use super::{
    list::Source,
    public, row,
    running::{self, Report, Services},
    Row,
};
use pg_worker_core::private_words::PrivateWords;
use serde_json::Value;
use std::collections::BTreeSet;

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
