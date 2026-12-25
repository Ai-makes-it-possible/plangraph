//! Shared committed-range rules and verdict for spec-only CI.
use std::{path::Path, sync::LazyLock};

use regex::Regex;
use serde_json::Value;

use crate::git::{git, git_bytes};

/// Verify the selector's coordinates and require the always-on policy checks on the docs-only path.
pub fn verdict(
    root: &Path,
    needs: &Value,
    event: &str,
    base: &str,
    head: &str,
) -> Result<(), String> {
    let outputs = &needs["select"]["outputs"];
    if outputs["base"] != base
        || outputs["docs-only-head"] != head
        || !committed_paths(root, event, base, head).is_ok_and(|paths| spec_only_paths(&paths))
    {
        return Err(format!(
            "docs-only selection is unverified for {head} against {base}"
        ));
    }
    if KEYS
        .into_iter()
        .chain([
            "affected",
            "tested",
            "duplicate",
            "evidence",
            "rust-packages",
            "windows-required",
        ])
        .any(|key| {
            outputs[key]
                .as_str()
                .is_some_and(|value| !value.is_empty() && value != "false")
        })
    {
        return Err("docs-only selection also requested other suites or reuse".into());
    }
    for name in std::iter::once("select").chain(ALWAYS) {
        if needs[name]["result"] != "success" {
            return Err(failure(name, &needs[name]));
        }
    }
    for (name, job) in needs.as_object().ok_or("bad needs json")? {
        if job["result"] != "success" && job["result"] != "skipped" {
            return Err(failure(name, job));
        }
    }
    Ok(())
}

/// Describe a failed or absent result for a required job.
pub fn failure(name: &str, job: &Value) -> String {
    let result = &job["result"];
    if result.is_null() {
        format!("{name}: missing")
    } else if let Some(result) = result.as_str() {
        format!("{name}: {result}")
    } else {
        format!("{name}: {result}")
    }
}

/// Policy jobs required even when suite selection is empty.
pub const ALWAYS: [&str; 4] = ["scrub", "file-size", "new-code-lang", "changelog-docs"];

pub const SUITES: [&str; 7] = [
    "pytest",
    "pytest-postgres",
    "rust",
    "rust-worker",
    "rust-spike",
    "browser",
    "ui",
];

pub const KEYS: [&str; 8] = [
    "pytest",
    "pytest-postgres",
    "rust",
    "rust-worker",
    "rust-spike",
    "browser",
    "ui",
    "full",
];

static DOCS_ONLY: LazyLock<(Regex, Regex)> = LazyLock::new(|| {
    let (allowed, denied) = include_str!("../../plangraph-cli/src/ci_select/docs-only.patterns")
        .trim_end()
        .split_once('\n')
        .unwrap();
    (Regex::new(allowed).unwrap(), Regex::new(denied).unwrap())
});

/// Files embedded by the docs-only rules and the Rust selector.
pub const SOURCE_INPUTS: [&str; 2] = [
    "rust/plangraph-cli/src/ci_select/docs-only.patterns",
    "rust/plangraph-cli/src/ci_select/rust-inputs.txt",
];

/// Match the nonempty spec and changelog class in both CI and writer fast checks.
pub fn spec_only_paths(paths: &[String]) -> bool {
    let (allowed, denied) = &*DOCS_ONLY;
    !paths.is_empty()
        && paths.iter().all(|path| {
            !path.bytes().any(|byte| byte.is_ascii_control())
                && allowed.is_match(path)
                && !denied.is_match(path)
                && !registered_input(path)
        })
}

/// Whether a change can leave a skill link dead: any Markdown page, every file of the spec and
/// changelog folders and the decision index. CI and writer fast checks share it, and it does not
/// depend on whether the change is docs only.
pub fn skill_links_can_break(paths: &[String]) -> bool {
    paths.iter().any(|path| {
        path.ends_with(".md")
            || path.starts_with("docs/specs/")
            || path.starts_with("changelog.d/")
            || path == "tools/new_code_decisions_index.txt"
    })
}

/// Decode the exact committed diff, including both names of renames and requiring an ancestral queue base.
pub fn committed_paths(
    root: &Path,
    event: &str,
    base: &str,
    head: &str,
) -> Result<Vec<String>, String> {
    if ![base, head].into_iter().all(is_full_sha) {
        return Err("CI comparison requires full base and head SHAs".into());
    }
    let range = match event {
        "pull_request" => format!("{base}...{head}"),
        "merge_group" => {
            git(
                root,
                &[
                    "--no-replace-objects",
                    "merge-base",
                    "--is-ancestor",
                    base,
                    head,
                ],
            )
            .map_err(|_| format!("CI comparison base {base} is unreachable from {head}"))?;
            format!("{base}..{head}")
        }
        _ => return Err(format!("unsupported CI comparison event {event}")),
    };
    let diff = [
        "--no-replace-objects",
        "diff",
        "--name-only",
        "-z",
        "--no-ext-diff",
        "--ignore-submodules=none",
        "--no-renames",
        &range,
        "--",
    ];
    let bytes = git_bytes(root, &diff).map_err(|error| error.to_string())?;
    let paths = std::str::from_utf8(&bytes).map_err(|error| error.to_string())?;
    if !paths.is_empty() && !paths.ends_with('\0') {
        return Err("CI comparison returned an unterminated path".into());
    }
    paths
        .split_terminator('\0')
        .map(|path| {
            if path.is_empty() || path.bytes().any(|byte| byte.is_ascii_control()) {
                Err("CI comparison returned an invalid path".into())
            } else {
                Ok(path.to_owned())
            }
        })
        .collect()
}

/// Validate a full lowercase ASCII hexadecimal Git SHA.
pub fn is_full_sha(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

const REGISTRY: &str = include_str!("../../plangraph-cli/src/ci_select/rust-inputs.txt");

/// Read the same path patterns that the workflow checks before building Rust.
pub fn registered() -> impl Iterator<Item = &'static str> {
    REGISTRY
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
}

/// Whether a build or test reads the path, under any tag. Such a change is never docs only.
pub fn registered_input(path: &str) -> bool {
    registered_for(path, |_| true)
}

/// Match the registry globs of the accepted tags; a line without a tag has the empty one.
pub fn registered_for(path: &str, accepts: impl Fn(&str) -> bool) -> bool {
    registered().any(|line| {
        let (tag, pattern) = line.split_once(' ').unwrap_or(("", line));
        if !accepts(tag) {
            false
        } else if let Some(prefix) = pattern.strip_suffix("/**") {
            path.strip_prefix(prefix)
                .is_some_and(|tail| tail.starts_with('/'))
        } else if let Some((prefix, suffix)) = pattern.split_once('*') {
            path.strip_prefix(prefix)
                .is_some_and(|tail| tail.ends_with(suffix))
        } else {
            path == pattern
        }
    })
}
