//! What a question or operator task must carry so that the owner can decide it without
//! asking back: options, a recommended default, what it blocks, a reference that opens and
//! whether its facts were read from the running system.
use super::decision_parts;
use chrono::{DateTime, Utc};
use regex::Regex;
use serde_json::Value;
use std::{collections::BTreeSet, sync::LazyLock};

/// The item kinds the rule covers.
pub(crate) const KINDS: [&str; 2] = ["question", "operator_task"];
/// A live reading older than this no longer says how the system is.
const LIVE_HOURS: i64 = 24;
/// The clock of the writer may be this far ahead of the Keeper's.
const SKEW_MINUTES: i64 = 2;
/// A reason is a sentence, so it has at least this many words.
const REASON_WORDS: usize = 3;

/// A question that meets the rule, shown with every refusal.
pub(crate) const EXAMPLE: &str = r#"choices: {"options":[{"id":"copy","label":"Copy tonight","consequence":"The new copy replaces the old one."},{"id":"wait","label":"Wait","consequence":"The old copy stays for one more week."}],"default":"wait","blocks":"plangraph:EXAMPLE","refs":["decision:D-1"]}
description, at its end:
Decision parts:
Live: no"#;

/// A reference the Keeper can try to open. The order is the order of the tries: cheap first.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Reference {
    Item(String),
    Decision(String),
    Document { repo: String, path: String },
    Pull { repo: String, number: u64 },
}

/// Compile one of the fixed patterns of this file.
fn pattern(text: &str) -> Regex {
    Regex::new(text).expect("fixed reference pattern")
}

/// Read one reference in the forms the owner page accepts (`ui/src/model/refs.ts`).
pub(crate) fn parse_reference(text: &str, project: &str) -> Option<Reference> {
    static DECISION: LazyLock<Regex> = LazyLock::new(|| pattern(r"^(?:decision:)?(D-[0-9]+)$"));
    static PULL: LazyLock<Regex> =
        LazyLock::new(|| pattern(r"^(?:pr:(?:([A-Za-z0-9](?-u:[\w.-])*)#|#)?|#)([0-9]+)$"));
    static DOCUMENT: LazyLock<Regex> = LazyLock::new(|| {
        pattern(r"^doc:(?:([A-Za-z0-9](?-u:[\w.-])*):)?((?-u:[\w.-])+(?:/(?-u:[\w.-])+)*)$")
    });
    static KEY: LazyLock<Regex> =
        LazyLock::new(|| pattern(r"^[a-z0-9][a-z0-9._-]*:[A-Za-z0-9](?-u:[\w.-])*$"));
    static ID: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[A-Za-z0-9](?-u:[\w.-])*$"));
    if let Some(found) = DECISION.captures(text) {
        return Some(Reference::Decision(found[1].to_owned()));
    }
    let repo = |name: Option<regex::Match<'_>>| name.map_or(project, |name| name.as_str()).into();
    if let Some(found) = PULL.captures(text) {
        return Some(Reference::Pull {
            repo: repo(found.get(1)),
            number: found[2].parse().ok()?,
        });
    }
    if let Some(found) = DOCUMENT.captures(text) {
        let path = &found[2];
        return (!path.split('/').any(|part| part == "." || part == "..")).then(|| {
            Reference::Document {
                repo: repo(found.get(1)),
                path: path.to_owned(),
            }
        });
    }
    if let Some(named) = text.strip_prefix("item:") {
        if KEY.is_match(named) {
            return Some(Reference::Item(named.to_owned()));
        }
        return ID
            .is_match(named)
            .then(|| Reference::Item(format!("{project}:{named}")));
    }
    let prefixed = ["decision:", "pr:", "doc:"]
        .iter()
        .any(|prefix| text.starts_with(prefix));
    (!prefixed && KEY.is_match(text)).then(|| Reference::Item(text.to_owned()))
}

/// The references of the question as the page takes them: `choices.refs` when it has any,
/// else the `Ref:` lines of the description. An entry is read as written; only a line is trimmed.
pub(crate) fn references(project: &str, description: &str, choices: &Value) -> BTreeSet<Reference> {
    let chosen = choices["refs"].as_array().filter(|refs| !refs.is_empty());
    let written: Vec<&str> = match chosen {
        Some(refs) => refs.iter().filter_map(Value::as_str).collect(),
        None => decision_parts::lines(description)
            .iter()
            .filter_map(|line| line.strip_prefix("Ref:"))
            .map(str::trim)
            .collect(),
    };
    written
        .into_iter()
        .filter_map(|text| parse_reference(text, project))
        .collect()
}

