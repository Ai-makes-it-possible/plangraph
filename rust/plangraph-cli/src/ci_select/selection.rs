//! Map changed paths to CI suites.
use std::path::Path;
use std::sync::LazyLock;

pub(super) use pg_worker_core::ci_docs_only::{committed_paths, KEYS, SUITES};
use regex::Regex;

use super::inputs::{contains as rust_input, worker_input};
use crate::deploy_manifest::scan::UNIT_EXTENSIONS;

const PYTHON: [&str; 4] = ["src/", "tests/", "tools/", "vendor/"];
static SKILL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^skills/(?:.+\.md|[^/]+/evals/evals\.json)\z").unwrap());
/// The files outside ui/ that run the interface's checks: what its job is made of, and what its
/// tests read. A test searches ui/ for paths that lead out of it.
pub(super) const UI_FILES: [&str; 6] = [
    ".github/workflows/tests.yml",
    "rust/plangraph-cli/src/live_page/web_jail.rs",
    "rust/plangraph-cli/src/live_page/web_ui_check.rs",
    "rust/plangraph-cli/tests/owner_web/replies.json",
    "src/plangraph/web/agents_schema.json",
    "tools/new_code_allowlist.txt",
];

/// Whether a change of this path runs the interface's checks.
fn reaches_ui(path: &str) -> bool {
    path.starts_with("ui/") || UI_FILES.contains(&path)
}

/// Whether the path is a source of the planner page, a browser test or pytest's configuration.
fn page_source(path: &str) -> bool {
    [
        "src/plangraph/web/",
        "tests/browser/",
        "vendor/",
        "rust/plangraph-cli/src/live_page",
    ]
    .iter()
    .any(|prefix| path.starts_with(prefix))
        || matches!(
            path,
            "src/plangraph/render.py" | "tests/conftest.py" | "pyproject.toml"
        )
}

/// Whether the browser tests read the path, their fixtures and the renderer's imports included.
/// The `tests/` entries are what `tests/conftest.py` imports, and its quarantine ledger.
pub(super) fn page_input(path: &str) -> bool {
    page_source(path)
        || path.starts_with("src/plangraph/views")
        || matches!(
            path,
            "src/plangraph/__init__.py"
                | "src/plangraph/_loaded_identity.py"
                | "src/plangraph/keeper/__init__.py"
                | "src/plangraph/keeper/credential_guard.py"
                | "src/plangraph/keeper/errors.py"
                | "tests/_keeper_threads.py"
                | "tests/_split_ci_environment.py"
                | "tests/_stray_git_guard.py"
                | "tests/keeper_util.py"
                | "tests/pgtest_shm.py"
                | "tests/win_skips.py"
                | "tests/quarantine.json"
                | "tests/fixtures/ui_snapshot.json"
        )
}

/// Whether `tools/split/build_examples.py` can read the path while it writes `examples/`.
pub(super) fn example_input(path: &str) -> bool {
    ["examples/", "src/plangraph/"]
        .iter()
        .any(|prefix| path.starts_with(prefix))
        || matches!(
            path,
            "tools/split/build_examples.py" | "configuration/opencode/providers.json"
        )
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
        || path.starts_with("ui/")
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
pub(super) fn select(paths: &[String]) -> [bool; 8] {
    let paths: Vec<_> = paths
        .iter()
        .map(|raw| normalize(raw))
        .filter(|p| !p.trim().is_empty())
        .collect();
    if paths.is_empty() {
        return [true; 8];
    }
    if paths.iter().all(|p| p.starts_with(".github/workflows/")) {
        let ui = paths.iter().any(|p| reaches_ui(p));
        return [true, false, true, false, false, false, ui, false];
    }
    let skill_evals = paths
        .iter()
        .any(|p| p.ends_with(".json") && SKILL.is_match(p));
    if paths.iter().any(|p| is_ci_dependency(p) || !is_known(p))
        || (skill_evals && !paths.iter().all(|p| is_text(p)))
    {
        return [true; 8];
    }

    let mut chosen = [false; 8];
    for p in paths {
        chosen[5] |= page_source(&p);
        chosen[2] |= rust_input(&p);
        chosen[3] |= worker_input(&p);
        chosen[6] |= reaches_ui(&p);
        if SKILL.is_match(&p) {
            chosen[0] = true;
        } else if !is_docs(&p) && !p.starts_with("ui/") {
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
pub(super) fn budget(paths: Option<&[String]>, mut selected: [bool; 8]) -> [bool; 8] {
    if selected[7] {
        eprintln!("full run deferred to the train: shared inputs or unavailable diff");
        let paths = paths.unwrap_or_default();
        let known: Vec<_> = paths
            .iter()
            .filter(|p| is_known(p) && !is_ci_dependency(p))
            .cloned()
            .collect();
        selected = if known.is_empty() {
            [false; 8]
        } else {
            select(&known)
        };
        if selected[7] {
            selected = [false; 8];
        }
        selected[0] = true;
        selected[2] |= paths.is_empty() || paths.iter().any(|p| !is_text(p));
    }
    selected[7] = false;
    selected[1] = false;
    selected[5] = false;
    selected[6] = false;
    selected
}

/// Compute affected Rust workspace packages using the shared crate graph.
pub(super) fn packages(root: &Path, paths: &[String], selected: &[bool; 8]) -> Vec<String> {
    if !selected[2]
        || selected[7]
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
