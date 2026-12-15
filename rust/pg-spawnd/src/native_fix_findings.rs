//! Group confirmed review findings for the writer while preserving their verdict order IDs.
use crate::pre_review::{finding_description, finding_head};
use std::{collections::BTreeMap, fmt::Write};

/// Recognize a repository-relative file with a positive line number.
fn citation(value: &str) -> Option<&str> {
    let (path, number) = value
        .trim_matches(|c: char| " \t*):`".contains(c))
        .rsplit_once(':')?;
    (number.parse::<u64>().is_ok_and(|n| n > 0)
        && !path.chars().any(char::is_whitespace)
        && pg_worker_core::review_split::valid_diff_path(path))
    .then_some(path)
}

/// Extract the finding's file citation, with the entry point as a fallback.
fn file(line: &str) -> Option<&str> {
    let (_, tail) = finding_head(line)?;
    tail.split_once(" - ")
        .and_then(|(leading, _)| citation(leading))
        .or_else(|| {
            tail.rsplit_once(" - ENTRY POINT ")
                .and_then(|(_, entry)| citation(entry))
        })
}

/// Quoted grouping for the writer, with IDs bound to the unmodified verdict.
pub(super) fn grouped(text: &str) -> String {
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    for (index, line) in text
        .lines()
        .filter(|line| finding_description(line).is_some())
        .enumerate()
    {
        groups
            .entry(file(line).unwrap_or_default())
            .or_default()
            .push((index + 1, line));
    }
    let unlocated = groups.remove("");
    let mut output = String::new();
    let mut render = |heading: &str, rows: Vec<(usize, &str)>| {
        writeln!(output, "{heading}").unwrap();
        for (number, line) in rows {
            writeln!(output, "Finding {number} | {line}").unwrap();
        }
    };
    for (path, findings) in groups {
        render(&format!("File {path}"), findings);
    }
    if let Some(findings) = unlocated {
        render("Findings without a file", findings);
    }
    if output.is_empty() {
        String::new()
    } else {
        super::prompt_text::quote("GROUPED FINDINGS", &output)
    }
}
