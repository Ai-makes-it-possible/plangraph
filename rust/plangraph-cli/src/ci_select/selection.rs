//! Map changed paths to CI suites.
use std::path::Path;
use std::sync::LazyLock;

use pg_worker_core::git::git_bytes;
use regex::Regex;

use super::inputs::{contains as rust_input, worker_input};
use crate::deploy_manifest::scan::UNIT_EXTENSIONS;

pub(super) const SUITES: [&str; 6] = [
    "pytest",
    "pytest-postgres",
    "rust",
    "rust-worker",
    "rust-spike",
    "browser",
];

pub(super) const KEYS: [&str; 7] = [
    "pytest",
    "pytest-postgres",
    "rust",
    "rust-worker",
    "rust-spike",
    "browser",
    "full",
];

const PYTHON: [&str; 4] = ["src/", "tests/", "tools/", "vendor/"];
static SKILL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^skills/(?:.+\.md|[^/]+/evals/evals\.json)\z").unwrap());
static DOCS_ONLY: LazyLock<(Regex, Regex)> = LazyLock::new(|| {
    let (allowed, denied) = include_str!("docs-only.patterns")
        .trim_end()
        .split_once('\n')
        .unwrap();
    (Regex::new(allowed).unwrap(), Regex::new(denied).unwrap())
});

/// Check the event's committed range against the workflow's file rules and Rust inputs.
pub(super) fn docs_only(root: &Path, event: &str, base: &str, head: &str) -> bool {
    if ![base, head].into_iter().all(|sha| {
        sha.len() == 40
            && sha
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }) {
        return false;
    }
    let range = match event {
        "pull_request" => format!("{base}...{head}"),
        "merge_group" => format!("{base}..{head}"),
        _ => return false,
    };
    let diff = [
        "diff",
        "--name-only",
        "-z",
        "--no-ext-diff",
        "--ignore-submodules=none",
        "--no-renames",
        &range,
        "--",
    ];
    let (allowed, denied) = &*DOCS_ONLY;
    git_bytes(root, &diff).is_ok_and(|diff| {
        !diff.is_empty()
            && std::str::from_utf8(&diff).is_ok_and(|paths| {
                paths.split_terminator('\0').all(|path| {
                    !path.bytes().any(|byte| byte.is_ascii_control())
                        && allowed.is_match(path)
                        && !denied.is_match(path)
                        && !rust_input(path)
                })
            })
    })
}

/// Normalize path separators and redundant leading relative markers.
fn normalize(path: &str) -> String {
    let path = path.replace('\\', "/");
    path.trim_start_matches("./").to_string()
}

/// Return whether the path changes shared CI policy.
fn is_ci_dependency(path: &str) -> bool {
    path.starts_with(".github/") || matches!(path, "requirements-ci.txt" | "tools/ci_select.py")
}

/// Return whether a path normally only affects documentation.
fn is_docs(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or_default();
    path.ends_with(".md")
        || path.starts_with("docs/")
        || name.starts_with("CHANGELOG")
        || pg_worker_core::writer_docs_map::is_policy_path(path)
}

/// Return whether the selector knows how to classify a path.
fn is_known(path: &str) -> bool {
    is_docs(path)
        || SKILL.is_match(path)
        || path.starts_with("rust/")
        || PYTHON.iter().any(|prefix| path.starts_with(prefix))
}

/// Return whether only the text of a document or skill changes.
pub(super) fn is_text(path: &str) -> bool {
    (SKILL.is_match(path) || path.ends_with(".md"))
        && !is_ci_dependency(path)
        && !UNIT_EXTENSIONS.iter().any(|suffix| path.ends_with(suffix))
        && !rust_input(path)
}

/// Select suites for a diff, ordered as KEYS.
pub(super) fn select(paths: &[String]) -> [bool; 7] {
    let paths: Vec<_> = paths
        .iter()
        .map(|raw| normalize(raw))
        .filter(|p| !p.trim().is_empty())
        .collect();
    if paths.is_empty() {
        return [true; 7];
    }
    if paths.iter().all(|p| p.starts_with(".github/workflows/")) {
        return [true, false, true, false, false, false, false];
    }
    let skill_evals = paths
        .iter()
        .any(|p| p.ends_with(".json") && SKILL.is_match(p));
    if paths.iter().any(|p| is_ci_dependency(p) || !is_known(p))
        || (skill_evals && !paths.iter().all(|p| is_text(p)))
    {
        return [true; 7];
    }

    let mut chosen = [false; 7];
    for p in paths {
        chosen[5] |= ["src/plangraph/web/", "tests/browser/", "vendor/"]
            .iter()
            .any(|prefix| p.starts_with(prefix))
            || matches!(
                p.as_str(),
                "tests/conftest.py" | "pyproject.toml" | "src/plangraph/render.py"
            );
        chosen[2] |= rust_input(&p);
        chosen[3] |= worker_input(&p);
        if SKILL.is_match(&p) {
            chosen[0] = true;
        } else if !is_docs(&p) {
            chosen[0] = true;
            chosen[1] = true;
            if p.starts_with("rust/") {
                let spike = p.starts_with("rust/spikes/");
                let standalone_worker = p.starts_with("rust/worker/");
                chosen[4] |= spike;
                chosen[3] |= standalone_worker
                    || ["rust/worker-core/", "rust/pg-spawnd/", "rust/Cargo."]
                        .iter()
                        .any(|prefix| p.starts_with(prefix));
                chosen[2] |= !spike && !standalone_worker;
            }
        }
    }
    chosen
}

/// Bound an affected run to local suites, even when path selection falls back to full.
pub(super) fn budget(paths: Option<&[String]>, mut selected: [bool; 7]) -> [bool; 7] {
    if selected[6] {
        eprintln!("full run deferred to the train: shared inputs or unavailable diff");
        let paths = paths.unwrap_or_default();
        let known: Vec<_> = paths
            .iter()
            .filter(|p| is_known(p) && !is_ci_dependency(p))
            .cloned()
            .collect();
        selected = if known.is_empty() {
            [false; 7]
        } else {
            select(&known)
        };
        if selected[6] {
            selected = [false; 7];
        }
        selected[0] = true;
        selected[2] |= paths.is_empty() || paths.iter().any(|p| !is_text(p));
    }
    selected[6] = false;
    selected[1] = false;
    selected[5] = false;
    selected
}

/// Compute affected Rust workspace packages using the shared crate graph.
pub(super) fn packages(root: &Path, paths: &[String], selected: &[bool; 7]) -> Vec<String> {
    if !selected[2]
        || selected[6]
        || paths
            .iter()
            .any(|p| !p.starts_with("rust/") && rust_input(p))
    {
        return Vec::new();
    }
    let Ok(packages) = crate::fast_check_packages::packages(root, paths, false, false) else {
        return Vec::new();
    };
    let mut names: Vec<_> = packages
        .into_iter()
        .filter(|p| !p.standalone)
        .map(|p| p.name)
        .collect();
    names.sort();
    names
}
