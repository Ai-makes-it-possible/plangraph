//! Check whether one active decision waives a specific stale base.
use super::transfer::capture_origin;
use super::{home, id_key, read_document, row_cells, source, DecisionLog, Source};
use crate::land::{git, go_publish_snapshot::decision_snapshot_at};
use pg_worker_core::{host_command, remote_auth};
use std::{
    collections::BTreeMap, env, fs, io::ErrorKind, path::Path, process::Command, time::Duration,
};

const LOG_ENV: &str = "PLANGRAPH_BASE_DECISIONS_FILE";
const NULL_CONFIG: &str = if cfg!(windows) { "NUL" } else { "/dev/null" };

/// Resolve the configured authority and report only the decision ID and refusal reason.
pub(super) fn run(env: &BTreeMap<String, String>, args: &[String]) -> Result<(), String> {
    let [id, base, origin] = args else {
        return Err("usage: plangraph decision check-spawn-base D-ID BASE ORIGIN".into());
    };
    let digits = id
        .strip_prefix("D-")
        .filter(|digits| digits.bytes().all(|byte| byte.is_ascii_digit()))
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
        authorize(&document, id_key(digits), number, base, origin, authority)
    };
    check().map_err(|reason| format!("{id} spawn-base waiver refused: {reason}"))
}

/// Resolve the old log path to its Git blob without reading worktree contents.
fn protected_log(env: &BTreeMap<String, String>) -> Result<String, String> {
    let path = env
        .get(LOG_ENV)
        .filter(|path| !path.is_empty())
        .ok_or_else(|| format!("{LOG_ENV} is required for the log source"))?;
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
    let credentials = global_credentials(env.get("GIT_CONFIG_GLOBAL").map(String::as_str));
    decision_snapshot_at(&root, relative, |args| {
        let mut git = remote_auth::git_command(&root, None);
        host_command::isolate_git(&mut git);
        git.env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", NULL_CONFIG)
            .env("GIT_CONFIG_COUNT", credentials.len().to_string());
        if let Some(protocol) = env::var_os("GIT_ALLOW_PROTOCOL") {
            git.env("GIT_ALLOW_PROTOCOL", protocol);
        }
        for (index, (key, value)) in credentials.iter().enumerate() {
            git.env(format!("GIT_CONFIG_KEY_{index}"), key)
                .env(format!("GIT_CONFIG_VALUE_{index}"), value);
        }
        capture_origin(&mut git, args, Duration::from_secs(60))
    })
    .map(|(_, document)| document)
}

/// Carry forward only configured credential helpers, with no includes or URL rewrites.
fn global_credentials(global: Option<&str>) -> Vec<(String, String)> {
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

/// Require one physical row before checking retirement and the three exact decision fields.
fn authorize(
    document: &str,
    key: &str,
    number: u64,
    base: &str,
    origin: &str,
    authority: Source,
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
    if log.retired().contains(&number)
        || (authority == Source::Log && log.legacy_retired().contains(&number))
        || super::self_retired(cell)
    {
        return Err("decision row is withdrawn or superseded".into());
    }
    if authority == Source::Log {
        use pg_worker_core::review_split::{decision_segments, legacy_decision_prose};
        let mut legacy = legacy_decision_prose(decision_segments(document).map(|(line, _)| line))
            .filter(|line| {
                line.strip_prefix("| D-")
                    .and_then(|line| line.split_once(" |"))
                    .is_some_and(|(id, _)| {
                        !id.is_empty()
                            && id.bytes().all(|byte| byte.is_ascii_digit())
                            && id_key(id) == key
                    })
            });
        let original = legacy.next();
        if legacy.next().is_some() {
            return Err("decision row is ambiguous in the legacy log".into());
        }
        if original != Some(row) {
            return Err("decision row is missing or differs in the legacy log".into());
        }
    }
    // The old gate accepted only the numeric row syntax with a single space before the bar.
    let id_field = row
        .strip_prefix("| D-")
        .and_then(|rest| rest.split_once(" |"));
    if !id_field.is_some_and(|(digits, _)| digits.bytes().all(|byte| byte.is_ascii_digit())) {
        return Err("decision row has an invalid ID cell".into());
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

#[cfg(test)]
mod tests {
    use super::*;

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
