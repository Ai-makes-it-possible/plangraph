//! Documentation map matching for writer heads and CI ranges.
use crate::changelog_docs::{diff, git, merge_base, resolve, text_lines, MissingDocs, Report};
use crate::writer_docs_coverage;
pub use crate::writer_docs_coverage::render_unmapped;
pub use crate::writer_docs_map_snapshot::fragment_path;
use crate::writer_docs_map_snapshot::{
    at_revision, load, Rule, Snapshot, DIRECTORY, LEGACY, POLICY,
};
use chrono::{Datelike, Local, NaiveDate, Weekday};
use regex::Regex;
use std::{
    collections::{BTreeSet, HashSet},
    path::Path,
};

/// Shared references covered by the corresponding per-item documentation areas.
pub const DOC_AREAS: [(&str, &str); 3] = [
    ("contributing", "CONTRIBUTING.md"),
    ("keeper", "docs/KEEPER.md"),
    ("spawner", "docs/SPAWNER.md"),
];

type ParsedRule = (usize, String, Vec<String>);

/// Parse an ISO date using the legacy gate date syntax.
pub(super) fn iso_date(text: &str) -> Option<NaiveDate> {
    // Python date.fromisoformat also accepts compact dates and ISO week dates.
    let syntax = Regex::new(r"^(?:[0-9]{4}-[0-9]{2}-[0-9]{2}|[0-9]{8}|[0-9]{4}-W[0-9]{2}(?:-[1-7])?|[0-9]{4}W[0-9]{2}[1-7]?)$").unwrap();
    if !syntax.is_match(text) {
        return None;
    }
    let compact = text.replace('-', "");
    let year = compact[..4].parse().ok()?;
    if year == 0 {
        return None;
    }
    if compact.contains('W') {
        let day = compact.get(7..).filter(|d| !d.is_empty()).unwrap_or("1");
        let weekday = [
            Weekday::Mon,
            Weekday::Tue,
            Weekday::Wed,
            Weekday::Thu,
            Weekday::Fri,
            Weekday::Sat,
            Weekday::Sun,
        ][day.parse::<usize>().ok()? - 1];
        NaiveDate::from_isoywd_opt(year, compact[5..7].parse().ok()?, weekday)
            .filter(|d| (1..=9999).contains(&d.year()))
    } else {
        NaiveDate::from_ymd_opt(
            year,
            compact[4..6].parse().ok()?,
            compact[6..].parse().ok()?,
        )
    }
}

#[cfg(test)]
pub(crate) fn parse_docs_map(text: &str) -> (Option<NaiveDate>, Vec<ParsedRule>, Vec<String>) {
    parse_named_map(text, LEGACY)
}

/// Parse legacy rule syntax with the source file attached to diagnostics.
pub(super) fn parse_named_map(
    text: &str,
    filename: &str,
) -> (Option<NaiveDate>, Vec<ParsedRule>, Vec<String>) {
    let mut date = None;
    let mut rules = Vec::new();
    let mut errors = Vec::new();
    let directive = Regex::new(r"^#\s*enforce-after:\s*(\S+)").unwrap();
    for (i, raw) in text_lines(text).enumerate() {
        let line = raw.trim();
        let prefix = format!("{filename}:{}", i + 1);
        if line.is_empty() {
            continue;
        }
        if line.starts_with('#') {
            if let Some(c) = directive.captures(line) {
                match iso_date(&c[1]) {
                    Some(d) => date = Some(d),
                    None => errors.push(format!(
                        "{prefix}: malformed enforce-after date: '{}'",
                        &c[1]
                    )),
                }
            }
            continue;
        }
        if let Some((pattern, docs)) = line.split_once(" -> ") {
            let docs: Vec<_> = docs
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            if !pattern.trim().is_empty() && !docs.is_empty() {
                rules.push((i + 1, pattern.trim().to_owned(), docs));
                continue;
            }
        }
        errors.push(format!(
            "{prefix}: malformed rule: want '<glob> -> <doc>', got: '{line}'"
        ));
    }
    (date, rules, errors)
}

/// Compile a segment-aware source glob.
pub(crate) fn glob_to_regex(mut pattern: &str) -> Result<Regex, String> {
    let mut out = String::from(r"\A");
    while !pattern.is_empty() {
        if let Some(rest) = pattern.strip_prefix("**/") {
            out.push_str("(?:.*/)?");
            pattern = rest;
        } else if let Some(rest) = pattern.strip_prefix("**") {
            out.push_str(".*");
            pattern = rest;
        } else {
            let c = pattern.chars().next().unwrap();
            out.push_str(&match c {
                '*' => "[^/]*".into(),
                '?' => "[^/]".into(),
                _ => regex::escape(&c.to_string()),
            });
            pattern = &pattern[c.len_utf8()..];
        }
    }
    Regex::new(&(out + r"\z")).map_err(|_| "docs-map glob compilation failed".into())
}

