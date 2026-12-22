use super::*;
use std::fs;

const SUPPORT: &str = ".github/workflows/ci-queue-support.yml";
const CANARY_RUNNER: &str = "${{ needs.resolve-canary.outputs.runner-label }}";
pub(super) const SPIKE_RUNNER: &str = "${{ github.event_name == 'merge_group' && (needs.select.outputs.queue-linux-runner || 'ubuntu-24.04') || (vars.CI_SELF_HOSTED == '1' && vars.CI_LINUX_RUNNER_LABELS != '' && (github.event_name != 'pull_request' || github.event.pull_request.head.repo.full_name == github.repository) && fromJSON(vars.CI_LINUX_RUNNER_LABELS) || 'ubuntu-24.04') }}";

/// A single protected dispatch may route a canary, independently of the required gate.
#[test]
fn queue_canary_uses_only_the_guarded_resolver() {
    let wf = load(SUPPORT);
    assert!(wf["on"].get("workflow_dispatch").is_some());
    assert!(wf["on"].get("pull_request").is_none());
    assert!(wf["on"].get("pull_request_target").is_none());
    let jobs = jobs(&wf);
    let resolve = &jobs["resolve-canary"];
    assert_eq!(resolve["runs-on"], "ubuntu-24.04");
    for check in [
        "github.event_name == 'workflow_dispatch'",
        "github.ref == 'refs/heads/main'",
        "github.ref_protected",
        "github.event.repository.id == github.repository_id",
    ] {
        assert!(resolve["if"].as_str().unwrap().contains(check), "{check}");
    }
    assert_eq!(jobs["runner-canary"]["needs"], "resolve-canary");
    assert_eq!(jobs["runner-canary"]["runs-on"], CANARY_RUNNER);
    assert_eq!(jobs["runner-canary"]["permissions"], json!({}));
    for step in steps(&jobs["runner-canary"]) {
        assert!(step.get("uses").is_none());
    }
    let tests = workflow();
    assert!(tests["jobs"].get("runner-canary").is_none());
    assert!(tests["jobs"].get("refresh-pool").is_none());
}

/// Rust setup, the hosted cache and placement agree for the pilot and legacy Rust jobs.
pub(super) fn assert_rust_runner_setup() {
    let wf = workflow();
    for (id, path) in [
        ("rust", "rust/target"),
        ("rust-worker", "rust/worker/target"),
        ("rust-spike", "rust/spikes/temporal-spike/target"),
    ] {
        let job = &wf["jobs"][id];
        let env = &job["env"];
        let gate = env["CI_SELF_HOSTED_RUN"].as_str().unwrap();
        let runner = job["runs-on"].as_str().unwrap();
        let legacy = format!(
            "vars.CI_SELF_HOSTED == '1' && vars.CI_LINUX_RUNNER_LABELS != '' && {FORK_GUARD}"
        );
        if id == "rust-spike" {
            assert_eq!(runner, SPIKE_RUNNER);
            assert_eq!(gate, format!("${{{{ (github.event_name == 'merge_group' && needs.select.outputs.queue-linux-runner != '' && needs.select.outputs.queue-linux-runner != 'ubuntu-24.04' || github.event_name != 'merge_group' && {legacy}) && '1' || '0' }}}}"));
        } else {
            assert_eq!(gate, format!("${{{{ ({legacy}) && '1' || '0' }}}}"));
        }
        assert!(env.get("CARGO_BUILD_JOBS").is_none() && env.get("CARGO_TARGET_DIR").is_none());
        let steps = steps(job);
        let prep = steps
            .iter()
            .find(|s| s["name"] == "Self-hosted cargo build settings")
            .unwrap();
        assert_eq!(prep["if"], "env.CI_SELF_HOSTED_RUN == '1'");
        let persist = prep["env"]["CI_CARGO_PERSIST"].as_str().unwrap();
        assert!(
            persist.contains("github.event_name == 'push'") && persist.contains("default_branch")
        );
        let script = prep["run"].as_str().unwrap();
        for snippet in [
            "CARGO_BUILD_JOBS=$(nproc)",
            "CARGO_TARGET_DIR=$target",
            "$HOME/cargo-target/$GITHUB_REPOSITORY/",
            "RUST_TEST_THREADS=8",
            "$GITHUB_ENV",
            "Cargo.lock",
        ] {
            assert!(script.contains(snippet), "{id} {snippet}");
        }
        let hosted = steps
            .iter()
            .find(|s| s["name"] == "Hosted cargo build settings")
            .unwrap();
        assert_eq!(hosted["if"], "env.CI_SELF_HOSTED_RUN != '1'");
        assert!(hosted["run"]
            .as_str()
            .unwrap()
            .contains("CARGO_BUILD_JOBS=4"));
        let caches = steps
            .iter()
            .filter(|s| {
                s["uses"]
                    .as_str()
                    .is_some_and(|u| u.starts_with("actions/cache") && !u.ends_with("cache-save"))
            })
            .collect::<Vec<_>>();
        assert_eq!(caches.len(), 1);
        assert_eq!(caches[0]["if"], "env.CI_SELF_HOSTED_RUN != '1'");
        assert!(caches[0]["with"]["path"].as_str().unwrap().contains(path));
    }
}

