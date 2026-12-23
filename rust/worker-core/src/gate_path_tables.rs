//! Read the commit gate's literal path authority without executing Python.

use regex::{Regex, RegexSet};
use std::{collections::BTreeSet, fmt::Write, fs, iter::Peekable, path::Path, sync::LazyLock};

/// Apply Python's printable-string rule, which allows ASCII space and graphic characters.
pub fn is_printable(text: &str) -> bool {
    static PRINTABLE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\A[ \pL\pM\pN\pP\pS]*\z").unwrap());
    PRINTABLE.is_match(text)
}

/// Recognize nonempty, printable and trimmed evidence other than UNKNOWN.
pub fn is_evidence_text(text: &str) -> bool {
    !text.is_empty()
        && text.trim() == text
        && is_printable(text)
        && !text.eq_ignore_ascii_case("UNKNOWN")
}

/// Normalize a literal repository path with the gate's case and separator rules.
pub fn normalize_path(path: &str) -> Option<String> {
    normalize(path, false)
}

/// Normalize a literal path or an authoritative glob, rejecting ambiguous components.
fn normalize(path: &str, pattern: bool) -> Option<String> {
    if !is_evidence_text(path) || (!pattern && path.contains(['*', '?', '['])) {
        return None;
    }
    let path = path.replace('\\', "/").to_lowercase();
    let mut components = Vec::new();
    for part in path.split('/') {
        match part {
            "" | ".." | "unknown" => return None,
            "." => continue,
            part if part.contains(':') => return None,
            part => components.push(part),
        }
    }
    (!components.is_empty()).then(|| components.join("/"))
}

/// Both validated door tables, compiled as case-sensitive globs over normalized paths.
pub struct DoorPaths(RegexSet);

impl DoorPaths {
    /// Read both release tables and fail if either authority is missing or malformed.
    pub fn read(source: &str) -> Result<Self, String> {
        let mut patterns = Vec::new();
        for name in ["AUTH_DOOR_PATHS", "GATE_PATHS"] {
            let mut normalized = BTreeSet::new();
            for path in literal_table(source, name)? {
                if !path.contains('/')
                    && !matches!(path.as_str(), "roles*" | "scopes*" | ".gitattributes")
                {
                    return Err(format!("{name}: unexpected root pattern"));
                }
                let path = normalize(&path, true).ok_or_else(|| format!("{name}: invalid path"))?;
                if !normalized.insert(path) {
                    return Err(format!("{name}: duplicate normalized pattern"));
                }
            }
            patterns.extend(normalized.iter().map(|path| glob(path)));
        }
        RegexSet::new(patterns)
            .map(Self)
            .map_err(|error| error.to_string())
    }

    /// Check the normalized path against either validated table.
    pub fn matches(&self, normalized_path: &str) -> bool {
        self.0.is_match(normalized_path)
    }
}

/// Read the checkout's commit gate patterns with case-sensitive fnmatch semantics.
pub fn read_gate_paths(root: &Path) -> Result<RegexSet, String> {
    let source = fs::read_to_string(root.join("tools/ci_commit_gate.py"))
        .map_err(|error| error.to_string())?;
    gate_paths(&source)
}

/// The same patterns from the gate's source text, such as one read at a commit.
pub fn gate_paths(source: &str) -> Result<RegexSet, String> {
    let paths = literal_table(source, "GATE_PATHS")?;
    RegexSet::new(paths.iter().map(|path| glob(path))).map_err(|error| error.to_string())
}

/// Extract a nonempty list or tuple of string literals from one named assignment.
pub fn literal_table(source: &str, name: &str) -> Result<Vec<String>, String> {
    let assignment = Regex::new(&format!(
        r"(?m)^{}[ \t]*(?::[^=#\r\n]+)?=[ \t]*",
        regex::escape(name)
    ))
    .map_err(|error| error.to_string())?;
    let mut matches = assignment.find_iter(source);
    let start = matches.next().ok_or_else(|| format!("{name} not found"))?;
    if matches.next().is_some() {
        return Err(format!("{name}: multiple assignments"));
    }
    let invalid = || format!("{name}: invalid literal path table");
    let mut input = source[start.end()..].chars().peekable();
    let close = match input.next() {
        Some('(') => ')',
        Some('[') => ']',
        _ => return Err(invalid()),
    };
    let mut paths = Vec::new();
    let mut comma = false;
    loop {
        skip_trivia(&mut input);
        if input.peek() == Some(&close) {
            input.next();
            break;
        }
        let quote = input
            .next()
            .filter(|c| matches!(c, '\'' | '"'))
            .ok_or_else(invalid)?;
        paths.push(string(&mut input, quote).ok_or_else(invalid)?);
        skip_trivia(&mut input);
        match input.next() {
            Some(end) if end == close => break,
            Some(',') => comma = true,
            _ => return Err(invalid()),
        }
    }
    let next = input.find(|c| !matches!(c, ' ' | '\t' | '\r'));
    if paths.is_empty() || (close == ')' && !comma) || !matches!(next, None | Some('#' | '\n')) {
        return Err(invalid());
    }
    Ok(paths)
}

