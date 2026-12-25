//! Switch off the helper servers (MCP) of an opencode configuration without rewriting it:
//! only the `enabled` values under the top-level `mcp` change.
use super::{Mode, Row};
use crate::atomic;
use serde_json::Value;
use std::{fs, io, io::Write, ops::Range, path::Path};

/// The configuration files opencode reads as plain JSON.
pub(super) const FILES: [&str; 2] = ["opencode.json", "config.json"];
/// The commented form. It is not edited here.
const COMMENTED: &str = "opencode.jsonc";
const BACKUP: &str = ".plangraph-before-mcp-off";

/// Inspect or edit the configuration files in one directory.
pub(super) fn run(directory: &Path, mode: Mode) -> Vec<Row> {
    let mut rows: Vec<Row> = FILES
        .iter()
        .map(|name| {
            let (status, code) = file(&directory.join(name), mode);
            ((*name).to_owned(), status, code)
        })
        .collect();
    match fs::read_to_string(directory.join(COMMENTED)) {
        Ok(text) if !text.contains("\"mcp\"") => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        // It may name helper servers, and nothing here can say that they are off.
        _ => rows.push((COMMENTED.to_owned(), "not-checked", 1)),
    }
    rows
}

/// One file: absent is nothing to do, and what cannot be parsed is refused.
fn file(path: &Path, mode: Mode) -> (&'static str, i32) {
    match path.symlink_metadata() {
        Ok(meta) if meta.is_file() => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return ("absent", 0),
        _ => return ("unsafe-path", 2),
    }
    let _lock = match mode {
        Mode::Apply => match atomic::lock(path) {
            Ok(lock) => Some(lock),
            Err(_) => return ("lock-unavailable", 2),
        },
        Mode::Check | Mode::DryRun => None,
    };
    let Ok(old) = fs::read(path) else {
        return ("unreadable", 2);
    };
    let Some(new) = switched_off(&old) else {
        return ("unparseable", 2);
    };
    if new == old {
        return ("ok", 0);
    }
    match mode {
        Mode::Check => ("drift", 1),
        Mode::DryRun => ("would-update", 0),
        Mode::Apply => {
            if keep_original(path, &old).is_err() {
                return ("backup-failed", 2);
            }
            match atomic::write_keeping_permissions(path, &new) {
                Ok(()) => ("updated", 0),
                Err(_) => ("write-failed", 2),
            }
        }
    }
}

/// The file as it was before the first edit, readable by its owner only. Published whole and
/// once; a copy that is already there counts only when it is a whole document in its own file.
fn keep_original(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(BACKUP);
    let backup = path.with_file_name(name);
    let directory = path.parent().ok_or_else(|| io::Error::other("no parent"))?;
    // A temporary file is private to its owner.
    let mut staged = tempfile::NamedTempFile::new_in(directory)?;
    staged.write_all(bytes)?;
    staged.as_file().sync_all()?;
    match staged.persist_noclobber(&backup) {
        Ok(_) => fs::File::open(directory)?.sync_all(),
        Err(refused) if refused.error.kind() == io::ErrorKind::AlreadyExists => {
            if backup.symlink_metadata()?.is_file()
                && serde_json::from_slice::<Value>(&fs::read(&backup)?).is_ok()
            {
                Ok(())
            } else {
                Err(io::Error::other("the first copy is not whole"))
            }
        }
        Err(refused) => Err(refused.error),
    }
}

/// The document with every entry under `mcp` switched off and every other byte unchanged.
/// None: it cannot be parsed, or `mcp` is not a table of tables.
fn switched_off(text: &[u8]) -> Option<Vec<u8>> {
    let mut expected: Value = serde_json::from_slice(text).ok()?;
    if let Some(servers) = expected.as_object_mut()?.get_mut("mcp") {
        for server in servers.as_object_mut()?.values_mut() {
            server
                .as_object_mut()?
                .insert("enabled".to_owned(), Value::Bool(false));
        }
    }
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    for (key, mcp) in members(text, skip_space(text, 0))? {
        if key.name != "mcp" {
            continue;
        }
        for (_, server) in members(text, mcp.start)? {
            let fields = members(text, server.start)?;
            let mut found = false;
            for (field, value) in &fields {
                if field.name == "enabled" {
                    found = true;
                    if text[value.clone()] != *b"false" {
                        edits.push((value.clone(), "false".to_owned()));
                    }
                }
            }
            if !found {
                // In the layout of the first field, in front of it.
                let at = server.start + 1;
                let entry = match fields.first() {
                    None => "\"enabled\": false".to_owned(),
                    Some((first, _)) => {
                        let lead = std::str::from_utf8(&text[at..first.at]).ok()?;
                        let gap = if lead.is_empty() { " " } else { "" };
                        format!("{lead}\"enabled\": false,{gap}")
                    }
                };
                edits.push((at..at, entry));
            }
        }
    }
    let mut result = text.to_vec();
    for (range, replacement) in edits.into_iter().rev() {
        result.splice(range, replacement.into_bytes());
    }
    // The edit must mean exactly what was intended.
    (serde_json::from_slice::<Value>(&result).ok()? == expected).then_some(result)
}

/// A key of an object: its decoded name and where its quote stands.
struct Key {
    name: String,
    at: usize,
}

/// The keys and value spans of the object that opens at `open`, in a document that parsed.
fn members(text: &[u8], open: usize) -> Option<Vec<(Key, Range<usize>)>> {
    if text.get(open) != Some(&b'{') {
        return None;
    }
    let mut found = Vec::new();
    let mut at = skip_space(text, open + 1);
    while *text.get(at)? == b'"' {
        let end = string_end(text, at)?;
        let name = serde_json::from_slice(&text[at..end]).ok()?;
        let colon = skip_space(text, end);
        let start = skip_space(text, colon + 1);
        let stop = value_end(text, start)?;
        found.push((Key { name, at }, start..stop));
        at = skip_space(text, stop);
        if *text.get(at)? == b',' {
            at = skip_space(text, at + 1);
        }
    }
    Some(found)
}

fn skip_space(text: &[u8], mut at: usize) -> usize {
    while text.get(at).is_some_and(u8::is_ascii_whitespace) {
        at += 1;
    }
    at
}

/// The position after the string that opens at `at`.
fn string_end(text: &[u8], mut at: usize) -> Option<usize> {
    loop {
        at += 1;
        match text.get(at)? {
            b'\\' => at += 1,
            b'"' => return Some(at + 1),
            _ => {}
        }
    }
}

/// The position after the value that starts at `at`.
fn value_end(text: &[u8], mut at: usize) -> Option<usize> {
    match text.get(at)? {
        b'"' => string_end(text, at),
        b'{' | b'[' => {
            let mut depth = 0_usize;
            loop {
                match text.get(at)? {
                    b'"' => {
                        at = string_end(text, at)?;
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(at + 1);
                        }
                    }
                    _ => {}
                }
                at += 1;
            }
        }
        _ => {
            while text
                .get(at)
                .is_some_and(|b| !b",}]".contains(b) && !b.is_ascii_whitespace())
            {
                at += 1;
            }
            Some(at)
        }
    }
}
