//! Map changed paths to CI suites.
use std::path::Path;
use std::sync::LazyLock;

pub(super) use pg_worker_core::ci_docs_only::{committed_paths, KEYS, SUITES};
use pg_worker_core::git::{git, git_bytes};
use regex::Regex;

use super::inputs::{contains as rust_input, database_page, worker_input};
use crate::deploy_manifest::scan::UNIT_EXTENSIONS;
use crate::fast_check_packages::{packages as affected_packages, workspace_wide};

const PYTHON: [&str; 4] = ["src/", "tests/", "tools/", "vendor/"];
static SKILL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^skills/(?:.+\.md|[^/]+/evals/evals\.json)\z").unwrap());
/// The files outside ui/ that run the interface's checks: what its job is made of, and what its
/// tests read. A test searches ui/ for paths that lead out of it.
pub(super) const UI_FILES: [&str; 8] = [
    ".github/workflows/tests.yml",
    "rust/plangraph-cli/src/live_page/web_jail.rs",
    "rust/plangraph-cli/src/live_page/web_ui_check.rs",
    "rust/plangraph-cli/src/live_page/web_ui_fit.rs",
    "rust/plangraph-cli/src/live_page/web_ui_kept.rs",
    "rust/plangraph-cli/tests/owner_web/replies.json",
    "src/plangraph/web/agents_schema.json",
    "tools/new_code_allowlist.txt",
];

/// Whether a change of this path runs the interface's checks.
fn reaches_ui(path: &str) -> bool {
    [
        "ui/",
        "rust/pg-page-check/",
        "rust/plangraph-cli/src/owner_web/",
        "rust/plangraph-cli/tests/owner_web/",
        "rust/worker-core/src/test_postgres",
        "src/plangraph/keeper/",
        "src/plangraph/fleet_bus/",
        "src/plangraph/inbox/",
    ]
    .iter()
    .any(|prefix| path.starts_with(prefix))
        || UI_FILES.contains(&path)
        || matches!(
            path,
            "rust/plangraph-cli/Cargo.toml"
                | "rust/plangraph-cli/tests/owner_web.rs"
                | "rust/test_support/keeper_postgres.rs"
                | "rust/test_support/python.rs"
                | "rust/test_support/cargo_manifest.rs"
                | "deploy/keeper-proxy/nginx.conf"
                | "src/plangraph/__init__.py"
                | "src/plangraph/_loaded_identity.py"
                | "src/plangraph/views.py"
                | "src/plangraph/views_graph.py"
                | "tools/pgtest.py"
        )
}