/// Whether the text is a sentence of its own.
fn is_reason(text: &str) -> bool {
    text.split_whitespace().count() >= REASON_WORDS
}

fn options_gap(choices: &Value) -> Option<String> {
    let options = choices["options"].as_array().map_or(&[][..], Vec::as_slice);
    if !(2..=4).contains(&options.len()) {
        return Some(format!(
            "options: 2 to 4 are needed in choices.options, there are {}",
            options.len()
        ));
    }
    // The id is what the caller typed, so the refusal names the place and not the text.
    let silent = options.iter().position(|option| {
        option["consequence"]
            .as_str()
            .is_none_or(|text| text.trim().is_empty())
    })?;
    Some(format!(
        "options: option {} does not say what it leads to (consequence)",
        silent + 1
    ))
}

fn default_gap(choices: &Value, lines: &[&str]) -> Option<String> {
    let chosen = choices["default"].as_str();
    let offered = choices["options"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|option| chosen.is_some() && option["id"].as_str() == chosen);
    let reason = decision_parts::only(lines, "No default:").is_some_and(is_reason);
    if offered || (matches!(chosen, None | Some("none")) && reason) {
        return None;
    }
    Some(
        "default: name one option id in choices.default, or leave it empty and add the line \
         'No default: <a whole sentence on what happens without an answer>' under 'Decision parts:'"
            .into(),
    )
}

fn blocks_gap(choices: &Value) -> Option<String> {
    let blocks = choices["blocks"].as_str().unwrap_or_default().trim();
    let (first, rest) = blocks
        .split_once(char::is_whitespace)
        .unwrap_or((blocks, ""));
    let nothing = first
        .trim_matches(|c: char| !c.is_alphanumeric())
        .eq_ignore_ascii_case("nothing");
    // The reason is what follows the word, so "Nothing is blocked." gives none.
    if !blocks.is_empty() && (!nothing || is_reason(rest)) {
        return None;
    }
    Some(
        "blocks: say in choices.blocks what waits for the answer, or 'nothing' with the reason"
            .into(),
    )
}

/// `now` is the moment of filing. Without it only the form of the line is judged.
fn live_gap(lines: &[&str], now: Option<DateTime<Utc>>) -> Option<String> {
    let live = decision_parts::only(lines, "Live:");
    if live == Some("no") {
        return None;
    }
    let read = live
        .and_then(|live| live.strip_prefix("read "))
        .and_then(|rest| rest.trim().split_once(char::is_whitespace))
        .filter(|(_, source)| !source.trim().is_empty())
        .and_then(|(at, _)| DateTime::parse_from_rfc3339(at).ok());
    let fresh = read.is_some_and(|at| {
        now.is_none_or(|now| {
            let age = now.signed_duration_since(at);
            age <= chrono::Duration::hours(LIVE_HOURS)
                && age >= -chrono::Duration::minutes(SKEW_MINUTES)
        })
    });
    (!fresh).then(|| {
        format!(
            "live: add 'Live: no' under 'Decision parts:' when the question is not about a host, \
             service or deployed setting, or 'Live: read <time> <source>' with a reading at most \
             {LIVE_HOURS} hours old"
        )
    })
}

/// Every part that is missing, in plain words. `opens` says whether a reference resolves now.
pub(crate) fn missing<E>(
    project: &str,
    description: &str,
    choices: &Value,
    now: Option<DateTime<Utc>>,
    mut opens: impl FnMut(&Reference) -> Result<bool, E>,
) -> Result<Vec<String>, E> {
    let lines = decision_parts::lines(description);
    let mut found = false;
    for reference in references(project, description, choices) {
        if opens(&reference)? {
            found = true;
            break;
        }
    }
    let reference = (!found).then(|| {
        "reference: add at least one item, decision, document or pull request that opens now, \
         as a 'Ref:' line or in choices.refs (item:KEY, decision:D-n, doc:PATH, pr:NUMBER)"
            .to_owned()
    });
    Ok([
        options_gap(choices),
        default_gap(choices, &lines),
        blocks_gap(choices),
        reference,
        live_gap(&lines, now),
    ]
    .into_iter()
    .flatten()
    .collect())
}

/// The refusal of one item: every missing part and one valid example.
pub(crate) fn refusal(key: &str, missing: &[String]) -> String {
    format!(
        "{key}: the owner cannot decide this yet. Missing:\n- {}\nExample:\n{EXAMPLE}",
        missing.join("\n- ")
    )
}

