//! Environment layers for a step plan and for the guest runner's missing defaults.

use super::expand_home;
use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

type Entry<'a> = (&'a str, &'a str);

/// Parse an explicit plan environment file, refusing malformed assignments.
pub fn parse_env_file(text: &str) -> Result<Vec<(String, String)>, String> {
    assignments(text.as_bytes())
        .map(|(_, entry)| entry.map(owned_entry).map_err(str::to_owned))
        .collect()
}

/// Iterate over assignments and their line numbers without exposing malformed text.
fn assignments(text: &[u8]) -> impl Iterator<Item = (usize, Result<Entry<'_>, &'static str>)> {
    text.split(|byte| *byte == b'\n')
        .enumerate()
        .filter_map(|(index, line)| parse_line(line).transpose().map(|entry| (index + 1, entry)))
}

/// Accept the shell-free file syntax shared by plan files and guest defaults.
fn parse_line(line: &[u8]) -> Result<Option<Entry<'_>>, &'static str> {
    let line = std::str::from_utf8(line)
        .map_err(|_| "line is not valid UTF-8")?
        .trim();
    if line.is_empty() || line.starts_with('#') {
        return Ok(None);
    }
    let line = line.strip_prefix("export ").unwrap_or(line).trim_start();
    let (key, value) = line.split_once('=').ok_or("env file line without =")?;
    if key.is_empty()
        || key.as_bytes()[0].is_ascii_digit()
        || !key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    {
        return Err("env file key invalid");
    }
    let value = value.trim();
    let value = match value.as_bytes() {
        [q @ (b'"' | b'\''), .., last] if q == last && value.len() >= 2 => {
            &value[1..value.len() - 1]
        }
        _ => value,
    };
    Ok(Some((key, value)))
}

/// Own the key and value so the returned layer can outlive the file buffer.
fn owned_entry((key, value): Entry<'_>) -> (String, String) {
    (key.to_owned(), value.to_owned())
}

/// Fill only missing guest defaults, reporting malformed lines by number and keeping valid lines.
pub(super) fn host_env_defaults(
    mut warning: impl FnMut(String),
) -> Result<Vec<(String, String)>, String> {
    let missing: Vec<_> = [
        "PG_URL",
        "PG_TOKEN_FILE",
        "PLANGRAPH_HOST_NAME",
        "CLAUDE_CODE_SHELL",
    ]
    .into_iter()
    .filter(|key| env::var_os(key).is_none())
    .collect();
    if missing.is_empty() {
        return Ok(Vec::new());
    }
    let path = env::var_os("PLANGRAPH_ENV_FILE")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("XDG_CONFIG_HOME")
                .filter(|root| !root.is_empty())
                .map(PathBuf::from)
                .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
                .map(|root| root.join("plangraph/plangraph.env"))
        });
    let Some(path) = path else {
        return Ok(Vec::new());
    };
    let text = match fs::read(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err("guest plangraph.env is unreadable".into()),
    };
    let mut pairs = Vec::new();
    for (line, entry) in assignments(&text) {
        match entry {
            Ok((key, _)) if !missing.contains(&key) => (),
            Ok((key, value))
                if value.contains('\0')
                    || (key == "PG_TOKEN_FILE"
                        && !Path::new(&expand_home(value)).is_absolute()) =>
            {
                warning(format!("guest plangraph.env line {line}: invalid value"));
            }
            Ok(entry) => pairs.push(owned_entry(entry)),
            Err(error) => warning(format!("guest plangraph.env line {line}: {error}")),
        }
    }
    Ok(pairs)
}
