//! Read the beginning of the launch order and return only its role.
use super::public_role;
use std::{
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Read},
    path::Path,
};

const LINES: usize = 20;
const BYTES: usize = 32 * 1024;

/// Read at most twenty complete lines within the byte budget, from a regular file only.
pub(super) fn from_file(path: &Path) -> Option<&'static str> {
    fs::metadata(path).ok().filter(|meta| meta.is_file())?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut reader = BufReader::new(file.take(BYTES as u64 + 1));
    let mut lines = Vec::new();
    for _ in 0..LINES {
        if reader.read_until(b'\n', &mut lines).ok()? == 0 {
            break;
        }
        if lines.len() > BYTES {
            return None;
        }
    }
    from_prompt(std::str::from_utf8(&lines).ok()?)
}

/// Read the same bounded prefix of an inline order.
pub(super) fn from_prompt(prompt: &str) -> Option<&'static str> {
    let mut bytes = 0;
    let mut found = None;
    for line in prompt.split_inclusive('\n').take(LINES) {
        bytes += line.len();
        if bytes > BYTES {
            return None;
        }
        found = found.or_else(|| declared(line));
    }
    found
}

/// Only a role declaration or an exact role skill name identifies the order.
fn declared(line: &str) -> Option<&'static str> {
    let line = line
        .trim_end()
        .trim_start_matches([' ', '\t', '\u{feff}', '>', '*', '#']);
    let skill_role = |name| match name {
        "batch-writer" => public_role("writer"),
        "implement" | "review" | "research" => public_role(name),
        _ => None,
    };
    if let Some(name) = line.strip_prefix("name: ").and_then(skill_role) {
        return Some(name);
    }
    if let Some(words) = line.strip_prefix("You are ") {
        let mut words = words
            .split(|c: char| !c.is_ascii_alphabetic())
            .filter(|word| !word.is_empty());
        let role = match words.next()? {
            "a" | "an" | "the" => words.next()?,
            role => role,
        };
        let role = match (role, words.next()) {
            ("batch", Some("writer")) => "writer",
            ("test", Some("agent")) => "tester",
            ("build", Some("agent")) => "builder",
            (
                role
                @ ("writer" | "reviewer" | "tester" | "builder" | "coordinator" | "researcher"),
                _,
            ) => role,
            _ => return None,
        };
        if let Some(role) = public_role(role) {
            return Some(role);
        }
    }
    line.split(|c: char| !(c.is_ascii_alphanumeric() || "/._-".contains(c)))
        .filter_map(|word| {
            word.strip_prefix("skills/")
                .or_else(|| word.strip_prefix("./skills/"))
        })
        .map(|name| name.trim_end_matches('/').trim_end_matches("/SKILL.md"))
        .find_map(skill_role)
}