/// Preserve the generic-label guard on every workflow and embedded workflow/Python list.
pub(super) fn assert_workflow_runner_labels() {
    let embedded = Regex::new(r#"\[[^\]\n]*['"]self-hosted['"][^\]\n]*\]"#).unwrap();
    let label = r#"(?:'(?:self-hosted|linux|windows|x64)'|"(?:self-hosted|linux|windows|x64)")"#;
    let generic_list =
        Regex::new(&format!(r"^\[\s*{label}\s*(?:,\s*{label}\s*)*,?\s*\]$")).unwrap();
    let generic = ["self-hosted", "linux", "windows", "x64"];
    let hosted = Regex::new(r"^(?:ubuntu|windows|macos)-(?:latest|[0-9.]+)$").unwrap();
    let mut workflows = vec![];
    source_paths(&root().join(".github/workflows"), false, &mut workflows);
    let mut python = vec![];
    source_paths(&root().join("tests"), true, &mut python);
    for path in workflows.iter().chain(&python) {
        let text = fs::read_to_string(path).unwrap();
        for m in embedded.find_iter(&text) {
            assert!(generic_list.is_match(m.as_str()), "{}", path.display());
        }
    }
    assert!(generic_list.is_match("['self-hosted', 'linux']"));
    assert!(!generic_list.is_match("['self-hosted', 'synthetic-private']"));
    assert!(!generic_list.is_match(r#"['self-hosted', 'linux"]"#));
    for path in workflows {
        let relative = path
            .strip_prefix(root())
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        for (id, job) in jobs(&load(&relative)) {
            let runner = &job["runs-on"];
            if runner.is_null() {
                continue;
            }
            if let Some(labels) = runner.as_array() {
                assert!(
                    labels
                        .iter()
                        .all(|label| label.as_str().is_some_and(|s| generic.contains(&s))),
                    "{relative}/{id}"
                );
                continue;
            }
            let runner = runner.as_str().unwrap();
            if relative == SUPPORT && id == "runner-canary" {
                assert_eq!(runner, CANARY_RUNNER);
            } else if relative == ".github/workflows/tests.yml" && id == "rust-spike" {
                assert_eq!(runner, SPIKE_RUNNER);
            } else if runner.starts_with("${{") {
                let (switch, labels, fallback) = if runner.contains("CI_WIN_RUNNER_LABELS") {
                    (
                        "CI_SELF_HOSTED_WIN",
                        "CI_WIN_RUNNER_LABELS",
                        "windows-latest",
                    )
                } else {
                    ("CI_SELF_HOSTED", "CI_LINUX_RUNNER_LABELS", "ubuntu-24.04")
                };
                assert_eq!(runner, format!("${{{{ vars.{switch} == '1' && vars.{labels} != '' && {FORK_GUARD} && fromJSON(vars.{labels}) || '{fallback}' }}}}"), "{relative}/{id}");
            } else {
                assert!(
                    generic.contains(&runner) || hosted.is_match(runner),
                    "{relative}/{id}"
                );
            }
        }
    }
}

/// Exercise the CLI used in the hosted selector for dispatch and expired/offline pool inputs.
#[test]
fn queue_policy_cli_emits_hosted_fallback() {
    let now = chrono::Utc::now().timestamp();
    let online = json!({
        "repository_id": 123, "label": "plangraph-queue-test", "observed_at": now - 1,
        "expires_at": now + 899, "runners": [{"id": 1, "online": true, "canary_job_id": 9}]
    });
    let mut offline = online.clone();
    offline["runners"][0]["online"] = json!(false);
    let mut expired = online.clone();
    expired["observed_at"] = json!(now - 901);
    expired["expires_at"] = json!(now - 1);
    for (enabled, event, record, reason) in [
        ("0", "merge_group", &online, "master_switch_off"),
        ("1", "pull_request", &online, "not_a_merge_group"),
        ("1", "merge_group", &offline, "no_admitted_runner_online"),
        ("1", "merge_group", &expired, "stale_pool_record"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args(["runner", "select-pool", "unused-event.json"])
            .env("CI_SELF_HOSTED", enabled)
            .env("GITHUB_EVENT_NAME", event)
            .env("GITHUB_REPOSITORY", "fixture/project")
            .env("GITHUB_REPOSITORY_ID", "123")
            .env("CI_QUEUE_LINUX_POOL", record.to_string())
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"ubuntu-24.04\n");
        assert!(String::from_utf8_lossy(&output.stderr).contains(reason));
    }
}

/// Match the workflow glob and recursively scan every Python test, including nested fixtures.
fn source_paths(dir: &Path, python: bool, paths: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if python && entry.file_type().unwrap().is_dir() {
            source_paths(&path, python, paths);
        } else if path
            .extension()
            .and_then(|v| v.to_str())
            .is_some_and(|ext| {
                if python {
                    ext == "py"
                } else {
                    ext.starts_with('y') && ext.ends_with("ml")
                }
            })
        {
            paths.push(path);
        }
    }
}
