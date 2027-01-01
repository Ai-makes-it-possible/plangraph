//! Check whether one active decision waives a specific stale base.
use super::transfer::isolated_data_origin_bytes;
use super::{
    home, id_key, read_document, row_cells, source, DecisionLog, Source, FROZEN_ID_DIGIT_LIMIT,
};
use crate::land::{git, go_publish_snapshot::decision_snapshot_at};
use pg_worker_core::host_command;
use std::{collections::BTreeMap, fs, io::ErrorKind, path::Path, process::Command, time::Duration};

const LOG_ENV: &str = "PLANGRAPH_BASE_DECISIONS_FILE";

/// Resolve the configured authority and report only the decision ID and refusal reason.
pub(super) fn run(env: &BTreeMap<String, String>, args: &[String]) -> Result<(), String> {
    let [id, base, origin] = args else {
        return Err("usage: plangraph decision check-spawn-base D-ID BASE ORIGIN".into());
    };
    let digits = id
        .strip_prefix("D-")
        .filter(|digits| {
            digits.len() <= FROZEN_ID_DIGIT_LIMIT
                && digits.bytes().all(|byte| byte.is_ascii_digit())
        })
        .ok_or("spawn-base waiver requires a numeric D-ID")?;
    let number = digits
        .parse::<u64>()
        .map_err(|_| "spawn-base waiver requires a numeric D-ID")?;
    let check = || {
        let home = home(env);
        let authority = source(&home, env)?;
        let document = match authority {
            Source::Log => protected_log(env)?,
            Source::Keeper => read_document(&home, env)?,
        };
        authorize(&document, id_key(digits), number, base, origin)
    };
    check().map_err(|reason| format!("{id} spawn-base waiver refused: {reason}"))
}

/// Carry a bounded authority verdict into the existing saved admission record.
pub(super) fn admission_report(
    env: &BTreeMap<String, String>,
    args: &[String],
) -> Result<(), String> {
    let [reason, waiver @ ..] = args else {
        return Err("spawn-base admission requires the existing base refusal".into());
    };
    let result = match run(env, waiver) {
        Ok(()) => serde_json::json!({"waiver_authorized": true}),
        Err(error) => {
            let authority = match error
                .split_once(" spawn-base waiver refused: ")
                .map(|(_, detail)| detail)
            {
                Some("decision row is withdrawn or superseded") => "decision withdrawn",
                Some(
                    "decision row is ambiguous" | "decision row is ambiguous in the legacy log",
                ) => "decision ambiguous",
                Some(
                    "decision row is missing"
                    | "decision row is missing or differs in the legacy log",
                ) => "decision missing or disputed",
                Some("decision cell lacks Source: operator") => "decision lacks operator authority",
                Some(
                    "decision cell does not waive the exact spawn base"
                    | "decision cell does not name the exact origin",
                ) => "decision scope mismatch",
                _ => "decision authority unreadable",
            };
            serde_json::json!({
                "waiver_authorized": false,
                "reason": format!("{reason}: {authority}"),
            })
        }
    };
    println!("{result}");
    Ok(())
}

/// Resolve the old log path to its Git blob without reading worktree contents.
fn protected_log(env: &BTreeMap<String, String>) -> Result<String, String> {
    let path = env
        .get(LOG_ENV)
        .filter(|path| !path.is_empty())
        .ok_or_else(|| format!("{LOG_ENV} is required for the log source"))?;
    protected_file(path, env)
}

/// Read the protected revision of a named file without consulting worktree contents.
pub(super) fn protected_file(path: &str, env: &BTreeMap<String, String>) -> Result<String, String> {
    let path = std::path::absolute(path).map_err(|_| "cannot resolve decision log path")?;
    let file = match fs::canonicalize(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let parent = path.parent().ok_or("decision log path has no parent")?;
            let name = path
                .file_name()
                .ok_or("decision log path has no file name")?;
            fs::canonicalize(parent)
                .map_err(|_| "cannot resolve decision log directory")?
                .join(name)
        }
        Err(_) => return Err("cannot resolve decision log path".into()),
    };
    let directory = file.parent().ok_or("decision log path has no parent")?;
    let root = git::out(directory, &["rev-parse", "--show-toplevel"])
        .map_err(|_| "cannot find the decision log's Git checkout")?;
    let root = fs::canonicalize(root).map_err(|_| "cannot resolve the decision log's checkout")?;
    let relative = file
        .strip_prefix(&root)
        .ok()
        .and_then(Path::to_str)
        .ok_or("decision log is outside its Git checkout or has an unreadable path")?;
    #[cfg(windows)]
    let relative = &relative.replace('\\', "/");
    let global = env.get("GIT_CONFIG_GLOBAL").map(String::as_str);
    decision_snapshot_at(&root, relative, true, |args| {
        isolated_data_origin_bytes(&root, args, Duration::from_secs(60), global)
    })
    .map(|(_, document)| document)
}

/// Carry forward only configured credential helpers, with no includes or URL rewrites.
pub(super) fn global_credentials(global: Option<&str>) -> Vec<(String, String)> {
    let mut git = Command::new("git");
    host_command::isolate_git(&mut git);
    if let Some(global) = global {
        git.env("GIT_CONFIG_GLOBAL", global);
    }
    git.args([
        "config",
        "--global",
        "--no-includes",
        "--null",
        "--get-regexp",
        r"^credential\..*helper$",
    ]);
    let Ok(output) = host_command::capture_with_environment(&mut git, Duration::from_secs(10))
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&output.stdout)
        .split('\0')
        .filter_map(|record| record.split_once('\n'))
        .filter(|(key, _)| key.starts_with("credential.") && key.ends_with(".helper"))
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect()
}

