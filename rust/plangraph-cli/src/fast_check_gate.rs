//! Resolve the gate from the checkout selector and the committed merge-base tree.

use super::{owned, selector, step, Result, Step};
use pg_worker_core::{check_role::CI_POLICY_SOURCE, git::git};
use std::{fs, io::ErrorKind, path::Path};
use tempfile::TempDir;

pub(super) const SELECTOR: &str = "tools/ci_select.py";
const DECLARATION: &str = ".plangraph/fast-checks";
const NO_GATE: &str = "selector=none\nWARNING: no tools/ci_select.py or .plangraph/fast-checks on the base; only git diff --check ran; the repository's CI judges the pull request\n";

pub(super) enum Gate {
    Selector,
    Declared(String),
    None,
}

pub(super) struct Plan {
    pub selection: String,
    pub steps: Vec<Step>,
    pub pending: Vec<crate::per_part_checks::Pending>,
    pub _scratch: Option<TempDir>,
}

pub(super) fn inputs(
    root: &Path,
    base: &str,
    explicit_paths: Option<Vec<String>>,
    dry: bool,
) -> Result<(Gate, Vec<String>)> {
    if explicit_paths.is_some() && !dry {
        return Err(
            "--files is only supported with --plan; execution always checks the real diff".into(),
        );
    }
    let (gate, pinned_base) = resolve(root, base)?;
    let paths = match explicit_paths {
        Some(paths) => paths,
        None => {
            let merge_base = match pinned_base {
                Some(merge_base) => merge_base,
                None => merge_base(root, base)?,
            };
            owned::diff_paths(root, &merge_base)?
        }
    };
    Ok((gate, paths))
}

/// Whether `head` carries the selector, so its check builds with cargo and needs a pool slot.
pub(super) fn selector_at(root: &Path, head: &str) -> Result<bool> {
    git(
        root,
        &[
            "ls-tree",
            "--name-only",
            head,
            "--",
            SELECTOR,
            CI_POLICY_SOURCE,
        ],
    )
    .map(|listed| !listed.trim().is_empty())
    .map_err(|error| error.to_string())
}

fn merge_base(root: &Path, base: &str) -> Result<String> {
    git(root, &["merge-base", "--", base, "HEAD"]).map_err(|error| error.to_string())
}

fn resolve(root: &Path, base: &str) -> Result<(Gate, Option<String>)> {
    for path in [CI_POLICY_SOURCE, SELECTOR] {
        match fs::symlink_metadata(root.join(path)) {
            Ok(_) => return Ok((Gate::Selector, None)),
            Err(error)
                if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {}
            Err(error) => return Err(format!("cannot inspect {path}: {error}")),
        }
    }

    let merge_base = merge_base(root, base)
        .map_err(|error| format!("cannot resolve base {base} to choose the gate: {error}"))?;
    let entries = git(
        root,
        &[
            "ls-tree",
            "--full-tree",
            &merge_base,
            "--",
            SELECTOR,
            CI_POLICY_SOURCE,
            DECLARATION,
        ],
    )
    .map_err(|error| error.to_string())?;
    // Both paths are literal ASCII. An empty match is distinct from a failed tree lookup.
    let entry = |path| {
        entries.lines().find_map(|line| {
            let (object, name) = line.split_once('\t')?;
            (name == path).then_some(object)
        })
    };
    let gate = if entry(SELECTOR).is_some() || entry(CI_POLICY_SOURCE).is_some() {
        Gate::Selector
    } else if let Some(object) = entry(DECLARATION) {
        let oid = object.strip_prefix("100755 blob ").ok_or_else(|| {
            format!("{DECLARATION} at {merge_base} must be an executable Git blob")
        })?;
        Gate::Declared(oid.into())
    } else {
        Gate::None
    };
    Ok((gate, Some(merge_base)))
}

/// Apply the push hook's exact folded-part policy before checking a batch tree.
pub(super) fn check_batch_open_parts(root: &Path, pinned_head: Option<&str>) -> Result<()> {
    let branch = git(root, &["branch", "--show-current"]).map_err(|e| e.to_string())?;
    if !branch.starts_with("batch/") {
        return Ok(());
    }
    let head = match pinned_head {
        Some(head) => head.to_owned(),
        None => {
            git(root, &["rev-parse", "--verify", "HEAD^{commit}"]).map_err(|e| e.to_string())?
        }
    };
    let main = pg_worker_core::fast_check_stamp::landing_gate::candidate::tracking_main(root)?;
    let tracked = format!("refs/remotes/origin/{branch}^{{commit}}");
    let previous =
        git(root, &["rev-parse", "--verify", &tracked]).unwrap_or_else(|_| "0".repeat(head.len()));
    let remote = format!("refs/heads/{branch}");
    // Prior CI is a push condition. This invocation is checking the candidate itself.
    if pg_hook::pre_push::run(&[remote, previous, main, head]) == 0 {
        Ok(())
    } else {
        Err("batch open PR check refused".into())
    }
}

