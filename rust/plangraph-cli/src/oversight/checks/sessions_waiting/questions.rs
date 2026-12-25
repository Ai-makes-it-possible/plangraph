//! Unanswered questions under `For the overseer` in the configured state files.
use super::Context;
use crate::site::config::expand;
use chrono::NaiveDateTime;
use std::path::{Component, Path, PathBuf};

/// One question line that has no answer yet.
#[derive(Debug, Eq, PartialEq)]
pub(super) struct Question {
    pub line: usize,
    pub text: String,
    /// The time its leading stamp names.
    pub stamp: Option<i64>,
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// The content of a list line, after its marker.
fn item(line: &str) -> Option<&str> {
    let line = line.trim_start();
    if let Some(rest) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
        return Some(rest.trim());
    }
    let digits = line.len() - line.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let rest = line[digits..].strip_prefix(". ")?;
    (digits > 0).then(|| rest.trim())
}

/// Split a leading `YYYY-MM-DDTHH:MMZ` stamp off a list line's content.
fn stamped(content: &str) -> (Option<i64>, &str) {
    let (word, rest) = content.split_once(' ').unwrap_or((content, ""));
    match NaiveDateTime::parse_from_str(word, "%Y-%m-%dT%H:%MZ") {
        Ok(at) => (Some(at.and_utc().timestamp()), rest.trim_start()),
        Err(_) => (None, content),
    }
}

/// Find the unanswered questions of the `For the overseer` section.
pub(super) fn parse(text: &str) -> Vec<Question> {
    let lines: Vec<&str> = text.lines().collect();
    let mut questions = Vec::new();
    let mut inside = false;
    let mut at = 0;
    while at < lines.len() {
        let line = lines[at];
        at += 1;
        if line.starts_with('#') {
            inside = line.trim_start_matches('#').trim() == "For the overseer";
            continue;
        }
        let Some(content) = item(line).filter(|_| inside) else {
            continue;
        };
        let (stamp, asked) = stamped(content);
        if !(asked.ends_with('?') || asked.starts_with("Q-") || asked.contains("| default ")) {
            continue;
        }
        let number = at;
        let mut answered = line.contains("ANSWER:");
        // The indented lines below belong to this question.
        while let Some(below) = lines.get(at) {
            if !below.trim().is_empty() && indent(below) <= indent(line) {
                break;
            }
            answered |= below.contains("ANSWER:");
            at += 1;
        }
        if !answered {
            questions.push(Question {
                line: number,
                text: content.into(),
                stamp,
            });
        }
    }
    questions
}

/// Whether `name` matches `pattern`, where `*` stands for any run of characters.
fn matches(pattern: &str, name: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = name.strip_prefix(first) else {
        return false;
    };
    let mut parts: Vec<_> = parts.collect();
    let Some(last) = parts.pop() else {
        return rest.is_empty();
    };
    for part in parts {
        let Some(found) = rest.find(part) else {
            return false;
        };
        rest = &rest[found + part.len()..];
    }
    rest.ends_with(last)
}

/// The files a configured pattern names; a pattern that names none is an error.
pub(super) fn expand_pattern(ctx: &Context<'_>, pattern: &str) -> Result<Vec<PathBuf>, String> {
    let path = expand(ctx.home, pattern);
    if !pattern.contains('*') {
        return Ok(vec![path]);
    }
    let mut found = vec![PathBuf::new()];
    for component in path.components() {
        let name = match component {
            Component::Normal(name) => name.to_string_lossy().into_owned(),
            other => {
                found.iter_mut().for_each(|path| path.push(other));
                continue;
            }
        };
        if !name.contains('*') {
            found.iter_mut().for_each(|path| path.push(&name));
            continue;
        }
        let mut next = Vec::new();
        for folder in &found {
            next.extend(ctx.probe.list_dir(folder)?.into_iter().filter(|entry| {
                entry
                    .file_name()
                    .is_some_and(|entry| matches(&name, &entry.to_string_lossy()))
            }));
        }
        found = next;
    }
    if found.is_empty() {
        return Err("names no file".into());
    }
    found.sort();
    Ok(found)
}

/// The text of one state file.
pub(super) fn read(ctx: &Context<'_>, path: &Path) -> Result<String, String> {
    let bytes = ctx.probe.read_file(path)?.ok_or("does not exist")?;
    String::from_utf8(bytes).map_err(|_| "is not UTF-8".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pattern_star_matches_any_run_of_characters() {
        assert!(matches("STATE-*.md", "STATE-a.md"));
        assert!(matches("*", "anything"));
        assert!(matches("a*b*c", "axxbyyc"));
        assert!(!matches("a*b*c", "axxc"));
        assert!(!matches("STATE.md", "STATE.md.bak"));
    }

    #[test]
    fn an_answer_on_the_line_or_below_it_closes_a_question() {
        let text = "## For the overseer\n1. first?\n2. second? ANSWER: no\n\
                    - third?\n\n  ANSWER: yes\n- fourth?\n  detail\n- [x] plain\n";
        let lines: Vec<_> = parse(text).iter().map(|q| q.line).collect();
        assert_eq!(lines, [2, 7]);
    }
}
