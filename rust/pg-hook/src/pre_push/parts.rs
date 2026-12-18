//! Read exact folded PR identities from the train plan and legacy batch state.
use super::{git, valid_oid};
use regex::Regex;
use serde::Deserialize;
use std::{collections::BTreeSet, path::Path};

type Part = (Option<u64>, String);
type Layout<'a> = (&'a [&'a str], Option<usize>, usize);

const TRAIN: &[Layout<'static>] = &[
    (
        &[
            "part",
            "pr",
            "part head",
            "plan-item keys",
            "writers",
            "part review (family)",
            "ancestor of train head",
        ],
        Some(1),
        2,
    ),
    (
        &["part", "head", "writer (harness)", "review", "keys"],
        None,
        1,
    ),
];
const BATCH: &[Layout<'static>] = &[(&["pr", "plan-item", "head", "merge", "title"], Some(0), 2)];

/// Resolve uniquely abbreviated plan heads before exempting any PR.
pub(super) fn recorded(branch: &str, body: &str) -> BTreeSet<Part> {
    let mut parts = if branch.starts_with("land/train-") {
        planned(body, TRAIN)
    } else if branch.starts_with("batch/") {
        planned(body, BATCH)
    } else {
        return BTreeSet::new();
    };
    if let Some(name) = branch.strip_prefix("batch/") {
        parts.extend(batch_state(branch, name).unwrap_or_default());
    }

    parts
        .into_iter()
        .filter_map(|(pr, prefix)| {
            if valid_oid(&prefix) {
                return Some((pr, prefix));
            }
            let output = git(&["rev-parse", &format!("--disambiguate={prefix}")]).ok()?;
            let output = std::str::from_utf8(&output.stdout).ok()?.trim();
            valid_oid(output).then(|| (pr, output.to_owned()))
        })
        .collect()
}

/// Ignore code fences and accept rows only under one of the recognized tables.
fn planned(body: &str, layouts: &[Layout<'_>]) -> Vec<Part> {
    let marker = Regex::new(r"^ {0,3}(?:`{3,}|~{3,})").unwrap();
    let divider = Regex::new(r"^:?-{3,}:?$").unwrap();
    let head = Regex::new(r"(?i)^(`[0-9a-f]{8,40}`|[0-9a-f]{8,40})(?:[ \t]+\(.+\))?$").unwrap();
    let pr = Regex::new(r"^#([1-9][0-9]*)$").unwrap();
    let folded = Regex::new(r"(?i)\(folded #([1-9][0-9]*)\)$").unwrap();
    let mut fence = None;
    let mut pending: Option<Layout<'_>> = None;
    let mut columns: Option<Layout<'_>> = None;
    let mut parts = Vec::new();
    for line in body.lines() {
        if let Some((ch, width)) = fence {
            let close = line.trim_start_matches(' ');
            let count = close.bytes().take_while(|&b| b == ch).count();
            if line.len() - close.len() <= 3
                && count >= width
                && close[count..].trim_matches([' ', '\t']).is_empty()
            {
                fence = None;
            }
            continue;
        }
        if let Some(run) = marker.find(line) {
            let run = run.as_str().trim_start();
            fence = Some((run.as_bytes()[0], run.len()));
            pending = None;
            columns = None;
            continue;
        }
        let Some(cells) = cells(line) else {
            pending = None;
            columns = None;
            continue;
        };
        if let Some(layout @ (header, _, _)) = pending.take() {
            if cells.len() == header.len() && cells.iter().all(|c| divider.is_match(c)) {
                columns = Some(layout);
                continue;
            }
        }
        if let Some(layout) = layouts.iter().copied().find(|(header, _, _)| {
            cells.len() == header.len()
                && cells
                    .iter()
                    .zip(*header)
                    .all(|(a, b)| a.eq_ignore_ascii_case(b))
        }) {
            columns = None;
            pending = Some(layout);
            continue;
        }
        let Some((header, pr_col, head_col)) = columns else {
            continue;
        };
        if cells.len() != header.len() {
            columns = None;
            continue;
        }
        let Some(sha) = head.captures(cells[head_col]) else {
            continue;
        };
        let number = match pr_col {
            Some(col) => pr.captures(cells[col].trim_matches('`')),
            None => folded.captures(cells[0]),
        }
        .and_then(|captures| captures[1].parse().ok());
        if pr_col.is_none() || number.is_some() {
            parts.push((number, sha[1].trim_matches('`').to_ascii_lowercase()));
        }
    }
    parts
}

/// Split at unescaped table delimiters and preserve the original cell text.
fn cells(line: &str) -> Option<Vec<&str>> {
    let body = line.trim_end().strip_prefix('|')?.strip_suffix('|')?;
    let delimiters = body
        .match_indices('|')
        .filter(|&(index, _)| index == 0 || body.as_bytes()[index - 1] != b'\\')
        .map(|(index, _)| index);
    let mut start = 0;
    let mut result = Vec::new();
    for end in delimiters {
        result.push(body[start..end].trim());
        start = end + 1;
    }
    result.push(body[start..].trim());
    Some(result)
}

#[derive(Deserialize)]
struct Batch {
    branch: String,
    status: String,
    merged: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
struct Merged {
    pr: u64,
    head: String,
}

/// Load the same branch's built or pushed manifest from the Git common directory.
fn batch_state(branch: &str, name: &str) -> Option<Vec<Part>> {
    if name.len() > 48
        || !name.starts_with(|c: char| c.is_ascii_alphanumeric())
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return None;
    }
    let output = git(&["rev-parse", "--path-format=absolute", "--git-common-dir"]).ok()?;
    let dir = std::str::from_utf8(&output.stdout).ok()?.trim();
    let path = Path::new(dir)
        .join("merge-batch")
        .join(format!("{name}.json"));
    let state: Batch = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    if state.branch != branch || !matches!(state.status.as_str(), "built" | "pushed") {
        return None;
    }
    Some(
        state
            .merged
            .into_iter()
            .filter_map(|value| serde_json::from_value::<Merged>(value).ok())
            .filter(|part| valid_oid(&part.head))
            .map(|part| (Some(part.pr), part.head))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folded marker and escaped pipe preserve the inline PR identity.
    #[test]
    fn pre_push_legacy_plan_recognizes_pr_identity_after_an_escaped_pipe() {
        let body = r"| Part | Head | Writer (harness) | Review | Keys |
| --- | --- | --- | --- | --- |
| part \| detail (folded #12) | ABCDEF01 (resolved as part of train) | writer | pass | key |
| part | `12345678` | writer | pass | key |";
        assert_eq!(
            planned(body, TRAIN),
            vec![(Some(12), "abcdef01".into()), (None, "12345678".into())]
        );
    }
}
