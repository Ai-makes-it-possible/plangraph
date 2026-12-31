//! Select the exact failed tests of one red job from its log.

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

/// One `Running` target of a Cargo log: its failed libtest cases and rerun hints.
#[derive(Default)]
struct Section {
    names: BTreeSet<String>,
    hints: Vec<String>,
    /// The target suffix named by the `Running` line, as `cargo_target` spells it.
    stem: Option<String>,
}

/// `Running tests/x.rs (..)` names `/test/x`; the unit-test lines name `/lib` and `/bin/x`.
fn running_stem(line: &str) -> Option<String> {
    let rest = line.strip_prefix("Running ")?.split(" (").next()?;
    if rest == "unittests src/lib.rs" {
        return Some("/lib".into());
    }
    let (kind, name) = if let Some(name) = rest.strip_prefix("tests/") {
        ("test", name)
    } else {
        ("bin", rest.strip_prefix("unittests src/bin/")?)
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

/// Collect exact nextest, libtest and pytest selectors from one job.
pub(super) fn named(log: &str) -> BTreeSet<Check> {
    static ANSI: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\x1b\[[0-9;]*[A-Za-z]").unwrap());
    let plain = ANSI.replace_all(log, "");
    let mut checks = BTreeSet::new();
    let normalized = plain.lines().map(log_line).collect::<Vec<_>>().join("\n");
    for name in logs::named_failures(&normalized) {
        if train_reds::valid_node(&name) {
            checks.insert(Check::Pytest(name));
        } else if train_reds::rust_case(&name).is_some() {
            checks.insert(Check::Rust(name));
        }
    }
    // Cargo prints its rerun hint before or after the libtest summary of the same target, so a
    // hint binds to the failures of its own `Running` section, not to their order in the log.
    let mut sections = vec![Section::default()];
    let mut listed = BTreeSet::new();
    for line in normalized.lines() {
        let text = line.trim_start();
        if text.starts_with("Running ") || text.starts_with("Doc-tests ") {
            sections.push(Section {
                stem: running_stem(text),
                ..Section::default()
            });
        }
        let section = sections.last_mut().unwrap();
        if let Some(name) = text
            .strip_prefix("test ")
            .and_then(|rest| rest.strip_suffix(" ... FAILED"))
        {
            section.names.insert(name.to_owned());
        }
        if let Some(binary) = cargo_target(line) {
            if text.starts_with('`') {
                listed.insert(binary);
            } else if text.starts_with("error: test failed") {
                section.hints.push(binary);
            }
        }
    }
    let mut covered = BTreeSet::new();
    let mut unbound = false;
    for section in sections {
        let names = section.names;
        // Without its own hint a target is named by its `Running` line and the final failed list.
        let mut found = section.hints;
        if let (true, Some(stem), false) = (found.is_empty(), &section.stem, names.is_empty()) {
            let mut same = listed
                .iter()
                .filter(|binary| binary.ends_with(stem.as_str()));
            if let (Some(binary), None) = (same.next(), same.next()) {
                found.push(binary.clone());
            }
        }
        let hints: BTreeSet<_> = found
            .into_iter()
            .filter(|binary| listed.is_empty() || listed.contains(binary))
            .collect();
        unbound |= hints.is_empty() && !names.is_empty();
        let single = (hints.len() == 1).then(|| hints.first().unwrap());
        for binary in &hints {
            let id = binary_id(binary);
            covered.insert(binary.clone());
            // One hint and named failures bind exactly; any other shape replays the whole target.
            let selectors: Vec<_> = single
                .filter(|_| !names.is_empty())
                .map(|_| names.iter().map(|name| format!("{id} {name}")).collect())
                .unwrap_or_default();
            let mut exact = false;
            for selector in selectors
                .into_iter()
                .filter(|s| train_reds::rust_case(s).is_some())
            {
                exact = true;
                checks.insert(Check::Rust(selector));
            }
            if !exact && train_reds::rust_case(&format!("{id} _")).is_some() {
                checks.insert(Check::Target(id));
            }
        }
    }
    // Failures without a hint of their own belong to a listed target nothing else covers.
    for binary in listed.iter().filter(|_| unbound) {
        let id = binary_id(binary);
        if !covered.contains(binary) && train_reds::rust_case(&format!("{id} _")).is_some() {
            checks.insert(Check::Target(id));
        }
    }
    checks
}