/// The open questions and operator tasks that lack a part, oldest first. `aliases` holds the
/// old keys of renamed items. A live reading is not judged by its age here: it was fresh or
/// refused when it was written. A decision, document or pull request cannot be opened from the
/// snapshot, so an item that names nothing else is listed as not checked.
pub(crate) fn report(items: &[Value], aliases: &Value) -> String {
    let keys: BTreeSet<&str> = items
        .iter()
        .filter_map(|item| item["key"].as_str())
        .collect();
    let renamed = aliases.as_object();
    // The current key; a circle of renames ends after one round.
    let current = |name: &str| {
        let mut at = name.to_owned();
        for _ in 0..renamed.map_or(0, |renamed| renamed.len()) {
            match aliases[at.as_str()].as_str() {
                Some(next) => at = next.to_owned(),
                None => break,
            }
        }
        at
    };
    let mut open = 0;
    let mut lacking = Vec::new();
    let mut unchecked = Vec::new();
    for item in items {
        let kind = item["kind"].as_str().unwrap_or_default();
        let state = item["state"].as_str().unwrap_or_default();
        if !KINDS.contains(&kind) || matches!(state, "done" | "cancelled") {
            continue;
        }
        open += 1;
        let key = item["key"].as_str().unwrap_or_default();
        let mut outside = false;
        let gaps = missing(
            item["project"].as_str().unwrap_or_default(),
            item["description"].as_str().unwrap_or_default(),
            &item["choices"],
            None,
            |reference| {
                Ok::<_, std::convert::Infallible>(match reference {
                    Reference::Item(name) => {
                        let name = current(name);
                        name != key && keys.contains(name.as_str())
                    }
                    _ => {
                        outside = true;
                        true
                    }
                })
            },
        )
        .unwrap_or_default();
        if !gaps.is_empty() {
            let parts: Vec<&str> = gaps
                .iter()
                .filter_map(|gap| gap.split(':').next())
                .collect();
            let filed = item["created_at"].as_str().unwrap_or("-");
            let owner = item["owner"].as_str().unwrap_or("-");
            lacking.push(format!(
                "{filed} {key} (owner {owner}) lacks: {}",
                parts.join(", ")
            ));
        } else if outside {
            unchecked.push(key);
        }
    }
    lacking.sort();
    let mut text = format!(
        "{} of {open} open questions and operator tasks lack a part (oldest first)",
        lacking.len()
    );
    for line in lacking {
        text.push('\n');
        text.push_str(&line);
    }
    if !unchecked.is_empty() {
        unchecked.sort_unstable();
        text.push_str(&format!(
            "\n{} more name a decision, document or pull request that this report does not open: {}",
            unchecked.len(),
            unchecked.join(", ")
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn gaps(description: &str, choices: &Value) -> Vec<String> {
        let now = "2030-01-10T12:00:00Z".parse().unwrap();
        missing("demo", description, choices, Some(now), |_| {
            Ok::<_, ()>(true)
        })
        .unwrap()
    }

    #[test]
    fn the_example_of_a_refusal_meets_the_rule() {
        let (choices, description) = EXAMPLE
            .strip_prefix("choices: ")
            .unwrap()
            .split_once("\ndescription, at its end:\n")
            .unwrap();
        let choices: Value = serde_json::from_str(choices).unwrap();
        let now = "2030-01-10T12:00:00Z".parse().unwrap();
        // Only the decision of the example opens.
        let found = missing("demo", description, &choices, Some(now), |reference| {
            Ok::<_, ()>(*reference == Reference::Decision("D-1".into()))
        });
        assert_eq!(found, Ok(Vec::new()));
    }

    #[test]
    fn the_refs_of_the_choices_hide_the_ref_lines_as_on_the_page() {
        let description = "Decision parts:\nRef: decision:D-1\nLive: no";
        let found = |refs: Value| {
            references("demo", description, &json!({ "refs": refs }))
                .into_iter()
                .collect::<Vec<_>>()
        };
        let line = vec![Reference::Decision("D-1".into())];
        assert_eq!(found(Value::Null), line);
        assert_eq!(found(json!([])), line);
        assert_eq!(found(json!(["D-2"])), [Reference::Decision("D-2".into())]);
        // The page shows these as plain text, so they refer to nothing.
        assert_eq!(found(json!([" D-2", "doc:notes/\u{e4}.md"])), []);
    }

    #[test]
    fn nothing_blocked_and_no_default_need_a_whole_reason() {
        let mut choices = json!({"options":[
            {"id":"a","label":"A","consequence":"one"},
            {"id":"b","label":"B","consequence":"two"}],
            "default":"none","blocks":"Nothing.","refs":["D-1"]});
        let description = "Decision parts:\nNo default: taste\nLive: no";
        let found = gaps(description, &choices);
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].starts_with("default:") && found[1].starts_with("blocks:"));
        choices["blocks"] = json!("Nothing is blocked.");
        assert_eq!(gaps(description, &choices).len(), 2);
        choices["blocks"] = json!("nothing, it is only a colour");
        let description = "Decision parts:\nNo default: the old colour stays.\nLive: no";
        assert!(gaps(description, &choices).is_empty());
    }

    #[test]
    fn a_reading_from_the_future_or_without_a_source_is_no_reading() {
        for (live, fresh) in [
            ("Live: read 2030-01-10T11:00:00Z the log", true),
            ("Live: read 2030-01-10T12:02:00Z the log", true),
            ("Live: read 2030-01-10T12:04:00Z the log", false),
            ("Live: read 2030-01-10T13:00:00Z the log", false),
            ("Live: read 2030-01-09T11:00:00Z the log", false),
            ("Live: read 2030-01-10T11:00:00Z", false),
            ("Live: no\nLive: no", false),
        ] {
            let now = "2030-01-10T12:00:00Z".parse().unwrap();
            let description = format!("Decision parts:\n{live}");
            assert_eq!(
                live_gap(&decision_parts::lines(&description), Some(now)).is_none(),
                fresh,
                "{live}"
            );
        }
    }

    #[test]
    fn the_report_lists_old_questions_oldest_first() {
        let items = [
            json!({"key":"demo:LATER","project":"demo","kind":"question","state":"open",
                   "created_at":"2030-01-02T00:00:00Z"}),
            json!({"key":"demo:FIRST","project":"demo","kind":"operator_task","state":"claimed",
                   "created_at":"2030-01-01T00:00:00Z"}),
            json!({"key":"demo:OVER","project":"demo","kind":"question","state":"done"}),
            json!({"key":"demo:LANE","project":"demo","kind":"lane","state":"open"}),
        ];
        let text = report(&items, &json!({}));
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].starts_with("2 of 2 "), "{text}");
        assert!(
            lines[1].contains("demo:FIRST (owner -) lacks: options"),
            "{text}"
        );
        assert!(lines[2].contains("demo:LATER"), "{text}");
    }

    #[test]
    fn the_report_does_not_count_a_complete_question_for_the_age_of_its_reading() {
        let items = [
            json!({"key":"demo:AFTER","project":"demo","kind":"lane","state":"open"}),
            json!({"key":"demo:OLD","project":"demo","kind":"question","state":"open",
            "description":"Decision parts:\nRef: item:demo:BEFORE\nLive: read 2020-01-01T00:00:00Z the log",
            "choices":{"options":[{"id":"a","label":"A","consequence":"one"},
                {"id":"b","label":"B","consequence":"two"}],"default":"a","blocks":"demo:X"}}),
        ];
        let text = report(&items, &json!({"demo:BEFORE":"demo:AFTER"}));
        assert!(text.starts_with("0 of 1 "), "{text}");
        assert!(!text.contains("does not open"), "{text}");
    }

    #[test]
    fn the_report_neither_opens_itself_by_an_old_name_nor_vouches_for_outside_refs() {
        let question = |key: &str, reference: &str| {
            json!({"key":key,"project":"demo","kind":"question","state":"open",
            "description":"Decision parts:\nLive: no",
            "choices":{"options":[{"id":"a","label":"A","consequence":"one"},
                {"id":"b","label":"B","consequence":"two"}],"default":"a","blocks":"demo:X",
                "refs":[reference]}})
        };
        let items = [
            question("demo:SELF", "item:demo:WAS-SELF"),
            question("demo:OUTSIDE", "decision:D-999999"),
        ];
        let text = report(&items, &json!({"demo:WAS-SELF":"demo:SELF"}));
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].starts_with("1 of 2 "), "{text}");
        assert!(lines[1].contains("demo:SELF"), "{text}");
        assert!(
            lines[2].starts_with("1 more ") && lines[2].ends_with(": demo:OUTSIDE"),
            "{text}"
        );
    }
}