/// Full selection is tied to the checked-out train, including its owned detached checkout.
pub(super) fn require_train(root: &Path) -> Result<()> {
    let eligible = |name: &str| {
        ["batch/", "train/", "land/train-"].iter().any(|prefix| {
            name.strip_prefix(prefix)
                .is_some_and(|suffix| !suffix.is_empty())
        })
    };
    let branch = git(root, &["branch", "--show-current"]).map_err(|e| e.to_string())?;
    let owned_train = branch.is_empty()
        && std::env::var_os(owned::RESULTS_ENV).is_some()
        && git(
            root,
            &[
                "for-each-ref",
                "--points-at",
                "HEAD",
                "--format=%(refname:short)",
                "refs/heads",
            ],
        )
        .is_ok_and(|refs| refs.lines().any(eligible));
    if eligible(&branch) || owned_train {
        Ok(())
    } else {
        Err(format!("full_run_only_for_a_train: expected batch/*, train/* or land/train-*; HEAD branch is {branch:?}"))
    }
}

impl Gate {
    /// Plan the checkout's ordinary gates and the tree-wide check triggered by specification edits.
    pub(super) fn plan(
        &self,
        root: &Path,
        base: &str,
        paths: &[String],
        train: bool,
        joined_windows: bool,
    ) -> Result<Plan> {
        let (selection, mut steps, scratch) = match self {
            Self::Selector => {
                let mut plan = selector::plan(root, base, paths, train, joined_windows)?;
                let steps = &mut plan.steps;
                steps.splice(0..0, super::nextest::step_for(root, &plan.selection, paths));
                use crate::ci_select::repository_guards::{cargo_args, early_commands};
                for guard in early_commands(root, paths).filter(|guard| guard[0] == "test") {
                    let name = guard.last().expect("early CI guard name");
                    let mut argv = vec!["cargo"];
                    argv.extend(cargo_args(guard));
                    steps.push(step(&format!("early-ci/{name}/test"), &argv));
                }
                // The same rule as the workflow's skill-link step, whatever else the change holds.
                if pg_worker_core::ci_docs_only::skill_links_can_break(paths) {
                    steps.push(step(
                        "spec-skill-links",
                        &[
                            "python3",
                            "tests/test_skill_mcpsetup_split.py",
                            "McpSetupSplitTests.test_no_dead_skill_paths_in_tracked_files",
                        ],
                    ));
                }
                return Ok(plan);
            }
            Self::Declared(oid) => {
                let (step, scratch) = declared_step(root, base, oid)?;
                ("selector=repository\n".into(), vec![step], Some(scratch))
            }
            Self::None => (NO_GATE.into(), vec![diff_step(base)], None),
        };
        let mut pending = Vec::new();
        if joined_windows {
            let owed = crate::per_part_checks::owed(root, &[], &[], true)?;
            steps.extend(
                owed.steps
                    .into_iter()
                    .map(|(label, args)| Step { label, args }),
            );
            pending = owed.not_run;
        }
        Ok(Plan {
            selection,
            steps,
            pending,
            _scratch: scratch,
        })
    }
}

pub(super) fn diff_step(base: &str) -> Step {
    step("diff-check", &["git", "diff", "--check", base])
}

#[cfg(unix)]
fn declared_step(root: &Path, base: &str, oid: &str) -> Result<(Step, TempDir)> {
    use std::os::unix::fs::PermissionsExt;

    let blob = pg_worker_core::git::git_bytes(root, &["cat-file", "blob", oid])
        .map_err(|error| error.to_string())?;
    let prepare = || -> std::io::Result<_> {
        let scratch = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()?;
        let path = scratch.path().canonicalize()?.join("repository-check");
        crate::atomic::write_executable(&path, &blob)?;
        Ok((path, scratch))
    };
    let (path, scratch) =
        prepare().map_err(|error| format!("cannot prepare {DECLARATION}: {error}"))?;
    let program = path.to_str().ok_or("non-UTF8 repository-check path")?;
    Ok((step("repository-check", &[program, base]), scratch))
}

