//! `sessions.waiting`: a project with ready items and no writer for an hour, and a question of a
//! state file that nobody answers. What cannot be read is named, never counted as quiet.
use super::{Context, Observation};
use crate::oversight::finding::{Remind, Severity, Signal};
use crate::site::config::SiteConfig;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

mod inputs;
mod judge;
mod questions;

pub(in crate::oversight) const ID: &str = "sessions.waiting";
const HOUR: i64 = 3600;
/// A source has to fail this many readings in a row to be a finding of its own.
const UNREAD_PASSES: u32 = 2;

/// What the check keeps between its readings.
#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct Data {
    since: BTreeMap<String, i64>,
    /// Readings in a row that could not read a source.
    unreadable: BTreeMap<String, u32>,
    /// The first reading that saw each open question.
    asked: BTreeMap<String, i64>,
    /// Subjects this reading saw to be over.
    cleared: Vec<String>,
}

/// The findings that a reading ends although something else could not be read.
pub(in crate::oversight) fn absences(data: &Value) -> Vec<&str> {
    data["cleared"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

/// Read the Keeper, every computer and the state files, and judge them.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let site = SiteConfig::load(ctx.home)?;
    let prior: Data = serde_json::from_value(ctx.prior.clone()).unwrap_or_default();
    let mut unread = BTreeMap::new();
    let (work, computers) = inputs::read(ctx);
    let work = match work {
        Ok(work) => Some(work),
        Err(error) => {
            unread.insert("keeper".to_owned(), error);
            None
        }
    };
    let mut complete = true;
    let (mut writers, mut activity, mut notes) = (Vec::new(), Vec::new(), Vec::new());
    match computers {
        Ok(computers) => {
            for (name, answer) in computers {
                match answer {
                    Ok(census) => {
                        writers.extend(census.writers);
                        activity.extend(census.activity);
                        notes.extend(census.note.map(|note| format!("{name}: {note}")));
                    }
                    Err(error) => {
                        complete = false;
                        unread.insert(name, error);
                    }
                }
            }
        }
        Err(error) => {
            complete = false;
            unread.insert("host table".into(), error);
        }
    }
    let verdict = judge::judge(
        &judge::Readings {
            projects: &site.projects,
            work: work.as_ref(),
            writers: &writers,
            activity: &activity,
            complete,
            notes: &notes,
        },
        &prior.since,
        ctx.now,
    );
    let mut data = Data {
        since: verdict.since,
        cleared: verdict.cleared,
        ..Data::default()
    };
    // Projects that wait for a source that has to answer before they can be judged.
    let blocked: Vec<String> = match complete && work.is_some() {
        true => Vec::new(),
        false => data.since.keys().cloned().collect(),
    };
    let mut signals = verdict.signals;
    signals.extend(asked(ctx, &site, &prior, &mut data, &mut unread));
    signals.extend(unreadable(&prior, &mut data, &unread, &blocked));
    let blind = unread
        .iter()
        .map(|(name, error)| format!("{name} unreadable: {error}"))
        .collect::<Vec<_>>();
    Ok(Observation {
        signals,
        complete: blind.is_empty(),
        blind: (!blind.is_empty()).then(|| blind.join(" | ")),
        data: json!(data),
    })
}

/// Report the questions that are older than an hour and keep when each was first seen.
fn asked(
    ctx: &Context<'_>,
    site: &SiteConfig,
    prior: &Data,
    data: &mut Data,
    unread: &mut BTreeMap<String, String>,
) -> Vec<Signal> {
    let patterns = &site.sessions_waiting.state_files;
    if patterns.is_empty() {
        unread.insert("state files".into(), "none are configured".into());
    }
    let mut files = Vec::new();
    for pattern in patterns {
        match questions::expand_pattern(ctx, pattern) {
            Ok(found) => files.extend(found),
            Err(error) => {
                unread.insert(pattern.clone(), error);
            }
        }
    }
    let mut signals = Vec::new();
    let mut read = BTreeSet::new();
    let mut all_read = !patterns.is_empty() && !patterns.iter().any(|p| unread.contains_key(p));
    for file in files {
        let name = file.display().to_string();
        let text = match questions::read(ctx, &file) {
            Ok(text) => text,
            Err(error) => {
                all_read = false;
                unread.insert(name, error);
                continue;
            }
        };
        for question in questions::parse(&text) {
            let hash = format!("{:x}", Sha256::digest(question.text.as_bytes()));
            let subject = format!("question:{name}:{}", &hash[..12]);
            let first = prior.asked.get(&subject).copied().unwrap_or(ctx.now);
            data.asked.insert(subject.clone(), first);
            let at = question.stamp.unwrap_or(first);
            if ctx.now.saturating_sub(at) < HOUR {
                continue;
            }
            let summary = format!(
                "unanswered question at {name}:{} since {}: {}",
                question.line,
                judge::stamp(at),
                question.text
            );
            let mut signal = Signal::new(&subject, Severity::Urgent, &summary);
            signal.remind = Some(Remind::Full);
            signal.evidence = json!({"file":name,"line":question.line,"asked":judge::stamp(at)});
            signals.push(signal);
        }
        read.insert(name);
    }
    for (subject, first) in &prior.asked {
        if data.asked.contains_key(subject) {
            continue;
        }
        let gone = all_read
            || read
                .iter()
                .any(|name| subject.starts_with(&format!("question:{name}:")));
        match gone {
            true => data.cleared.push(subject.clone()),
            // Its file may be one that could not be read: it keeps its age.
            false => {
                data.asked.insert(subject.clone(), *first);
            }
        }
    }
    signals
}

/// A source that failed twice in a row is a finding that goes out like the others.
fn unreadable(
    prior: &Data,
    data: &mut Data,
    unread: &BTreeMap<String, String>,
    blocked: &[String],
) -> Vec<Signal> {
    let mut signals = Vec::new();
    for (name, error) in unread {
        let passes = prior
            .unreadable
            .get(name)
            .copied()
            .unwrap_or(0)
            .saturating_add(1);
        data.unreadable.insert(name.clone(), passes);
        if passes < UNREAD_PASSES {
            continue;
        }
        let waiting = match blocked.is_empty() {
            true => String::new(),
            false => format!("; not judged: {}", blocked.join(", ")),
        };
        let error = pg_worker_core::redact::redact(error);
        let summary = format!("cannot read {name}{waiting} ({error})");
        let subject = format!("unreadable:{name}");
        let mut signal = Signal::new(&subject, Severity::Urgent, &summary);
        signal.remind = Some(Remind::Hourly);
        signal.evidence = json!({"source":name,"reason":error,"readings":passes});
        signals.push(signal);
    }
    let back = prior
        .unreadable
        .keys()
        .filter(|name| !unread.contains_key(*name));
    data.cleared
        .extend(back.map(|name| format!("unreadable:{name}")));
    signals
}
