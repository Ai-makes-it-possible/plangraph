//! Bind every failed test of one red job's log to its package, test binary and name.
//!
//! A receipt may exist only when each failure of the step is bound that way. Whatever does not
//! fit (a name without a hint of its own, a hint without a name, two hints for one target, a
//! second failure in the repository-guards step) refuses, as main does, and names the way out:
//! a new green CI run of the branch.

use super::Check;
use crate::ci_watch::{logs, train_reds};
use crate::fast_checks::red::cargo_target;
use std::{collections::BTreeSet, sync::LazyLock};

/// Strip forge timestamps and terminal colors before processing libtest records.
fn log_line(line: &str) -> &str {
    let line = line
        .splitn(3, '\t')
        .nth(2)
        .filter(|text| text.starts_with(|c: char| c.is_ascii_digit()))
        .unwrap_or(line);
    line.split_once(' ')
        .filter(|(stamp, _)| stamp.as_bytes().get(10) == Some(&b'T') && stamp.ends_with('Z'))
        .map_or(line, |(_, text)| text)
}

/// One `Running` target of a Cargo log: its top-level failed cases and its rerun hints.
#[derive(Default)]
struct Target {
    /// The suffix the `Running` line gives the target, as `cargo_target` spells it.
    stem: Option<String>,
    names: BTreeSet<String>,
    hints: BTreeSet<String>,
    /// A summary said `FAILED`, or a hint could not be read as a test target.
    failed: bool,
}

/// `Running tests/x.rs (..)` names `/test/x`; the unit-test lines name `/lib` and `/bin/x`.
fn running_stem(line: &str) -> Option<String> {
    let rest = line.strip_prefix("Running ")?.split(" (").next()?;
    if rest == "unittests src/lib.rs" {
        return Some("/lib".into());
    }
    let (kind, name) = match rest.strip_prefix("tests/") {
        Some(name) => ("test", name),
        None => ("bin", rest.strip_prefix("unittests src/bin/")?),
    };
    Some(format!("/{kind}/{}", name.strip_suffix(".rs")?))
}

/// The nextest binary ID of a Cargo hint target.
fn binary_id(target: &str) -> String {
    target
        .strip_suffix("/lib")
        .map(str::to_owned)
        .unwrap_or_else(|| target.replace("/test/", "::").replace("/bin/", "::bin/"))
}

fn refuse(reason: impl std::fmt::Display) -> String {
    format!("prior CI: {reason}; a new green CI run of this branch clears it")
}

/// A line of the guards step that reports a failure which is not a named test.
fn other_failure(line: &str) -> bool {
    let text = line.trim();
    let test = text.starts_with("test ") || text.starts_with("test result: FAILED");
    let hint = text.starts_with("error: test failed, to rerun pass")
        || text.starts_with("##[error]Process completed");
    !test && !hint && (text.contains("FAIL") || text.starts_with("error"))
}

/// The checks of a log, for the tests that expect none on a refusal.
#[cfg(test)]
pub(super) fn named(log: &str) -> BTreeSet<Check> {
    checked(log, false).unwrap_or_default()
}

/// Collect exact nextest, libtest and pytest selectors from one job. `guard` says the failed
/// step is the repository-guards step.
pub(super) fn checked(log: &str, guard: bool) -> Result<BTreeSet<Check>, String> {
    static ANSI: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\x1b\[[0-9;]*[A-Za-z]").unwrap());
    let plain = ANSI.replace_all(log, "");
    let normalized = plain.lines().map(log_line).collect::<Vec<_>>().join("\n");
    if let Some(line) = normalized.lines().find(|line| guard && other_failure(line)) {
        return Err(refuse(format!(
            "the guards step failed beyond named tests ({})",
            logs::scrub(line.trim())
        )));
    }
    let mut checks = BTreeSet::new();
    for name in logs::named_failures(&normalized) {
        if train_reds::valid_node(&name) {
            checks.insert(Check::Pytest(name));
        } else if train_reds::rust_case(&name).is_some() {
            checks.insert(Check::Rust(name));
        }
    }
    let mut targets = vec![Target::default()];
    for line in normalized.lines() {
        let text = line.trim_start();
        if text.starts_with("Running ") || text.starts_with("Doc-tests ") {
            targets.push(Target {
                stem: running_stem(text),
                failed: text.starts_with("Doc-tests "),
                ..Target::default()
            });
            continue;
        }
        let target = targets.last_mut().unwrap();
        // Only a record at the start of a line is this target's own: captured output of a
        // test is indented or belongs to a child run.
        if let Some(name) = line
            .strip_prefix("test ")
            .and_then(|rest| rest.strip_suffix(" ... FAILED"))
        {
            target.names.insert(name.to_owned());
        }
        target.failed |= line.starts_with("test result: FAILED");
        if text.starts_with("error: test failed, to rerun pass") {
            let binary = cargo_target(line);
            target.failed |= binary.is_none();
            target.hints.extend(binary);
        }
    }
    for target in targets {
        if target.names.is_empty() && !target.failed && target.hints.is_empty() {
            continue;
        }
        let mut hints = target.hints.iter();
        let (Some(hint), None) = (hints.next(), hints.next()) else {
            return Err(refuse(
                "a failed test target has no single rerun hint of its own",
            ));
        };
        if target
            .stem
            .as_ref()
            .is_some_and(|stem| !hint.ends_with(stem.as_str()))
        {
            return Err(refuse(format!(
                "the rerun hint {} does not match its test target",
                logs::scrub(hint)
            )));
        }
        if target.names.is_empty() {
            return Err(refuse(format!(
                "{} failed with no named test",
                logs::scrub(hint)
            )));
        }
        for name in &target.names {
            let selector = format!("{} {name}", binary_id(hint));
            if train_reds::rust_case(&selector).is_none() {
                return Err(refuse(format!(
                    "failed test {} has no exact selector",
                    logs::scrub(name)
                )));
            }
            checks.insert(Check::Rust(selector));
        }
    }
    Ok(checks)
}