/// Keep historical retirement markers while allowing an operator to describe a corrected base.
fn spawn_waiver_retired(cell: &str) -> bool {
    let opening = cell
        .trim_start_matches(|c: char| !c.is_alphanumeric())
        .to_ascii_lowercase();
    if let Some(rest) = opening.strip_prefix("corrected") {
        let mut words = rest.split_whitespace();
        return words.next() == Some("by") && words.next().is_some_and(|id| id.starts_with("d-"));
    }
    super::self_retired(cell)
}

/// Require one physical row before checking retirement and the three exact decision fields.
fn authorize(
    document: &str,
    key: &str,
    number: u64,
    base: &str,
    origin: &str,
) -> Result<(), String> {
    if document.trim().is_empty() {
        return Err("decision document is empty".into());
    }
    if document.contains('\0') {
        return Err("decision document contains NUL".into());
    }
    let log = DecisionLog::parse(document)?;
    let mut rows = log
        .lines()
        .filter(|line| row_cells(line).is_some_and(|(id, _)| id_key(id) == key));
    let row = rows.next().ok_or("decision row is missing")?;
    if rows.next().is_some() {
        return Err("decision row is ambiguous".into());
    }
    let cell = row.split('|').nth(3).unwrap_or_default();
    if log.authorization_retired().contains(&number) || spawn_waiver_retired(cell) {
        return Err("decision row is withdrawn or superseded".into());
    }
    let mut original = None;
    for line in log.legacy_lines() {
        // The frozen parser converts every visible numeric row before finding a waiver.
        let Some(digits) = line
            .strip_prefix("| D-")
            .and_then(|line| line.split_once(" |"))
            .map(|(digits, _)| digits)
            .filter(|digits| {
                !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
            })
        else {
            continue;
        };
        if digits.len() > FROZEN_ID_DIGIT_LIMIT {
            return Err("legacy log has an unreadable decision ID".into());
        }
        if id_key(digits) == key && original.replace(line).is_some() {
            return Err("decision row is ambiguous in the legacy log".into());
        }
    }
    if !original.is_some_and(|original| std::ptr::eq(original, row)) {
        return Err("decision row is missing or differs in the legacy log".into());
    }
    if !has_marker(cell, "Source: operator") {
        return Err("decision cell lacks Source: operator".into());
    }
    if base.is_empty() || !has_marker(cell, &format!("Waives: spawn-base:{base}")) {
        return Err("decision cell does not waive the exact spawn base".into());
    }
    if origin.is_empty() || !has_marker(cell, &format!("Origin: {origin}")) {
        return Err("decision cell does not name the exact origin".into());
    }
    Ok(())
}

/// A marker must start outside a word or hyphenated label and end at whitespace or end of cell.
fn has_marker(cell: &str, marker: &str) -> bool {
    cell.match_indices(marker).any(|(start, _)| {
        cell[..start]
            .chars()
            .next_back()
            .is_none_or(|ch| !(ch.is_alphanumeric() || ch == '_' || ch == '-'))
            && cell[start + marker.len()..]
                .chars()
                .next()
                .is_none_or(char::is_whitespace)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Python decodes every visible numeric row before it selects the requested waiver.
    #[test]
    fn waiver_preserves_the_frozen_decimal_digit_limit() {
        let row = |id: &str| {
            format!("| D-{id} | demo | Source: operator Waives: spawn-base:base Origin: tip |")
        };
        let authorized = |doc: &str| authorize(doc, "42", 42, "base", "tip");
        let bounded = format!("{}42", "0".repeat(4298));
        let over = format!("0{bounded}");
        assert!(authorized(&row(&bounded)).is_ok());
        assert!(authorized(&row(&over)).unwrap_err().contains("unreadable"));
        let plain = row("42");
        let unrelated = format!("{}43", "0".repeat(4299));
        assert!(authorized(&format!("{plain}\n{}", row(&unrelated)))
            .unwrap_err()
            .contains("unreadable"));
        assert!(authorized(&format!("{plain}\n~~~\n{}\n~~~", row(&unrelated))).is_ok());
    }

    /// Retirement uses the frozen waiver reader's logical boundaries for both sources.
    #[test]
    fn waiver_refuses_a_legacy_logical_withdrawal() {
        let waiver = "| D-42 | demo | Source: operator Waives: spawn-base:base Origin: tip |";
        for eol in ["\n", "\r\n"] {
            for boundary in ['\u{2028}', '\u{85}', '\r'] {
                let unrelated = format!("{waiver}{eol}~~~{eol}```{boundary}| D-43 | demo | Withdraws D-41 |{eol}~~~{eol}");
                assert!(authorize(&unrelated, "42", 42, "base", "tip").is_ok());
                let withdrawn = unrelated.replace("Withdraws D-41", "Withdraws D-42");
                assert_eq!(
                    authorize(&withdrawn, "42", 42, "base", "tip").unwrap_err(),
                    "decision row is withdrawn or superseded"
                );
            }
        }
    }

    /// Explicit global config contributes only helper entries, without following includes.
    #[test]
    fn waiver_global_helper_lookup_uses_the_explicit_file() {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("global");
        let included = root.path().join("included");
        fs::write(&included, "[credential]\nhelper = ignored-include\n").unwrap();
        fs::write(&config, format!("[include]\npath = {}\n[credential]\nhelper = fixture-helper\n[user]\nname = ignored\n", included.display())).unwrap();
        assert_eq!(
            global_credentials(config.to_str()),
            vec![("credential.helper".into(), "fixture-helper".into())]
        );
    }
}
