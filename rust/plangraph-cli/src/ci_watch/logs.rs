use super::fix_key::{JOB_FAILURE, WORKFLOW_JOB};
use super::github::Github;
use super::main_freeze::Diagnosis;
use regex::Regex;
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};

pub const LOG_CAP: usize = 1024 * 1024;

/// List the jobs of the pinned attempt so a rerun cannot replace its evidence.
pub(super) fn attempt_jobs(
    gh: &mut impl Github,
    run: u64,
    attempt: u64,
) -> super::Result<Vec<serde_json::Value>> {
    gh.pages(
        &format!("actions/runs/{run}/attempts/{attempt}/jobs?per_page=100"),
        Some("jobs"),
    )
}

/// Diagnose a completed attempt, preserving job identities when their logs lack test names.
pub(super) fn diagnose_attempt(
    gh: &mut impl Github,
    run: u64,
    attempt: u32,
) -> super::Result<Diagnosis> {
    let jobs = attempt_jobs(gh, run, u64::from(attempt))?;
    let mut found = Diagnosis::default();
    for job in jobs.iter().filter(|job| super::failed(job)) {
        let log = gh.log(super::number(job, "id")?)?;
        found.incomplete |= log.contains("[log truncated");
        let tests = failures(&log);
        if tests.contains_key(JOB_FAILURE) {
            found
                .jobs_without_tests
                .push(scrub(job["name"].as_str().unwrap_or(WORKFLOW_JOB)));
        } else {
            found.tests.extend(tests.into_keys());
        }
    }
    found.tests.sort_unstable();
    found.tests.dedup();
    found.jobs_without_tests.sort_unstable();
    found.jobs_without_tests.dedup();
    found.incomplete |= found.tests.is_empty() || !found.jobs_without_tests.is_empty();
    Ok(found)
}

/// Remove colour escapes before matching the CI output.
pub(crate) fn plain(log: &str) -> Cow<'_, str> {
    static ANSI: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]").unwrap());
    ANSI.replace_all(log, "")
}

/// Collect binary-qualified Rust and Python selectors for replay.
pub(crate) fn named_failures(log: &str) -> BTreeSet<String> {
    nextest_failures(log)
        .into_iter()
        .chain(failures(log).into_keys().filter(|test| test != JOB_FAILURE))
        .collect()
}

/// Extract fully qualified nextest failures for replay without changing the keeper failure IDs.
pub(super) fn nextest_failures(log: &str) -> BTreeSet<String> {
    let pattern = nextest_pattern("FAIL");
    plain(log)
        .lines()
        .filter_map(|row| nextest_case(&pattern, row))
        .map(|(binary, test)| scrub(&format!("{binary} {test}")))
        .collect()
}

/// Match the entire nextest result row, optionally prefixed with an Actions timestamp.
fn nextest_pattern(label: &str) -> Regex {
    Regex::new(&format!(
        concat!(
            r"^(?:\d{{4}}-\d{{2}}-\d{{2}}T[\d:.]+Z)?[ 	]*{}[ 	]+",
            r"\[[ 	]*\d+(?:\.\d+)?s\][ 	]+(?:\([ 	]*\d+/[ 	]*\d+\)[ 	]+)?",
            r"(\S+)[ 	]+(\S+)[ 	]*$",
        ),
        label
    ))
    .unwrap()
}

/// Accept only a valid nextest binary and exact test selector.
fn nextest_case<'a>(pattern: &Regex, row: &'a str) -> Option<(&'a str, &'a str)> {
    let fields = pattern.captures(row)?;
    let binary = fields.get(1)?.as_str();
    let test = fields.get(2)?.as_str();
    super::train_reds::rust_case(&format!("{binary} {test}"))?;
    Some((binary, test))
}

pub fn scrub(text: &str) -> String {
    let mut text = text.to_owned();
    for pattern in [
        r"(?i)\b[a-z][a-z0-9+.-]*://[^\s/]*@[^\s]+",
        r"(?:gh[pousr]_[A-Za-z0-9_]+|github_pat_[A-Za-z0-9_]+|sk-[A-Za-z0-9_-]+|xox[baprs]-[A-Za-z0-9-]+|AKIA[A-Z0-9]{16})",
        r"\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}",
        r"(?s)-----BEGIN (?:[A-Z]+ )?PRIVATE KEY(?: BLOCK)?-----.*?(?:-----END (?:[A-Z]+ )?PRIVATE KEY(?: BLOCK)?-----|$)",
        r"(?i)(?:bearer\s+|authorization\s*[:=]\s*(?:basic|token)\s+)[^\s,;]+",
        r#"(?i)[A-Za-z0-9_]*(?:token|password|secret|api[_-]?key|access[_-]?key|[_-]key)[A-Za-z0-9_]*[\"']?\s*[=:]\s*[\"']?[^\s,;\"':][^\s,;\"']*"#,
        r"(?i)[?&](?:access_token|token|key|signature)=[^\s&#]+",
    ] {
        text = Regex::new(pattern)
            .unwrap()
            .replace_all(&text, "[REDACTED]")
            .into_owned();
    }
    text
}

