//! Policy for the net source changes in an exact Git range.
mod line_policy;
mod python_ports;

use regex::Regex;
use std::{collections::HashMap, path::Path, process::Command};

const ALLOWLIST: &str = "tools/new_code_allowlist.txt";
const INDEX: &str = "tools/new_code_decisions_index.txt";
const BLOCKED: &[&str] = &[
    ".bash", ".cjs", ".cts", ".js", ".jsx", ".mjs", ".mts", ".py", ".sh", ".ts", ".tsx",
];
/// Stable diagnostic used to identify a Python freeze refusal in writer runs.
pub const PYTHON_FREEZE: &str = line_policy::PYTHON_FREEZE;
pub use python_ports::report as report_python_ports;
/// Parity refusals of a range, and of a writer's proposed commit while a merge may be staged.
pub use python_ports::test_removal::{
    check as check_test_removal, check_writer as check_writer_test_removal,
};

/// Anchor Git path queries at the repository root.
pub fn enter_repository_root() -> Result<(), String> {
    let root = git(&["rev-parse", "--show-toplevel"])?;
    std::env::set_current_dir(root.trim()).map_err(|error| error.to_string())
}

/// Read git output from the current checkout without trimming machine-delimited fields.
pub fn git(args: &[&str]) -> Result<String, String> {
    String::from_utf8(git_output(args)?).map_err(|e| e.to_string())
}

/// Keep raw patch bytes so line headers remain available for binary-classified Python.
fn git_output(args: &[&str]) -> Result<Vec<u8>, String> {
    let out = Command::new("git")
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
    }
    Ok(out.stdout)
}

fn blob(revision: &str, path: &str) -> Result<String, String> {
    git(&["show", &format!("{revision}:{path}")])
}

/// Match a repository path against a policy glob.
pub fn matches(path: &str, pattern: &str) -> bool {
    fn segment(text: &str, glob: &str) -> bool {
        let mut expression = String::from("^");
        let mut chars = glob.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '*' => expression.push_str(".*"),
                '?' => expression.push('.'),
                '[' => {
                    let mut class = String::new();
                    if chars.peek() == Some(&'!') {
                        chars.next();
                        class.push('^');
                    }
                    let mut closed = false;
                    for next in chars.by_ref() {
                        if next == ']' {
                            closed = true;
                            break;
                        }
                        class.push(next);
                    }
                    if !closed {
                        return false;
                    }
                    expression.push('[');
                    expression.push_str(&class);
                    expression.push(']');
                }
                _ => expression.push_str(&regex::escape(&c.to_string())),
            }
        }
        expression.push('$');
        Regex::new(&expression).is_ok_and(|r| r.is_match(text))
    }
    fn walk(parts: &[&str], globs: &[&str]) -> bool {
        match globs.split_first() {
            None => parts.is_empty(),
            Some((&"**", rest)) => {
                walk(parts, rest) || (!parts.is_empty() && walk(&parts[1..], globs))
            }
            Some((glob, rest)) => {
                !parts.is_empty() && segment(parts[0], glob) && walk(&parts[1..], rest)
            }
        }
    }
    walk(
        &path.split('/').collect::<Vec<_>>(),
        &pattern.split('/').collect::<Vec<_>>(),
    )
}

enum BlockedLanguage {
    Python,
    Other,
}

/// Return whether the committed path contains a blocked source language.
fn blocked(path: &str, revision: &str) -> bool {
    blocked_language(path, revision).is_some()
}

/// Classify source by its suffix or the interpreter line of its text prefix.
fn blocked_language(path: &str, revision: &str) -> Option<BlockedLanguage> {
    if let Some(suffix) = Path::new(path).extension().and_then(|ext| ext.to_str()) {
        if BLOCKED
            .iter()
            .any(|blocked| suffix.eq_ignore_ascii_case(&blocked[1..]))
        {
            return Some(if suffix.eq_ignore_ascii_case("py") {
                BlockedLanguage::Python
            } else {
                BlockedLanguage::Other
            });
        }
    }
    // Bound the read and terminate git rather than materializing large blobs.
    use std::io::Read;
    use std::process::Stdio;
    let Ok(mut child) = Command::new("git")
        .args(["show", &format!("{revision}:{path}")])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return None;
    };
    let mut prefix = Vec::new();
    let read = child
        .stdout
        .take()
        .unwrap()
        .take(256)
        .read_to_end(&mut prefix);
    let _ = child.kill();
    let _ = child.wait();
    if read.is_err() || prefix.contains(&0) {
        return None;
    }
    let text = std::str::from_utf8(&prefix).ok()?;
    let shebang = text.lines().next()?.strip_prefix("#!")?;
    let interpreter = Regex::new(r"(?:^|[/\s])(python(?:\d+(?:\.\d+)*)?|sh|bash|node)(?:\s|$)")
        .unwrap()
        .captures(shebang)?
        .get(1)?
        .as_str();
    Some(if interpreter.starts_with("python") {
        BlockedLanguage::Python
    } else {
        BlockedLanguage::Other
    })
}

