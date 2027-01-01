//! Check the cited operator decision before exempting a review seat or minting oversight.
use super::{close_proof_row, home, DecisionLog};
use regex::Regex;
use std::{collections::BTreeMap, sync::LazyLock};

const OVERSIGHT: &str = "oversight-live";

static REVIEW_REASON: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(D-[0-9]+) operator\b").expect("review override reason"));
static WAIVES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)waives\s*:").expect("waiver label"));
static QUOTES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"`[^`]*`|"[^"]*"|(?:^|[^\w])'[^']*'"#).expect("quoted decision text")
});

/// A record's exact override-reason format is part of the seat gate.
pub(super) fn review(env: &BTreeMap<String, String>, args: &[String]) -> Result<(), String> {
    let [reason] = args else {
        return Err("expected one review override reason".into());
    };
    review_at(env, reason, None)
}

/// Report the seat check through the frozen recorder's Boolean result.
pub(super) fn review_bridge(env: &BTreeMap<String, String>, args: &[String]) -> Result<(), String> {
    if !args.is_empty() {
        return Err("review seat order expects one JSON reason on stdin".into());
    }
    let value: serde_json::Value = input()?;
    let result = value
        .as_str()
        .is_some_and(|reason| review_at(env, reason, None).is_ok());
    println!("{result}");
    Ok(())
}

/// Retain the old pin and witness checks when replaying a saved verdict.
pub(super) fn saved_seat(env: &BTreeMap<String, String>, args: &[String]) -> Result<(), String> {
    let [directory, key, endpoint] = args else {
        return Err(
            "saved seat validation requires its directory, item and Keeper endpoint".into(),
        );
    };
    let valid = input()
        .and_then(|decision| {
            let record = std::fs::read(std::path::Path::new(directory).join("record.json"))
                .map_err(|_| "cannot read the saved seat record")?;
            let record = serde_json::from_slice(&record)
                .map_err(|_| "cannot parse the saved seat record")?;
            saved_seat_at(env, &record, &decision, key, endpoint)
        })
        .is_ok();
    println!("{}", !valid);
    Ok(())
}

/// Bind a first delivery to its actual destination, after the dry-run-only seat check.
pub(super) fn ready_seat(env: &BTreeMap<String, String>, args: &[String]) -> Result<(), String> {
    let [directory, key, endpoint, head, run] = args else {
        return Err("first seat delivery requires its record and Keeper binding".into());
    };
    let valid = input()
        .and_then(|identity| {
            let binding = &identity["binding"];
            if !binding.is_object()
                || binding["head"] != head.as_str()
                || binding["key"] != key.as_str()
                || binding["seat_run"] != run.as_str()
            {
                return Err("seat record has no proven admission binding".into());
            }
            let bytes = std::fs::read(std::path::Path::new(directory).join("record.json"))
                .map_err(|_| "cannot read the seat record")?;
            let record =
                serde_json::from_slice(&bytes).map_err(|_| "cannot parse the seat record")?;
            let decision = serde_json::json!({"payload": {"binding": binding}});
            saved_seat_at(env, &record, &decision, key, endpoint)
        })
        .is_ok();
    println!("{}", !valid);
    Ok(())
}

/// Check the binding and the current authority before a first delivery of a saved verdict.
fn saved_seat_at(
    env: &BTreeMap<String, String>,
    record: &serde_json::Value,
    decision: &serde_json::Value,
    key: &str,
    endpoint: &str,
) -> Result<(), String> {
    let binding = &decision["payload"]["binding"];
    if !binding.is_object()
        || binding != &record["request"]["verdict_binding"]
        || record.get("item_key").is_some_and(|item| item != key)
    {
        return Err("stored verdict differs from the seat record binding".into());
    }
    if [record, &record["plan"], &record["chosen_leg"]]
        .iter()
        .any(|part| {
            ["pin", "pinned", "spawn_pin"]
                .iter()
                .any(|key| part.get(key).is_some_and(|pin| pin != false))
        })
    {
        return Err("pinned seat".into());
    }
    let reason = &record["override_reason"];
    let has_override = match reason {
        serde_json::Value::Null | serde_json::Value::Bool(false) => false,
        serde_json::Value::String(text) => !text.is_empty(),
        serde_json::Value::Number(number) => number.as_f64() != Some(0.0),
        serde_json::Value::Array(items) => !items.is_empty(),
        serde_json::Value::Object(items) => !items.is_empty(),
        _ => true,
    };
    if has_override || record["plan"]["p_source"] == "override" {
        let reason = reason.as_str().ok_or("pinned seat")?;
        if record["served_model"]
            .as_str()
            .is_none_or(|model| model.is_empty() || model == "unwitnessed")
        {
            return Err("operator-ordered seat served_model unwitnessed".into());
        }
        review_at(env, reason, Some(endpoint))?;
    }
    Ok(())
}