/// Validate a merged policy and preserve fragment adoption from either parent.
pub fn validate_merge(root: &Path, parents: &[&str], merged: &str) -> Result<Vec<String>, String> {
    let mut snapshot = read(root, "merged", merged)?;
    for parent in parents {
        let prior = read(root, "parent", parent)?;
        let mut errors = Vec::new();
        if !snapshot.fragmented && prior.fragmented {
            errors.push(format!("{POLICY}:1: fragment policy marker was removed"));
        }
        writer_docs_coverage::audit(root, parent, &prior, &snapshot, &mut errors)?;
        snapshot.errors.extend(errors);
    }
    if !snapshot.errors.is_empty() {
        return Err(at_revision(
            &snapshot.errors.join("; "),
            "merged",
            merged,
            snapshot.fragmented,
        ));
    }
    Ok(snapshot.warnings)
}

/// Return the normalized, sorted map for inspection and migration parity checks.
pub fn render(root: &Path, revision: &str) -> Result<String, String> {
    let revision = crate::changelog_docs::resolve(root, revision)?;
    let snapshot = read(root, "head", &revision)?;
    if !snapshot.errors.is_empty() {
        return Err(snapshot.errors.join("\n"));
    }
    let mut text = snapshot
        .date
        .map(|date| format!("# enforce-after: {date}\n"))
        .unwrap_or_default();
    for rule in snapshot.rules {
        text.push_str(&format!("{} -> {}\n", rule.source, rule.docs.join(", ")));
    }
    Ok(text)
}

#[cfg(any(test, feature = "test-support"))]
pub use crate::writer_docs_map_snapshot::checkout_rules;

