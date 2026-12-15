//! New-code language policy. All authority is read from committed revisions.
mod keeper_collection;
mod known_plan_item_keys;
mod line_policy;
mod part_entry;
mod plan_items;
mod python_ports;
mod test_sources;

use regex::Regex;
use std::{env, path::Path, process::Command};

const BLOCKED: &[&str] = &[
    ".bash", ".cjs", ".cts", ".js", ".jsx", ".mjs", ".mts", ".py", ".sh", ".ts", ".tsx",
];

fn git(args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
    }
    String::from_utf8(out.stdout).map_err(|e| e.to_string())
}

fn blob(revision: &str, path: &str) -> Result<String, String> {
    git(&["show", &format!("{revision}:{path}")])
}

/// Anchor Git path queries at the repository root, even when Cargo starts in rust/.
fn enter_repository_root() -> Result<(), String> {
    let root = git(&["rev-parse", "--show-toplevel"])?;
    env::set_current_dir(root.trim()).map_err(|error| error.to_string())
}

fn matches(path: &str, pattern: &str) -> bool {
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

fn class_search(args: &[String]) -> Result<Vec<String>, String> {
    let train_delta = args.first().is_some_and(|arg| arg == "--train-delta");
    let validate_range = args.first().is_some_and(|arg| arg == "--range");
    let range_commits;
    let revisions = if validate_range {
        let [_, base] = args else {
            return Err("--class-search --range needs a base revision".into());
        };
        range_commits = git(&[
            "log",
            "--no-notes",
            "--format=%H",
            "--grep=^Class-Search:",
            "--end-of-options",
            &format!("{base}..HEAD"),
            "--",
        ])?;
        range_commits.lines().collect::<Vec<_>>()
    } else {
        let revisions = if train_delta { &args[1..] } else { args };
        if revisions.is_empty() {
            return Err("--class-search needs at least one fix revision".into());
        }
        revisions.iter().map(String::as_str).collect()
    };
    let format = Regex::new(
        r"^Class-Search: (?:([0-9a-f]{8}) )?(\S.*) -> ([0-9]+) hits?, ([0-9]+) changed$",
    )
    .unwrap();
    let resolution = Regex::new(r"^Train [0-9]+: resolve(?:\s|$)").unwrap();
    let valid_counts = |fields: &regex::Captures<'_>| {
        let hits = fields[3].parse::<usize>();
        let changed = fields[4].parse::<usize>();
        matches!((hits, changed), (Ok(hits), Ok(changed)) if changed <= hits)
    };

    let mut findings = Vec::new();
    for revision in revisions {
        let message = git(&[
            "show",
            "--no-patch",
            "--no-notes",
            "--format=%H%x00%P%x00%s%x00%b",
            "--end-of-options",
            &format!("{revision}^{{commit}}"),
            "--",
        ])?;
        let mut fields = message.splitn(4, '\0');
        let [Some(sha), Some(parents), Some(subject), Some(body)] =
            std::array::from_fn(|_| fields.next())
        else {
            return Err("malformed commit message".into());
        };
        if train_delta && parents.split_whitespace().count() == 1 && resolution.is_match(subject) {
            continue;
        }
        let mut inline = false;
        let mut malformed = Vec::new();
        for line in body
            .lines()
            .filter(|line| line.starts_with("Class-Search:"))
        {
            match format.captures(line) {
                Some(record) if valid_counts(&record) => inline |= record.get(1).is_none(),
                _ => malformed.push(line),
            }
        }
        if (malformed.is_empty() && (inline || validate_range))
            || later_class_search(&format, sha, valid_counts)?
        {
            continue;
        }
        let detail = if malformed.is_empty() {
            String::new()
        } else {
            format!(
                ": {}; expected `Class-Search: <pattern> -> <n> hits, <m> changed` (`hit` for 1, nothing after `changed`, m <= n)",
                malformed.join("; ")
            )
        };
        findings.push(format!(
            "{sha}: missing or invalid Class-Search in fix commit body or a later commit on HEAD{detail}"
        ));
    }
    Ok(findings)
}

fn later_class_search(
    format: &Regex,
    sha: &str,
    valid_counts: impl Fn(&regex::Captures<'_>) -> bool,
) -> Result<bool, String> {
    let prefix = &sha[..8];
    let later = git(&[
        "log",
        "--no-notes",
        "--ancestry-path",
        "--format=%b",
        "--fixed-strings",
        &format!("--grep=Class-Search: {prefix} "),
        &format!("{sha}..HEAD"),
        "--",
    ])?;
    if !later.lines().any(|line| {
        format.captures(line).is_some_and(|record| {
            record.get(1).is_some_and(|short| short.as_str() == prefix) && valid_counts(&record)
        })
    }) {
        return Ok(false);
    }
    let matches = git(&["rev-parse", &format!("--disambiguate={prefix}")])?;
    Ok(matches.trim() == sha)
}

/// Run the native fast-check policy sequence using one Cargo-built executable.
fn fast_check(args: &[String]) -> Result<Vec<String>, String> {
    let [flag, base] = args else {
        return Err("--fast-check needs --base REV".into());
    };
    if flag != "--base" {
        return Err("--fast-check needs --base REV".into());
    }
    let diagnostics = test_sources::check(Path::new("."))?;
    if !diagnostics.is_empty() {
        return Ok(diagnostics);
    }
    let diagnostics = line_policy::run(args)?;
    if !diagnostics.is_empty() {
        return Ok(diagnostics);
    }
    class_search(&["--range".into(), base.clone()])
}

fn main() {
    let args: Vec<_> = env::args().skip(1).collect();
    if args.as_slice() == ["--python-ports"] {
        if let Err(error) = python_ports::report() {
            eprintln!("python-ports: {error}");
            std::process::exit(1);
        }
        return;
    }
    let result = if args
        .first()
        .is_some_and(|arg| arg == "--plan-item-trailers")
    {
        plan_items::run(&args[1..])
    } else if args
        .first()
        .is_some_and(|arg| arg == "--known-plan-item-keys")
    {
        known_plan_item_keys::run(&args[1..])
    } else if args.first().is_some_and(|arg| arg == "--part-entry") {
        part_entry::run(&args[1..]).map_err(|e| format!("part-entry: {e}"))
    } else if args.first().is_some_and(|arg| arg == "--class-search") {
        class_search(&args[1..])
    } else if args.first().is_some_and(|arg| arg == "--fast-check") {
        fast_check(&args[1..])
    } else {
        line_policy::run(&args)
    };
    let advisory = args
        .first()
        .is_some_and(|arg| arg == "--plan-item-trailers");
    match result {
        Ok(errors) => {
            for error in &errors {
                println!("{error}");
            }
            std::process::exit(i32::from(!advisory && !errors.is_empty()));
        }
        Err(error) => {
            println!("check-new-code-lang: {error}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn glob_segments_and_recursive_patterns() {
        assert!(matches("tests/a/test_x.py", "tests/**/test_*.py"));
        assert!(matches("tests/test_x.py", "tests/**/test_*.py"));
        assert!(!matches("tests/a/test_x.py", "tests/test_*.py"));
        assert!(matches("a1.py", "a[0-9].py"));
    }
}