/// Whether the path is a source of the planner page, a browser test or pytest's configuration.
fn page_source(path: &str) -> bool {
    [
        "src/plangraph/web/",
        "tests/browser/",
        "vendor/",
        "rust/plangraph-cli/src/live_page",
        "rust/pg-page-check/",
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

/// Whether a change affects the Keeper batch graph or lease lifecycle on PostgreSQL.
fn keeper_batch_input(path: &str) -> bool {
    [
        "rust/plangraph-cli/src/keeper_policy/refresh_preview/python/batch_graph/",
        "rust/plangraph-cli/src/keeper_policy/refresh_preview/python/spawner_claims/",
        "rust/plangraph-cli/tests/keeper_batch_graph/",
        "rust/plangraph-cli/tests/keeper_storage_schema/",
    ]
    .iter()
    .any(|prefix| path.starts_with(prefix))
        || matches!(
            path,
            "rust/plangraph-cli/src/keeper_policy/refresh_preview.rs"
                | "rust/plangraph-cli/src/keeper_policy/refresh_preview/python/batch_graph.rs"
                | "rust/plangraph-cli/src/keeper_policy/refresh_preview/python/daemon.rs"
                | "rust/plangraph-cli/src/keeper_policy/refresh_preview/python/deployment.rs"
                | "rust/plangraph-cli/src/keeper_policy/refresh_preview/python/spawner_claims.rs"
                | "rust/plangraph-cli/src/keeper_policy/refresh_preview/python/claim_activity.rs"
                | "rust/plangraph-cli/src/keeper_policy/refresh_preview/python/claim_activity/bindings.rs"
                | "rust/pg-spawnd/src/batch_launch_claim.rs"
                | "rust/pg-spawnd/src/batch_launch_claim_postgres_tests.rs"
                | "rust/pg-spawnd/src/batch_claim_watch.rs"
                | "rust/pg-spawnd/src/batch_claim_services.rs"
                | "rust/pg-spawnd/src/lane_keeper.rs"
                | "rust/pg-spawnd/src/native_batch_services.rs"
                | "rust/plangraph-cli/src/keeper_policy/refresh_preview/python/keeper_rules/claim_activity_tests.rs"
                | "rust/plangraph-cli/src/keeper_policy/refresh_preview/python/keeper_rules/claim_activity_tests/spawner_claims.rs"
                | "rust/plangraph-cli/src/keeper_policy/refresh_preview/python/keeper_rules/claim_activity_tests/spawner_claims_dispatch.rs"
                | "rust/plangraph-cli/src/keeper_policy/refresh_preview/python/keeper_rules/claim_activity_tests/spawner_claims_regressions.rs"
                | "rust/plangraph-cli/src/site/keeper_as.rs"
                | "rust/plangraph-cli/tests/keeper_storage_schema.rs"
                | "rust/worker-core/src/run/chain_record.rs"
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

/// Apply the regular PR suite rules to its affected paths.
pub(super) fn pr_suites(paths: Option<&[String]>, selected: [bool; 8]) -> [bool; 8] {
    // The budget defers the interface checks to the queue; a change that reaches them runs them.
    let ui = selected[6];
    let mut selected = budget(paths, selected);
    selected[6] = ui;
    let paths = paths.unwrap_or_default();
    selected[1] = paths
        .iter()
        .any(|path| example_input(path) || keeper_batch_input(path));
    selected[5] = paths.iter().any(|path| page_input(path));
    selected
}

/// Text that only the Rust tests read beside its own checks: a capability declaration, a mapping of
/// changed files to documents, a registered page. A page can also be read by a database test.
fn rust_text(path: &str) -> bool {
    (path.starts_with("capabilities.d/") && path.ends_with(".toml"))
        || (is_docs(path) && rust_input(path) && !is_ci_dependency(path))
}

/// A queue comparison may narrow coverage only for known, suite-specific inputs.
fn queue_shared(path: &str) -> bool {
    is_ci_dependency(path)
        || rust_input(path)
        || workspace_wide(path)
        || path.contains('\\')
        || path.starts_with("rust/plangraph-cli/src/ci_select/")
        || path.starts_with("rust/.config/")
        || matches!(
            path,
            "rust/worker-core/src/ci_docs_only.rs"
                | "rust/plangraph-cli/src/fast_check_packages.rs"
        )
}

// Queue coverage policy version 1.
/// Read the exact stacked range and compute the same plan for selection and the protected gate.
pub(super) fn queue(root: &Path, base: &str, head: &str) -> ([bool; 8], Vec<String>) {
    narrowed_queue(root, base, head).unwrap_or(([true; 8], Vec::new()))
}

/// Validate the comparison and compute the affected package closure from the checkout.
fn narrowed_queue(root: &Path, base: &str, head: &str) -> Option<([bool; 8], Vec<String>)> {
    let paths = committed_paths(root, "merge_group", base, head).ok()?;
    let (texts, paths): (Vec<_>, Vec<_>) = paths.into_iter().partition(|path| rust_text(path));
    if texts.is_empty() && paths.is_empty() {
        return None;
    }
    let mut selected = [false; 8];
    if !paths.is_empty() {
        let reached = select(&paths);
        if reached[7] || paths.iter().any(|path| queue_shared(path)) {
            return None;
        }
        selected = pr_suites(Some(&paths), reached);
        // The database tests start Rust programs and import the Python sources, so any code path
        // runs them, and so does a page that they read. Only a pull request leaves them to the queue.
        selected[1] |= reached[1] || paths.iter().any(|path| database_page(path));
    }
    // Code and non-spec text still need the queue's independent tree-guard receipt.
    selected[0] = true;
    let mut packages = Vec::new();
    if paths
        .iter()
        .any(|path| path.starts_with("rust/") && !is_text(path))
    {
        for path in paths
            .iter()
            .filter(|path| path.starts_with("rust/") && !is_text(path))
        {
            if !Path::new(path)
                .ancestors()
                .skip(1)
                .take_while(|dir| *dir != Path::new("rust"))
                .any(|dir| root.join(dir).join("Cargo.toml").is_file())
            {
                return None;
            }
        }
        for package in affected_packages(root, &paths, false, false).ok()? {
            if package.standalone {
                selected[3] |= package.manifest == "rust/worker/Cargo.toml";
            } else {
                packages.push(package.name);
            }
        }
        packages.sort();
        if selected[2] && packages.is_empty() {
            return None;
        }
        selected[2] |= !packages.is_empty();
    }
    if !texts.is_empty() {
        // Which crate reads the text is not recorded: an empty scope is the whole workspace.
        selected[2] = true;
        packages.clear();
        for path in &texts {
            selected[1] |= !path.starts_with("capabilities.d/")
                && !pg_worker_core::writer_docs_map::is_policy_path(path);
            // A text that another suite is made of or reads runs that suite too.
            selected[3] |= worker_input(path);
            selected[4] |= path.starts_with("rust/spikes/");
            selected[5] |= page_input(path);
            selected[6] |= reaches_ui(path);
        }
    }
    Some((selected, packages))
}

/// Normalize a NUL-separated Git path listing for the ordinary affected selector.
pub(super) fn paths(bytes: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(bytes)
        .split_terminator('\0')
        .map(str::to_owned)
        .collect()
}

/// Determine whether all first-parent changes in a pushed merge are text.
pub(super) fn text_merge(root: &Path, head: &str) -> bool {
    if head.is_empty() {
        return false;
    }
    let Ok(parents) = git(root, &["rev-list", "--parents", "-n1", head]) else {
        return false;
    };
    if parents.split_whitespace().count() < 3 {
        return false;
    }
    let Ok(diff) = git_bytes(
        root,
        &[
            "diff",
            "--no-renames",
            "--name-only",
            "-z",
            &format!("{head}^1"),
            head,
        ],
    ) else {
        return false;
    };
    !diff.is_empty()
        && paths(&diff)
            .iter()
            .all(|p| !p.contains('\u{fffd}') && is_text(p))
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
    let Ok(packages) = affected_packages(root, paths, false, false) else {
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
