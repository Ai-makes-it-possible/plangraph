//! Retire checkout overrides in managed systemd drop-ins.
use crate::{atomic, deploy_manifest::scan::systemd_words};
use std::{fs, path::Path};

/// Remove retired directives from logical lines, retaining untouched physical lines.
pub(super) fn retire(path: &Path) -> Result<(), String> {
    let old = fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let mut service = false;
    let mut updated = String::new();
    let mut physical = String::new();
    let mut logical = String::new();
    for line in old.split_inclusive('\n') {
        physical.push_str(line);
        let trimmed = line.trim();
        if !logical.is_empty() && trimmed.starts_with(['#', ';']) {
            continue;
        }
        if let Some(prefix) = trimmed.strip_suffix('\\') {
            logical.push_str(prefix);
            logical.push(' ');
            continue;
        }
        logical.push_str(trimmed);
        if logical.starts_with('[') {
            service = logical == "[Service]";
        }
        if service {
            rewrite(&logical, &physical, &mut updated);
        } else {
            updated.push_str(&physical);
        }
        physical.clear();
        logical.clear();
    }
    updated.push_str(&physical);
    if old != updated {
        atomic::write_keeping_permissions(path, updated.as_bytes())
            .map_err(|error| format!("{}: {error}", path.display()))?;
    }
    Ok(())
}

/// Preserve assignments other than PYTHONPATH and serialize their decoded values safely.
fn rewrite(line: &str, physical: &str, out: &mut String) {
    let Some((key, value)) = line.split_once('=') else {
        out.push_str(physical);
        return;
    };
    match key.trim() {
        "ExecStart" | "WorkingDirectory" => {}
        "Environment" => {
            let words = systemd_words(value);
            let rest: Vec<_> = words
                .iter()
                .filter(|word| !word.starts_with("PYTHONPATH="))
                .collect();
            if rest.len() == words.len() {
                out.push_str(physical);
            } else if !rest.is_empty() {
                out.push_str("Environment=");
                out.push_str(
                    &rest
                        .into_iter()
                        .map(|word| quote(word))
                        .collect::<Vec<_>>()
                        .join(" "),
                );
                out.push('\n');
            }
        }
        _ => out.push_str(physical),
    }
}

/// Encode one systemd word without changing its specifiers or literal characters.
fn quote(word: &str) -> String {
    if word
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"=_-/.:+%".contains(&b))
    {
        return word.into();
    }
    let mut quoted = String::from("\"");
    for ch in word.chars() {
        match ch {
            '\\' => quoted.push_str("\\\\"),
            '"' => quoted.push_str("\\\""),
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            '\t' => quoted.push_str("\\t"),
            other => quoted.push(other),
        }
    }
    quoted.push('"');
    quoted
}