/// Input is one bounded JSON argument from the existing caller.
fn input() -> Result<serde_json::Value, String> {
    use std::io::{self, Read};
    serde_json::from_reader(io::stdin().lock().take(super::DOCUMENT_LIMIT))
        .map_err(|_| "invalid decision bridge input".into())
}

/// Verify the cited operator order using the review's configured authority.
fn review_at(
    env: &BTreeMap<String, String>,
    reason: &str,
    endpoint: Option<&str>,
) -> Result<(), String> {
    let id = REVIEW_REASON
        .captures(reason)
        .and_then(|captures| captures.get(1))
        .ok_or("review override does not cite an operator order")?;
    let home = home(env);
    let document = match super::source(&home, env)? {
        super::Source::Log => {
            if env.get("PG_DATA_DIR").is_none_or(String::is_empty) {
                return Err(
                    "PG_DATA_DIR_UNSET: operator decision authority requires PG_DATA_DIR".into(),
                );
            }
            read_operator_document(env)?
        }
        super::Source::Keeper => {
            let observed = endpoint.or_else(|| env.get("PG_URL").map(String::as_str));
            let explicit = env.contains_key("PG_TOKEN_FILE");
            let (credentials, profile) = if explicit {
                (env.clone(), "from the environment")
            } else {
                let (profile, _) = crate::site::keeper_as::profile_env(
                    &home,
                    &super::config(&home, env)?,
                    "router",
                )?;
                (profile, "router")
            };
            if let Some(observed) = observed {
                let configured = credentials
                    .get("PG_URL")
                    .ok_or("Keeper review authority lacks its endpoint")?;
                if configured.trim_end_matches('/') != observed.trim_end_matches('/') {
                    return Err(
                        "Keeper review authority differs from the seat's Keeper endpoint".into(),
                    );
                }
            }
            let client = crate::keeper_events::Client::new(&credentials)?;
            super::document_text(&super::read(&client, "", profile)?, profile)?
        }
    };
    check(&document, id.as_str(), false).map(|_| ())
}

/// Check an oversight grant through the configured client source.
pub(super) fn oversight(env: &BTreeMap<String, String>, args: &[String]) -> Result<(), String> {
    let [id, scope] = args else {
        return Err("expected a decision ID and the exact oversight-live scope".into());
    };
    let document = read_operator_document(env)?;
    oversight_scope(&document, id, scope)
}

/// The frozen Store uses a Boolean grant result and its existing refusal path.
pub(super) fn store_grant(env: &BTreeMap<String, String>, args: &[String]) -> Result<(), String> {
    let [id, scope, path] = args else {
        return Err("expected the oversight decision, scope and configured file".into());
    };
    let document = match super::source(&home(env), env) {
        Ok(super::Source::Log) if !path.is_empty() => super::spawn_base::protected_file(path, env),
        Ok(_) => read_operator_document(env),
        Err(error) => Err(error),
    };
    let result = document.and_then(|document| oversight_scope(&document, id, scope));
    println!("{}", result.is_ok());
    Ok(())
}

/// Check the configured scope without accepting any broader textual match.
fn oversight_scope(document: &str, id: &str, scope: &str) -> Result<(), String> {
    if scope != OVERSIGHT {
        return Err("expected the exact oversight-live scope".into());
    }
    check(document, id, true).map(|_| ())
}

/// Run both local issuance phases in one process with a single configuration.
pub(super) fn mint(args: &[String]) -> Result<(), String> {
    #[cfg(unix)]
    return crate::keeper_policy::refresh_preview::mint_local_oversight(args);
    #[cfg(not(unix))]
    {
        let _ = args;
        Err("local Keeper administration is unavailable on this platform".into())
    }
}