/// Classify both generations of mapping files as repository policy.
pub fn is_policy_path(path: &str) -> bool {
    matches!(path, LEGACY | DIRECTORY)
        || path
            .strip_prefix(DIRECTORY)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Return the policy-path expression for consumers that match an entire normalized path.
pub fn path_pattern() -> String {
    format!(
        "(?:{}|{}(?:/.*)?)",
        regex::escape(LEGACY),
        regex::escape(DIRECTORY)
    )
}

/// Check the writer's committed head policy without adding obligations from retired rules.
pub(crate) fn check(root: &Path, base: &str, head: &str) -> Result<(), String> {
    check_on(root, base, head, Local::now().date_naive())
}

/// Apply the head-only writer check with an explicit calendar date.
pub(crate) fn check_on(
    root: &Path,
    base: &str,
    head: &str,
    today: NaiveDate,
) -> Result<(), String> {
    let head = resolve(root, head)?;
    let base = merge_base(root, &resolve(root, base)?, &head)?;
    let snapshot = read(root, "head", &head)?;
    let mut errors = Vec::new();
    append_diagnostics(
        &mut errors,
        snapshot.errors.iter(),
        &snapshot,
        "head",
        &head,
    );
    if errors.is_empty() && !snapshot.fragmented {
        ensure_fragment_policy(root, &base, &head, &snapshot, &mut errors)?;
    }
    let prior = read(root, "merge-base", &base)?;
    writer_docs_coverage::audit(root, &base, &prior, &snapshot, &mut errors)?;
    if snapshot.present && snapshot.date.is_none_or(|day| today >= day) {
        let changed = diff(root, &base, &head, false)?;
        let added = diff(root, &base, &head, true)?;
        for item in missing_docs(&snapshot.rules, &snapshot.rules, &changed, &added)? {
            errors.push(format!(
                "{} -> {} (matches '{}')",
                item.path,
                item.rule.docs.join(", "),
                item.rule.source
            ));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

/// Audit the base and head against the same diff while retaining independent mapping obligations.
pub(super) fn evaluate_range(
    root: &Path,
    base_rev: &str,
    head_rev: &str,
    today: NaiveDate,
    changed: &[String],
    added: &[String],
    report: &mut Report,
) -> Result<(), String> {
    let base = read(root, "merge-base", base_rev)?;
    let head = read(root, "head", head_rev)?;
    for (label, revision, snapshot) in [("merge-base", base_rev, &base), ("head", head_rev, &head)]
    {
        append_diagnostics(
            &mut report.docs_errors,
            snapshot.errors.iter(),
            snapshot,
            label,
            revision,
        );
        append_diagnostics(
            &mut report.docs_warnings,
            snapshot.warnings.iter(),
            snapshot,
            label,
            revision,
        );
    }
    if base.fragmented && !head.fragmented {
        report.docs_errors.push(at_revision(
            &format!("{POLICY}:1: fragment policy marker was removed"),
            "head",
            head_rev,
            true,
        ));
    } else if !head.fragmented {
        ensure_fragment_policy(root, base_rev, head_rev, &head, &mut report.docs_errors)?;
    }
    writer_docs_coverage::audit(root, base_rev, &base, &head, &mut report.docs_errors)?;
    report.unmapped_sources = head.unmapped.as_ref().map(BTreeSet::len);
    let rules = base.rules.union(&head.rules).cloned().collect();
    let enforced = [&base, &head]
        .into_iter()
        .filter(|snapshot| snapshot.present)
        .any(|snapshot| snapshot.date.is_none_or(|day| today >= day));
    for item in missing_docs(&rules, &head.rules, changed, added)? {
        let gap = MissingDocs {
            path: item.path.to_owned(),
            source: item.rule.source.clone(),
            docs: item.rule.docs.clone(),
        };
        if enforced {
            report.docs_errors.push(gap.to_string());
            report.missing_docs.push(gap);
        } else {
            report.docs_warnings.push(gap.to_string());
        }
    }
    Ok(())
}

/// Preserve fragment adoption even when both endpoints use legacy policy or no policy.
fn ensure_fragment_policy(
    root: &Path,
    base: &str,
    head: &str,
    snapshot: &Snapshot,
    errors: &mut Vec<String>,
) -> Result<(), String> {
    let history = git(
        root,
        &[
            "log",
            "--full-history",
            "-1",
            "--format=%H",
            &format!("{base}..{head}"),
            "--",
            POLICY,
        ],
    )?;
    let base_marker = git(root, &["ls-tree", "--name-only", base, "--", POLICY])?;
    if !snapshot.fragmented && (!history.is_empty() || !base_marker.is_empty()) {
        errors.push(at_revision(
            &format!("{POLICY}:1: fragment policy marker was removed"),
            "head",
            head,
            true,
        ));
    }
    Ok(())
}

/// Load and label any Git or UTF-8 read failure at its exact revision.
fn read(root: &Path, label: &str, revision: &str) -> Result<Snapshot, String> {
    load(root, revision)
        .map_err(|message| at_revision(&message, label, revision, message.contains("docs-map.d")))
}

/// Attach revision metadata to snapshot diagnostics.
fn append_diagnostics<'a>(
    output: &mut Vec<String>,
    messages: impl Iterator<Item = &'a String>,
    snapshot: &Snapshot,
    label: &str,
    revision: &str,
) {
    output
        .extend(messages.map(|message| at_revision(message, label, revision, snapshot.fragmented)));
}

struct MissingDoc<'a> {
    path: &'a str,
    rule: &'a Rule,
}

/// Each matching rule requires one listed doc, with added area fragments covering the reference.
fn missing_docs<'a>(
    rules: &'a BTreeSet<Rule>,
    head: &BTreeSet<Rule>,
    changed: &'a [String],
    added: &[String],
) -> Result<Vec<MissingDoc<'a>>, String> {
    let fragment =
        Regex::new(r"\Adocs/([^/]+)/[A-Z][A-Z0-9_-]*\.md\z").expect("valid fragment pattern");
    let mut covered: HashSet<_> = changed.iter().map(String::as_str).collect();
    for path in added {
        if let Some(captures) = fragment.captures(path) {
            covered.extend(
                DOC_AREAS
                    .iter()
                    .filter_map(|(area, doc)| (*area == &captures[1]).then_some(*doc)),
            );
        }
    }
    let mut missing = Vec::new();
    for rule in rules {
        let rx = glob_to_regex(&rule.source)?;
        if rule.docs.iter().any(|doc| covered.contains(doc.as_str())) {
            continue;
        }
        for path in changed {
            let workspace_manifest = matches!(path.as_str(), "rust/Cargo.toml" | "rust/Cargo.lock");
            if (!workspace_manifest || head.contains(rule)) && rx.is_match(path) {
                missing.push(MissingDoc { path, rule });
            }
        }
    }
    missing.sort_by_key(|item| (item.path, &item.rule.source, &item.rule.docs));
    Ok(missing)
}
