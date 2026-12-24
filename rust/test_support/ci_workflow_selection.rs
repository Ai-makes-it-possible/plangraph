//! Replay the Tests workflow's suite-selection step with a local Git history.

use saphyr::{LoadableYamlNode, Yaml};
use std::{collections::BTreeMap, fs, path::Path, process::Command};

pub const SUITES: [&str; 7] = [
    "pytest",
    "pytest-postgres",
    "rust",
    "rust-worker",
    "rust-spike",
    "browser",
    "ui",
];

/// Read the ordinary selector script by its step ID.
pub fn selector(workflow: &str) -> String {
    let documents = Yaml::load_from_str(workflow).unwrap();
    documents[0]
        .as_mapping_get("jobs")
        .and_then(|jobs| jobs.as_mapping_get("select"))
        .and_then(|job| job.as_mapping_get("steps"))
        .and_then(Yaml::as_sequence)
        .unwrap()
        .iter()
        .find(|step| step.as_mapping_get("id").and_then(Yaml::as_str) == Some("sel"))
        .and_then(|step| step.as_mapping_get("run"))
        .and_then(Yaml::as_str)
        .unwrap()
        .to_owned()
}

/// Run the selector against a change small enough to take the affected tier.
pub fn replay(selector: &str, cli: &Path, event: &str, head_ref: &str) -> BTreeMap<String, String> {
    replay_with(selector, cli, event, head_ref, "guide.md", &[]).0
}

/// `replay` over a change of `file` with `env` added, also returning the script's stderr. `RUNS`
/// answers the merge-group run listing of the head, with `@HEAD@` standing for that commit, and
/// `CACHES` the cache listing of main; an unset one fails its call as an API error does.
pub fn replay_with(
    selector: &str,
    cli: &Path,
    event: &str,
    head_ref: &str,
    file: &str,
    env: &[(&str, &str)],
) -> (BTreeMap<String, String>, String) {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let git = |args: &[&str]| {
        let result = pg_worker_core::git_test_support::command(root)
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{args:?}: {result:?}");
        String::from_utf8(result.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-qb", "main"]);
    // The base holds the rollout marker of range selection, so a merge group may narrow.
    let marker = "capabilities.d/CI-MERGE-GROUP-WITHIN-25-MIN-1.toml";
    fs::create_dir_all(root.join(marker).parent().unwrap()).unwrap();
    fs::write(root.join(marker), "# rollout\n").unwrap();
    git(&["add", marker]);
    git(&["commit", "-qm", "base"]);
    let base = git(&["rev-parse", "HEAD"]);
    fs::create_dir_all(root.join(file).parent().unwrap()).unwrap();
    fs::write(root.join(file), "# Guide\n").unwrap();
    git(&["add", file]);
    git(&["commit", "-qm", "change"]);
    let head = git(&["rev-parse", "HEAD"]);

    let shim = r#"
        env() {
          [[ "$1 $2 $3" = "-u GH_TOKEN cargo" ]] || return 22
          shift 3
          while [[ $# -gt 0 && "$1" != -- ]]; do shift; done
          shift
          command env -u GH_TOKEN "$POLICY" "$@"
        }
        gh() {
          local runs="repos/fixture/repo/actions/workflows/tests.yml/runs?head_sha=$HEAD_SHA&event=merge_group&per_page=100"
          local caches="repos/fixture/repo/actions/caches?ref=refs/heads/main&per_page=100"
          if [[ $# -eq 2 && "$1" = api && "$2" = "$runs" && -n "${RUNS:-}" ]]; then
            printf '%s' "$RUNS"
          elif [[ $# -eq 3 && "$1" = api && "$2" = --paginate && "$3" = "$caches" && -n "${CACHES:-}" ]]; then
            printf '%s' "$CACHES"
          else
            return 1
          fi
        }
    "#;
    let script = selector
        .replace("${{ github.event_name }}", event)
        .replace("${{ github.repository }}", "fixture/repo")
        .replace("${{ github.sha }}", &head);
    let output = root.join("github-output");
    let mut bash = Command::new("bash");
    bash.env_clear();
    pg_worker_core::git_test_support::configure(&mut bash, root);
    let result = bash
        .args(["-e", "-o", "pipefail", "-c", &format!("{shim}\n{script}")])
        .env("PATH", "/usr/bin:/bin")
        .env("POLICY", cli)
        .env("CI_BASE_POLICY", cli)
        .env("GITHUB_OUTPUT", &output)
        .env("GITHUB_SHA", &head)
        .env("BASE_SHA", &base)
        .env("HEAD_SHA", &head)
        .env("PR_BASE_REF", "main")
        .env("PR_HEAD_REF", head_ref)
        .env("PR_LABELS", "[]")
        .env("PR_ACTION", "synchronize")
        .env("REUSE_FULL", "false")
        .env("GITHUB_REPOSITORY", "fixture/repo")
        .env("GITHUB_REPOSITORY_ID", "77")
        .env("RUNNER_TEMP", root)
        .envs(
            env.iter()
                .map(|(name, value)| (name, value.replace("@HEAD@", &head))),
        )
        .output()
        .unwrap();
    assert!(result.status.success(), "{event} {head_ref}: {result:?}");
    let recorded = fs::read_to_string(output).unwrap();
    let outputs: BTreeMap<_, _> = recorded
        .lines()
        .map(|line| {
            let (name, value) = line.split_once('=').unwrap();
            (name.to_owned(), value.to_owned())
        })
        .collect();
    assert_eq!(outputs["base"], base, "{event}: {recorded}");
    (
        outputs,
        String::from_utf8_lossy(&result.stderr).into_owned(),
    )
}

/// A full run of the queue or the schedule needs every suite, the interface included, and fresh coverage
/// for its own base.
pub fn assert_fresh_full(outputs: &BTreeMap<String, String>) {
    for key in SUITES.into_iter().chain(["full"]) {
        assert_eq!(
            outputs.get(key).map(String::as_str),
            Some("true"),
            "{key}: {outputs:?}"
        );
    }
    for key in ["affected", "tested", "duplicate", "rust-packages"] {
        assert!(!outputs.contains_key(key), "{key}: {outputs:?}");
    }
}