/// Extracts named failures and their scrubbed excerpts from a failed CI job log.
pub fn failures(log: &str) -> BTreeMap<String, String> {
    let sanitized = scrub(&plain(log));
    let lines: Vec<_> = sanitized.lines().collect();
    let pytest = Regex::new(r"\b(?:FAILED|ERROR)\s+(.+)$").unwrap();
    let rust = Regex::new(r"\btest\s+(\S+)\s+\.\.\.\s+FAILED\b").unwrap();
    let panic = Regex::new(r"thread '([^']+)' panicked").unwrap();
    let nextest_timeout = nextest_pattern("TIMEOUT");
    let nextest_fail = nextest_pattern("FAIL");
    let mut found = BTreeMap::new();
    for (i, line) in lines.iter().enumerate() {
        let pytest = capture_id(&pytest, line)
            .map(pytest_id)
            .filter(|id| id.contains("::") || id.ends_with(".py"));
        let nextest =
            nextest_case(&nextest_timeout, line).map(|(binary, test)| format!("{binary} {test}"));
        let failed = nextest_case(&nextest_fail, line).map(|(_, test)| test.to_owned());
        let ids = pytest
            .into_iter()
            .chain(
                [&rust, &panic]
                    .into_iter()
                    .filter_map(|re| capture_id(re, line)),
            )
            .filter(|id| *id != "main")
            .map(str::to_owned)
            .chain(nextest)
            .chain(failed);
        for id in ids {
            let start = i.saturating_sub(19);
            let end = (start + 40).min(lines.len());
            found
                .entry(id)
                .or_insert_with(|| scrub(&lines[start..end].join("\n")));
        }
    }
    if found.is_empty() {
        let start = lines.len().saturating_sub(40);
        found.insert(JOB_FAILURE.into(), scrub(&lines[start..].join("\n")));
    }
    found
}

fn capture_id<'a>(regex: &Regex, line: &'a str) -> Option<&'a str> {
    Some(regex.captures(line)?.get(1)?.as_str())
}

/// Read a pytest short-summary ID, keeping parameters and dropping the xdist group suffix.
pub(super) fn pytest_id(rest: &str) -> &str {
    let mut depth = 0usize;
    let end = rest
        .char_indices()
        .find_map(|(index, ch)| {
            match ch {
                '[' => depth += 1,
                ']' => depth = depth.saturating_sub(1),
                ' ' if depth == 0 => return Some(index),
                _ => (),
            }
            None
        })
        .unwrap_or(rest.len());
    let id = &rest[..end];
    let floor = id.rfind(']').max(id.rfind("::")).map_or(0, |at| at + 1);
    match id.rfind('@') {
        Some(at) if at >= floor => &id[..at],
        _ => id,
    }
}

#[cfg(test)]
mod tests {
    use super::{failures, nextest_failures};

    #[test]
    fn nextest_failures_keep_the_original_binary_and_reject_control_arguments() {
        let log = "2026-01-02T03:04:05.1234567Z      FAIL [ 0.002s] ( 1/10) example::alpha tests::fails\n\
                   FAIL [ 0.002s] example::alpha tests::fails\n\
                   FAIL [ 0.002s] --workspace tests::fails\n\
                   FAIL [ 0.002s] example tests::fails --ignored\n\
                   example test wrote FAIL [ 0.002s] example::alpha tests::false_positive\n";
        assert_eq!(
            nextest_failures(log).into_iter().collect::<Vec<_>>(),
            ["example::alpha tests::fails"]
        );
    }

    #[test]
    fn nextest_timeouts_keep_the_binary_and_test_in_the_failure_id() {
        let log = "2026-01-02T03:04:05.1234567Z      TIMEOUT [ 180.002s] ( 1/10) example::alpha tests::waits\n\
                   stack for alpha\n\
                   TIMEOUT [ 180.002s] example::alpha tests::waits\n\
                   TIMEOUT [ 180.003s] ( 2/10) example::beta tests::waits\n\
                   TIMEOUT [ 180.003s] ( 3/10) example alpha::tests::waits\n\
                   SLOW [  60.001s] ( 3/10) example::beta tests::eventually_passes\n\
                   example test wrote TIMEOUT [ 9.00s] example::beta tests::message\n";
        let failed = failures(log);
        assert_eq!(
            failed.keys().map(String::as_str).collect::<Vec<_>>(),
            [
                "example alpha::tests::waits",
                "example::alpha tests::waits",
                "example::beta tests::waits",
            ],
        );
        assert!(failed["example::alpha tests::waits"].contains("stack for alpha"));
    }
}

#[cfg(test)]
mod diagnosis_tests {
    /// CI Watch uses the same bare failure ID for a coloured nextest result and its panic.
    #[test]
    fn nextest_diagnosis_matches_scan_and_flake_keys() {
        let log = "\x1b[31mFAIL\x1b[0m [ 0.01s] example::integration tests::breaks\nthread 'tests::breaks' panicked\nFAIL [ 0.01s] example tests::without_panic";
        let failed = super::failures(log);
        assert_eq!(
            failed.keys().map(String::as_str).collect::<Vec<_>>(),
            ["tests::breaks", "tests::without_panic"]
        );
    }
}
