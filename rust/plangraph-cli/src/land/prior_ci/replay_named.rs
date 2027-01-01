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
    /// A `Doc-tests` section: its failed names are doc tests, bound by a `--doc` hint.
    doc: bool,
    doc_hints: Vec<String>,
}

/// The package of a Cargo `-p PKG --doc` rerun hint or failed-target entry.
fn doc_package(line: &str) -> Option<String> {
    let line = line.trim();
    let line = line
        .strip_prefix("error: test failed, to rerun pass ")
        .unwrap_or(line)
        .trim_start_matches("- ");
    let mut words = line
        .strip_prefix('`')?
        .strip_suffix('`')?
        .split_whitespace();
    let (mut package, mut doc) = (None, false);
    while let Some(word) = words.next() {
        match word {
            "-p" | "--package" => package = words.next(),
            "--doc" => doc = true,
            _ => {}
        }
    }
    package.filter(|_| doc).map(str::to_owned)
}

/// A doc test name that goes to the command line as one plain argument.
fn valid_doc(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && !name.starts_with('-')
        && !name.chars().any(char::is_control)
}

fn unbound(name: &str) -> String {
    format!(
        "prior CI: failed test {} binds to no replay target: no rerun hint or failed-target entry names its test target",
        logs::scrub(name)
    )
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

/// The checks of a log, for the tests that expect none on a refusal.
#[cfg(test)]
pub(super) fn named(log: &str) -> BTreeSet<Check> {
    checked(log).unwrap_or_default()
}

/// Collect exact nextest, libtest and pytest selectors from one job. Every failed test name of
/// the log binds to a check; a name that binds to nothing refuses with its name.
pub(super) fn checked(log: &str) -> Result<BTreeSet<Check>, String> {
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
    let (mut listed, mut listed_docs) = (BTreeSet::new(), BTreeSet::new());
    for line in normalized.lines() {
        let text = line.trim_start();
        if text.starts_with("Running ") || text.starts_with("Doc-tests ") {
            sections.push(Section {
                stem: running_stem(text),
                doc: text.starts_with("Doc-tests "),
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
        if let Some(package) = doc_package(line) {
            if text.starts_with('`') {
                listed_docs.insert(package);
            } else if text.starts_with("error: test failed") {
                section.doc_hints.push(package);
            }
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
    let mut loose: Vec<String> = Vec::new();
    for section in sections {
        let names = section.names;
        if section.doc {
            let mut packages: BTreeSet<_> = section.doc_hints.into_iter().collect();
            if packages.is_empty() {
                packages = listed_docs.clone();
            }
            for name in names {
                match packages.first().filter(|_| packages.len() == 1) {
                    Some(package) if valid_doc(&name) => {
                        checks.insert(Check::Doc(format!("{package} {name}")));
                    }
                    _ => return Err(unbound(&name)),
                }
            }
            continue;
        }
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
        let mut yielded = false;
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
            yielded |= exact || checks.contains(&Check::Target(binary_id(binary)));
        }
        if !yielded {
            loose.extend(names);
        }
    }
    // Failures without a hint of their own belong to a listed target nothing else covers.
    // A nextest `FAIL` line already binds the child record of its case.
    loose.retain(|name| {
        let tail = format!(" {name}");
        !checks
            .iter()
            .any(|check| matches!(check, Check::Rust(case) if case.ends_with(&tail)))
    });
    let mut rescued = false;
    for binary in listed.iter().filter(|_| !loose.is_empty()) {
        let id = binary_id(binary);
        if !covered.contains(binary) && train_reds::rust_case(&format!("{id} _")).is_some() {
            rescued = true;
            checks.insert(Check::Target(id));
        }
    }
    match loose.first() {
        Some(name) if !rescued => Err(unbound(name)),
        _ => Ok(checks),
    }
}