/// Preserve the recorder's data checkout for log authority.
fn read_operator_document(env: &BTreeMap<String, String>) -> Result<String, String> {
    let data = env
        .get("PG_DATA_DIR")
        .map(String::as_str)
        .filter(|dir| !dir.is_empty());
    super::text::read_source(env, &home(env), data)
}

/// The named author and the decision cell must agree under both table interpretations.
pub(super) fn check<'a>(document: &'a str, id: &str, oversight: bool) -> Result<&'a str, String> {
    if document.contains('\0') {
        return Err("decision document contains NUL".into());
    }
    let log = DecisionLog::parse(document)?;
    let row = close_proof_row(&log, id, !oversight)?;
    let historical = fields(log.legacy_lines(), row);
    let strict = fields(log.lines(), row);
    let physical = row.split('|').nth(3).unwrap_or_default().trim();
    let authored = |fields: &BTreeMap<String, &str>| {
        fields
            .get("by")
            .is_some_and(|by| by.eq_ignore_ascii_case("operator"))
            && fields.get("decision") == Some(&physical)
    };
    if !authored(&historical) || !authored(&strict) {
        return Err("decision does not have an agreed operator author and decision cell".into());
    }
    if oversight && !grants_oversight(physical) {
        return Err("operator decision does not grant the exact oversight-live scope".into());
    }
    let physical = log
        .physical_starts()
        .find_map(|(physical, first)| {
            first
                .filter(|line| std::ptr::eq(*line, row))
                .map(|_| super::physical_body(physical))
        })
        .ok_or("decision does not start at the physical row boundary")?;
    Ok(physical)
}

/// Use the named header in effect at this exact occurrence.
fn fields<'a>(lines: impl Iterator<Item = &'a str>, row: &str) -> BTreeMap<String, &'a str> {
    let mut header = Vec::new();
    for line in lines {
        if !line.contains('|') {
            continue;
        }
        let cells: Vec<_> = line
            .trim()
            .trim_matches('|')
            .split('|')
            .map(str::trim)
            .collect();
        if std::ptr::eq(line, row) {
            if header.len() != cells.len() {
                break;
            }
            let count = header.len();
            let fields: BTreeMap<_, _> = header.into_iter().zip(cells).collect();
            return if fields.len() == count {
                fields
            } else {
                BTreeMap::new()
            };
        }
        if cells
            .get(2)
            .is_some_and(|cell| cell.eq_ignore_ascii_case("decision"))
        {
            header = cells.iter().map(|cell| cell.to_ascii_lowercase()).collect();
        }
    }
    BTreeMap::new()
}

/// A bare scope is a grant only when it is an exact unquoted first token after Waives.
fn grants_oversight(cell: &str) -> bool {
    WAIVES.find_iter(cell).any(|label| {
        let prev = cell[..label.start()].chars().next_back();
        if prev.is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '\'' | '"' | '`'))
            || QUOTES
                .find_iter(cell)
                .any(|quote| quote.range().contains(&label.start()))
        {
            return false;
        }
        cell[label.end()..]
            .trim_start()
            .split(|c: char| c.is_whitespace() || c == ',')
            .next()
            .is_some_and(|token| token.trim_end_matches(['.', ';']) == OVERSIGHT)
    })
}

/// Read a claimed-close proof on protected main, retaining the old exact source spelling.
pub(super) fn claimed_close(args: &[String]) -> Result<(), String> {
    let [repo, id] = args else {
        return Err("expected a decisions repository and an exact proof ID".into());
    };
    let (sha, text) =
        crate::land::go_publish_snapshot::decision_snapshot(std::path::Path::new(repo))?;
    let log = DecisionLog::parse(&text)?;
    let line = super::close_proof_row(&log, id, true)?;
    println!("{}", serde_json::json!([sha, line]));
    Ok(())
}

/// Return the authorized row so the Keeper can bind it to local storage provenance.
#[cfg(unix)]
pub(crate) fn oversight_row<'a>(document: &'a str, id: &str) -> Result<&'a str, String> {
    check(document, id, true)
}