fn entries(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.lines()
        .enumerate()
        .map(|(n, s)| (n + 1, s.trim()))
        .filter(|(_, s)| !s.is_empty() && !s.starts_with('#'))
}

/// Check the net source diff with the operator authority committed at its base.
/// The caller runs from the repository root with resolved base and head commits.
pub fn check(old: &str, head: &str) -> Result<Vec<String>, String> {
    let mut errors = check_sources(old, head)?;
    errors.extend(check_test_removal(Path::new("."), old, head)?);
    Ok(errors)
}

/// The language rules of a range, without the parity tables.
fn check_sources(old: &str, head: &str) -> Result<Vec<String>, String> {
    let text = blob(head, ALLOWLIST)?;
    let prior = blob(old, ALLOWLIST).unwrap_or_default();
    let mut counts = HashMap::<&str, usize>::new();
    for (_, entry) in entries(&prior) {
        *counts.entry(entry).or_default() += 1;
    }
    // A PR cannot invent its own operator decision: the index comes from base.
    let index = blob(old, INDEX).unwrap_or_default();
    let operators: Vec<_> = entries(&index)
        .filter_map(|(_, line)| {
            let (id, authority) = line.split_once('|')?;
            (authority.trim() == "OPERATOR" && !["D-5840", "D-5830"].contains(&id.trim()))
                .then_some(id.trim())
        })
        .collect();
    let did = Regex::new(r"\bD-[0-9]+\b").unwrap();
    let mut allowed = Vec::new();
    let mut operator_patterns = Vec::new();
    let mut errors = Vec::new();
    for (number, entry) in entries(&text) {
        let Some((pattern, reason)) = entry
            .split_once('|')
            .filter(|(p, r)| !p.trim().is_empty() && !r.trim().is_empty())
        else {
            errors.push(format!("{ALLOWLIST}:{number}: entry needs a glob | reason"));
            continue;
        };
        let approved = did
            .find_iter(reason)
            .any(|m| operators.contains(&m.as_str()));
        if approved {
            operator_patterns.push(pattern.trim());
        }
        let count = counts.entry(entry).or_default();
        if *count > 0 {
            *count -= 1;
        } else if !approved {
            errors.push(format!("{ALLOWLIST}:{number}: added entry needs an OPERATOR D-id from base {INDEX}; D-5840 and D-5830 do not count"));
        }
        allowed.push(pattern.trim());
    }
    let changes = git(&[
        "diff",
        "--find-renames",
        "--find-copies",
        "--find-copies-harder",
        "--diff-filter=ARC",
        "--name-status",
        "-z",
        &format!("{old}..{head}"),
        "--",
    ])?;
    let mut fields = changes.trim_end_matches('\0').split('\0');
    while let Some(status) = fields.next().filter(|s| !s.is_empty()) {
        let original = fields.next().ok_or("malformed diff")?;
        let path = if status.starts_with(['R', 'C']) {
            fields.next().ok_or("malformed rename")?
        } else {
            original
        };
        if status.starts_with('R') && blocked(original, old) {
            continue;
        }
        if blocked(path, head) && !allowed.iter().any(|g| matches(path, g)) {
            errors.push(format!("FAIL {path}: new code must be Rust (D-4691); blocked suffixes: {}; Python/shell/Node shebangs are also blocked", BLOCKED.join(", ")));
        }
    }
    errors.extend(line_policy::check(
        old,
        head,
        &operators,
        &operator_patterns,
    )?);
    errors.extend(python_ports::check(old, head)?);
    Ok(errors)
}

/// Check a proposed native writer commit against its admitted policy base.
pub fn check_writer_commit(base: &str, proposed: &str) -> Result<Vec<String>, String> {
    let old = git(&["merge-base", base, proposed])?;
    let old = old.trim();
    if git(&["ls-tree", "--name-only", old, "--", ALLOWLIST])?.is_empty() {
        return Ok(Vec::new());
    }
    let mut errors = check_sources(old, proposed)?;
    errors.extend(check_writer_test_removal(Path::new("."), old, proposed)?);
    Ok(errors)
}
