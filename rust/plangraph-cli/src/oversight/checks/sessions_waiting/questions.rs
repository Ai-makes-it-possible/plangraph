//! Unanswered questions under `For the overseer` in the configured state files.
use super::Context;
use crate::site::config::expand;
use chrono::NaiveDateTime;
use pg_session_resume::contract::glob_match;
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

/// The files a configured pattern names; a pattern that names none is an error.
pub(super) fn expand_pattern(ctx: &Context<'_>, pattern: &str) -> Result<Vec<PathBuf>, String> {
    let path = expand(ctx.home, pattern);
    if !pattern.contains('*') {
        return Ok(vec![path]);
    }
    let mut found = vec![PathBuf::new()];
    let components = path.components().count();
    for (depth, component) in path.components().enumerate() {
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
            // A pattern that begins with a star starts in the working folder.
            let listed = match folder.as_os_str().is_empty() {
                true => Path::new("."),
                false => folder,
            };
            for entry in ctx.probe.list_dir(listed)? {
                let named = entry
                    .file_name()
                    .is_some_and(|entry| glob_match(&name, &entry.to_string_lossy()));
                // Below a star that goes on, a file is no folder to look in.
                let file = || matches!(ctx.probe.stat(&entry), Ok(Some(found)) if found.file);
                if named && !(depth + 1 < components && file()) {
                    next.push(entry);
                }
            }
        }
        found = next;
    }
    // Only what is certainly absent is dropped: what cannot be looked at is read and reported.
    found.retain(|path| !matches!(ctx.probe.stat(path), Ok(None)));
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
    use crate::oversight::config::{Check, Config, BUILTIN};
    use crate::oversight::probe::{Probe, SystemProbe};
    use crate::oversight::probe_fake::FakeProbe;

    #[test]
    fn a_pattern_star_matches_any_run_of_characters() {
        assert!(glob_match("STATE-*.md", "STATE-a.md"));
        assert!(glob_match("*", "anything"));
        assert!(glob_match("a*b*c", "axxbyyc"));
        assert!(!glob_match("a*b*c", "axxc"));
        assert!(!glob_match("STATE.md", "STATE.md.bak"));
    }

    #[test]
    fn an_answer_on_the_line_or_below_it_closes_a_question() {
        let text = "## For the overseer\n1. first?\n2. second? ANSWER: no\n\
                    - third?\n\n  ANSWER: yes\n- fourth?\n  detail\n- [x] plain\n";
        let lines: Vec<_> = parse(text).iter().map(|q| q.line).collect();
        assert_eq!(lines, [2, 7]);
    }

    /// The state files a configured pattern names, read through `probe`.
    fn expanded(probe: &dyn Probe, home: &Path, pattern: &str) -> Result<Vec<PathBuf>, String> {
        let ctx = Context {
            check: &Check::test("sessions.waiting", 600),
            config: &Config::parse(BUILTIN).unwrap(),
            probe,
            env: &Default::default(),
            home,
            host: "alpha-box",
            roles: &Default::default(),
            prior: Default::default(),
            now: 0,
            heartbeat_age: None,
        };
        expand_pattern(&ctx, pattern)
    }

    #[cfg(unix)]
    #[test]
    fn a_star_names_only_the_files_that_exist() {
        let home = tempfile::tempdir().unwrap();
        let work = home.path().join("work");
        for folder in ["linked", "plain", "without"] {
            std::fs::create_dir_all(work.join(folder)).unwrap();
        }
        std::fs::write(work.join("notes.txt"), "").unwrap();
        std::fs::write(work.join("plain/STATE.md"), "").unwrap();
        std::os::unix::fs::symlink("../notes.txt", work.join("linked/STATE.md")).unwrap();
        let probe = SystemProbe {
            env: Default::default(),
        };
        let named = expanded(&probe, home.path(), "~/work/*/STATE.md");
        let found = ["linked/STATE.md", "plain/STATE.md"].map(|file| work.join(file));
        assert_eq!(named, Ok(found.to_vec()));
        let none = expanded(&probe, home.path(), "~/work/*/OTHER.md");
        assert_eq!(none, Err("names no file".into()));
    }

    #[test]
    fn a_relative_star_scans_the_working_folder() {
        let mut probe = FakeProbe::default();
        probe.file("./STATE.md", 1, 0, "");
        let named = expanded(&probe, Path::new("/nowhere"), "*.md");
        assert_eq!(named, Ok(vec![PathBuf::from("./STATE.md")]));
    }
}