#[cfg(not(unix))]
fn declared_step(_root: &Path, _base: &str, _oid: &str) -> Result<(Step, TempDir)> {
    Err(format!("{DECLARATION} requires Unix executable support"))
}

#[cfg(test)]
#[path = "../tests/support/fast_check_gate_fixture.rs"]
mod gate_fixture;

/// Set up a checkout that uses the native test selector and the real gate table.
#[cfg(test)]
fn native_selector_fixture() -> TempDir {
    let root = tempfile::tempdir().unwrap();
    let selector = root.path().join(CI_POLICY_SOURCE);
    fs::create_dir_all(selector.parent().unwrap()).unwrap();
    fs::write(selector, "").unwrap();
    gate_fixture::install(root.path());
    root
}

/// Spec edits exercise their tree-wide link guard without enabling a test suite.
#[test]
fn spec_changes_run_the_skill_link_guard_in_local_fast_checks() {
    let root = native_selector_fixture();
    let fragment = "changelog.d/SEAT-VERDICT-TO-KEEPER-r2.md";
    let index = "tools/new_code_decisions_index.txt";
    let plan = |paths: &[&str]| {
        let paths: Vec<String> = paths.iter().map(|path| (*path).to_owned()).collect();
        Gate::Selector
            .plan(root.path(), "base", &paths, false, false)
            .unwrap()
    };
    // Spec-only changes, and the fragment that database tests read and so is not spec only.
    let alone: [&[&str]; 3] = [
        &["docs/specs/example.card.yaml"],
        &["changelog.d/EXAMPLE.md"],
        &[fragment],
    ];
    let mixed: [&[&str]; 3] = [
        &[fragment, index],
        &[fragment, "src/lib.rs"],
        &["skills/example/SKILL.md", "src/lib.rs"],
    ];
    for paths in alone.into_iter().chain(mixed) {
        let plan = plan(paths);
        let guard = plan
            .steps
            .iter()
            .find(|step| step.label == "spec-skill-links");
        assert_eq!(
            guard.map(|step| step.args.clone()).unwrap_or_default(),
            [
                "python3",
                "tests/test_skill_mcpsetup_split.py",
                "McpSetupSplitTests.test_no_dead_skill_paths_in_tracked_files",
            ],
            "{paths:?}"
        );
    }
    for paths in alone {
        let plan = plan(paths);
        assert!(plan.steps.iter().any(|step| step.label == "changelog-docs"));
        assert!(!plan.steps.iter().any(Step::is_test));
        assert!(!plan.steps.iter().any(|step| step.label == "affected-tests"));
    }
    assert!(!plan(&["src/lib.rs"])
        .steps
        .iter()
        .any(|step| step.label == "spec-skill-links"));
}

/// The writer reads added gate patterns from the checkout and fails closed on unreadable input.
#[test]
fn gate_paths_from_checkout_control_the_early_guards() {
    let root = native_selector_fixture();
    let source = root.path().join("tools/ci_commit_gate.py");
    let path = ["docs/policy/extra/nested/a1.md".into()];
    let plans_draft_lane = || {
        Gate::Selector
            .plan(root.path(), "base", &path, false, false)
            .unwrap()
            .steps
            .iter()
            .any(|step| step.label == "early-ci/draft_lane/test")
    };
    assert!(!plans_draft_lane());
    let original = fs::read_to_string(&source).unwrap();
    let table = "\nGATE_PATHS: tuple[str, ...] = (\n";
    fs::write(
        &source,
        original.replacen(table, &format!("{table}    'docs/policy/*/[ab]?.md',\n"), 1),
    )
    .unwrap();
    assert!(plans_draft_lane());
    fs::write(&source, "GATE_PATHS = make_patterns()\n").unwrap();
    assert!(plans_draft_lane());
    fs::write(&source, [0xff]).unwrap();
    assert!(plans_draft_lane());
    fs::remove_file(&source).unwrap();
    assert!(plans_draft_lane());
}

/// Gate-file edits get the named matrix, pin and draft-lane checks in the writer plan.
#[test]
fn gate_edits_plan_the_early_repository_guards() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let plan = Gate::Selector
        .plan(
            &root,
            "HEAD^",
            &[".github/workflows/tests.yml".into()],
            false,
            false,
        )
        .unwrap();
    for test in [
        "land::main_gh_tests::the_matrix_file_names_every_job_of_the_workflow",
        "every_job_has_a_distinct_name_and_every_pinned_name_exists",
        "draft_lane",
    ] {
        assert!(
            plan.steps
                .iter()
                .any(|step| step.label == format!("early-ci/{test}/test")),
            "{test}"
        );
    }
}