/// Skip whitespace and comments between Python literal entries.
fn skip_trivia(input: &mut Peekable<impl Iterator<Item = char>>) {
    while let Some(c) = input.peek() {
        match c {
            ' ' | '\t' | '\n' | '\r' => {
                input.next();
            }
            '#' => {
                for c in &mut *input {
                    if c == '\n' {
                        break;
                    }
                }
            }
            _ => break,
        }
    }
}

/// Read a quoted literal, with path separators and Python string escapes decoded.
fn string(input: &mut impl Iterator<Item = char>, quote: char) -> Option<String> {
    let mut value = String::new();
    while let Some(c) = input.next() {
        match c {
            c if c == quote => return Some(value),
            '\n' | '\r' => return None,
            '\\' => {
                let next = input.next()?;
                match next {
                    '\\' | '\'' | '"' => value.push(next),
                    'a' => value.push('\x07'),
                    'b' => value.push('\x08'),
                    't' => value.push('\t'),
                    'n' => value.push('\n'),
                    'v' => value.push('\x0b'),
                    'f' => value.push('\x0c'),
                    'r' => value.push('\r'),
                    'x' | 'u' | 'U' => {
                        let count = if next == 'x' {
                            2
                        } else if next == 'u' {
                            4
                        } else {
                            8
                        };
                        let code = (0..count).try_fold(0u32, |code, _| {
                            Some(code * 16 + input.next()?.to_digit(16)?)
                        })?;
                        value.push(char::from_u32(code)?);
                    }
                    // Unsupported escape forms cannot establish reviewed path authority.
                    '0'..='7' | 'N' | '\r' | '\n' => return None,
                    c => {
                        value.push('\\');
                        value.push(c);
                    }
                }
            }
            c => value.push(c),
        }
    }
    None
}

/// Translate the admitted fnmatch syntax. Wildcards cross separators and match Unicode scalars.
fn glob(pattern: &str) -> String {
    let chars: Vec<_> = pattern.chars().collect();
    let mut regex = String::from(r"(?s)\A");
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        match c {
            '*' => regex.push_str(".*"),
            '?' => regex.push('.'),
            '[' => {
                let mut end = i;
                if chars.get(end) == Some(&'!') {
                    end += 1;
                }
                if chars.get(end) == Some(&']') {
                    end += 1;
                }
                if let Some(offset) = chars[end..].iter().position(|&c| c == ']') {
                    end += offset;
                    class(&mut regex, &chars[i..end]);
                    i = end + 1;
                } else {
                    regex.push_str(r"\[");
                }
            }
            c => escaped(&mut regex, c),
        }
    }
    regex.push_str(r"\z");
    regex
}

/// Emit a scalar without exposing regex set algebra or special punctuation.
fn escaped(regex: &mut String, c: char) {
    write!(regex, r"\x{{{:x}}}", c as u32).unwrap();
}

/// Translate fnmatch character classes, discarding backwards ranges as Python does.
fn class(regex: &mut String, chars: &[char]) {
    let mut groups = Vec::new();
    let mut start = 0;
    let mut cursor = 1 + usize::from(chars.first() == Some(&'!'));
    while cursor + 1 < chars.len() {
        if chars[cursor] == '-' {
            groups.push(chars[start..cursor].to_vec());
            start = cursor + 1;
            cursor += 3;
        } else {
            cursor += 1;
        }
    }
    groups.push(chars[start..].to_vec());
    for i in (1..groups.len()).rev() {
        if groups[i - 1].last() > groups[i].first() {
            groups[i - 1].pop();
            let tail = groups.remove(i);
            groups[i - 1].extend_from_slice(&tail[1..]);
        }
    }
    // A removed range may leave a formerly literal '!' at the start of the class.
    let negated = groups[0].first() == Some(&'!');
    if negated {
        groups[0].remove(0);
    }
    if groups.len() == 1 && groups[0].is_empty() {
        regex.push_str(if negated { "." } else { "[a&&b]" });
        return;
    }
    regex.push_str(if negated { "[^" } else { "[" });
    for (i, group) in groups.iter().enumerate() {
        if i != 0 {
            regex.push('-');
        }
        for &c in group {
            escaped(regex, c);
        }
    }
    regex.push(']');
}

#[cfg(test)]
mod tests;
