use super::*;
use std::fs;

#[path = "queue_jobs.rs"]
pub(super) mod queue_jobs;
#[path = "runner_reach.rs"]
mod reach;
use reach::check_jobs;

const SUPPORT: &str = ".github/workflows/ci-queue-support.yml";
const TESTS: &str = ".github/workflows/tests.yml";
const CANARY_RUNNER: &str = "${{ needs.resolve-canary.outputs.runner-label }}";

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
    let condition = resolve["if"]
        .as_str()
        .unwrap()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(
        condition,
        concat!(
            "github.event_name == 'workflow_dispatch' && inputs.operation == 'canary' && ",
            "github.ref == 'refs/heads/main' && github.ref_protected && ",
            "github.event.repository.id == github.repository_id"
        )
    );
    assert_eq!(
        resolve["outputs"],
        json!({"runner-label": "${{ steps.slot.outputs.runner-label }}"})
    );
    let resolver = steps(resolve)
        .into_iter()
        .find(|step| step["id"] == "slot")
        .unwrap();
    assert_eq!(
        resolver["env"],
        json!({
            "CI_QUEUE_CANARY_LABELS": "${{ vars.CI_QUEUE_CANARY_LABELS }}",
            "SLOT": "${{ inputs.slot }}",
        })
    );
    assert_eq!(
        resolver["run"]
            .as_str()
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        [
            "set -euo pipefail",
            r#"label=$(cargo run --quiet --locked --manifest-path rust/Cargo.toml -p plangraph-cli --bin plangraph -- runner canary-label "$SLOT")"#,
            r#"printf 'runner-label=%s\n' "$label" >> "$GITHUB_OUTPUT""#,
        ]
    );
    assert_eq!(jobs["runner-canary"]["needs"], "resolve-canary");
    assert_eq!(jobs["runner-canary"]["if"], "needs.resolve-canary.result == 'success' && needs.resolve-canary.outputs.runner-label != ''");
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
        ("helper", "rust/target"),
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
        if let Some((want_runner, want_gate)) = queue_jobs::expected(id) {
            assert_eq!((runner, gate), (&*want_runner, &*want_gate), "{id}");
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
            "runners=${CI_POOL_RUNNERS:-3}",
            "*[!0-9]*|0) runners=3 ;; esac",
            "jobs=$(( $(nproc) / runners ))",
            "CARGO_BUILD_JOBS=$(( jobs > 0 ? jobs : 1 ))",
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
        assert_eq!(check_hosted_cache(job, path), Ok(()), "{id}");
        let mut duplicate = job.clone();
        duplicate["steps"]
            .as_array_mut()
            .unwrap()
            .push(json!({"uses": "actions/cache@cache-save"}));
        assert_eq!(
            check_hosted_cache(&duplicate, path),
            Err("expected exactly one actions/cache step"),
            "{id}"
        );
        let mut lookalike = job.clone();
        lookalike["steps"].as_array_mut().unwrap().push(json!({
            "name": "Restore apt package cache for protobuf",
            "uses": "actions/cache/restore@v4",
            "with": {"path": "~/apt-archives/other", "key": "apt"}
        }));
        assert_eq!(
            check_hosted_cache(&lookalike, path),
            Err("expected exactly one actions/cache step"),
            "{id}"
        );
    }
}

/// Count every actions/cache prefix, including versions that end in cache-save.
fn check_hosted_cache(job: &Value, path: &str) -> Result<(), &'static str> {
    let caches = steps(job)
        .into_iter()
        .filter(|s| {
            s["uses"]
                .as_str()
                .is_some_and(|u| u.starts_with("actions/cache"))
                && !crate::apt_retries::is_apt_package_cache(s)
        })
        .collect::<Vec<_>>();
    let [cache] = caches.as_slice() else {
        return Err("expected exactly one actions/cache step");
    };
    if cache["if"] != "env.CI_SELF_HOSTED_RUN != '1'"
        || !cache["with"]["path"]
            .as_str()
            .is_some_and(|paths| paths.contains(path))
    {
        return Err("expected hosted-only cache with the job target path");
    }
    Ok(())
}

/// Preserve the generic-label guard on every workflow and embedded workflow/Python list.
pub(super) fn assert_workflow_runner_labels() {
    check_workflow_runner_labels(&root()).unwrap();
}

/// Validate parsed placement separately from embedded lists in workflows and Python files.
fn check_workflow_runner_labels(repo: &Path) -> Result<(), String> {
    let embedded = Regex::new(r#"\[[^\]\n]*['"]self-hosted['"][^\]\n]*\]"#).unwrap();
    let label = r#"(?:'(?:self-hosted|linux|windows|x64)'|"(?:self-hosted|linux|windows|x64)")"#;
    // Python permits these ASCII gaps in a list literal. Unicode whitespace is a syntax error.
    let gap = r"[ \t\r\x0c]*";
    let generic_list = Regex::new(&format!(
        r"^\[{gap}{label}{gap}(?:,{gap}{label}{gap})*,?{gap}\]$"
    ))
    .unwrap();
    let mut workflows = vec![];
    source_paths(&repo.join(".github/workflows"), false, &mut workflows);
    let mut python = vec![];
    source_paths(&repo.join("tests"), true, &mut python);
    for path in workflows.iter().chain(&python) {
        let text = fs::read_to_string(path).unwrap();
        if embedded
            .find_iter(&text)
            .any(|m| !generic_list.is_match(m.as_str()))
        {
            return Err(format!(
                "invalid embedded runner labels in {}",
                path.display()
            ));
        }
    }
    for path in workflows {
        let relative = path
            .strip_prefix(repo)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let text = fs::read_to_string(&path).unwrap();
        let docs = Yaml::load_from_str(&text).unwrap_or_else(|e| panic!("{relative}: {e}"));
        check_jobs(&relative, &json_of(&docs[0]))?;
    }
    Ok(())
}

/// Recognize the two approved workflow roles and preserve legacy scalar and array policies elsewhere.
fn allowed_runner(path: &str, job: &str, runner: &Value, hosted: &Regex) -> bool {
    if path == SUPPORT && job == "runner-canary" {
        return runner == CANARY_RUNNER;
    }
    if let Some((want, _)) = queue_jobs::expected(job).filter(|_| path == TESTS) {
        return *runner == json!(want);
    }
    let generic = ["linux", "windows", "x64"];
    if let Some(labels) = runner.as_array() {
        return labels
            .iter()
            .all(|label| label.as_str().is_some_and(|s| generic.contains(&s)));
    }
    let Some(runner) = runner.as_str() else {
        return runner.is_null();
    };
    if !runner.starts_with("${{") {
        return generic.contains(&runner) || hosted.is_match(runner);
    }
    let (switch, labels, fallback) = if runner.contains("CI_WIN_RUNNER_LABELS") {
        (
            "CI_SELF_HOSTED_WIN",
            "CI_WIN_RUNNER_LABELS",
            "windows-latest",
        )
    } else {
        ("CI_SELF_HOSTED", "CI_LINUX_RUNNER_LABELS", "ubuntu-24.04")
    };
    runner == format!("${{{{ vars.{switch} == '1' && vars.{labels} != '' && {FORK_GUARD} && fromJSON(vars.{labels}) || '{fallback}' }}}}")
}

/// Plant violations through the real parsed workflow and recursive raw-text scans.
#[test]
fn queue_runner_label_guard_rejects_planted_violations() {
    let repo = tempfile::tempdir().unwrap();
    let workflow_dir = repo.path().join(".github/workflows");
    let nested = repo.path().join("tests/fixtures/runner/deep");
    fs::create_dir_all(&workflow_dir).unwrap();
    fs::create_dir_all(&nested).unwrap();
    let workflow = workflow_dir.join("fixture.yaml");
    let python = nested.join("test_fixture.py");
    let controls = "on: push\njobs:\n  array:\n    runs-on:\n      - 'windows'\n      - linux\n  scalar:\n    runs-on: x64\n  embedded:\n    runs-on: ubuntu-24.04\n    steps:\n      - run: |\n          echo \"['self-hosted', 'x64']\"\n";
    let python_control = "RUNNERS = ['self-hosted',\t'linux', ]\n";
    fs::write(&workflow, controls).unwrap();
    fs::write(&python, python_control).unwrap();
    assert_eq!(check_workflow_runner_labels(repo.path()), Ok(()));

    for (from, to, reason) in [
        (
            "- linux",
            "- synthetic-private",
            "invalid workflow runner at .github/workflows/fixture.yaml/array",
        ),
        (
            "runs-on: x64",
            "runs-on: synthetic-private",
            "invalid workflow runner at .github/workflows/fixture.yaml/scalar",
        ),
        (
            "'x64'",
            "'synthetic-private'",
            "invalid embedded runner labels",
        ),
        ("'x64'", "'x64\"", "invalid embedded runner labels"),
        ("- 'windows'", "- 'self-hosted'", "plain self-hosted label"),
        (
            "runs-on: x64",
            "runs-on: self-hosted",
            "plain self-hosted label",
        ),
    ] {
        fs::write(&workflow, controls.replace(from, to)).unwrap();
        let error = check_workflow_runner_labels(repo.path()).unwrap_err();
        assert!(error.contains(reason), "{error}");
    }
    fs::write(&workflow, controls).unwrap();
    for gap in [" 'synthetic-private'", "\u{a0}'linux'"] {
        fs::write(&python, format!("RUNNERS = ['self-hosted',{gap}]\n")).unwrap();
        let error = check_workflow_runner_labels(repo.path()).unwrap_err();
        assert!(
            error.contains("invalid embedded runner labels") && error.ends_with("test_fixture.py"),
            "{error}"
        );
    }
}

/// Only the named, guarded workflow jobs may use their dedicated placement expressions.
#[test]
fn queue_runner_expression_exceptions_are_exact_and_local() {
    let hosted = Regex::new(r"^ubuntu-24\.04$").unwrap();
    assert!(allowed_runner(
        SUPPORT,
        "runner-canary",
        &json!(CANARY_RUNNER),
        &hosted
    ));
    let queued = queue_jobs::placements();
    for (job, expression) in &queued {
        assert!(allowed_runner(TESTS, job, &json!(expression), &hosted));
    }
    for invalid in [
        json!("${{ inputs.slot }}"),
        json!("ubuntu-24.04"),
        json!(["self-hosted"]),
        Value::Null,
    ] {
        assert!(!allowed_runner(SUPPORT, "runner-canary", &invalid, &hosted));
    }
    for (allowed, original, expr) in [(SUPPORT, "runner-canary", CANARY_RUNNER)]
        .into_iter()
        .chain(
            queued
                .iter()
                .map(|(job, expr)| (TESTS, *job, expr.as_str())),
        )
    {
        assert!(!allowed_runner(allowed, "unrelated", &json!(expr), &hosted));
        assert!(!allowed_runner(
            ".github/workflows/other.yml",
            original,
            &json!(expr),
            &hosted
        ));
    }
}

/// Exercise the CLI used in the hosted selector for dispatch and expired/offline pool inputs.
#[test]
fn queue_policy_cli_emits_hosted_fallback() {
    let now = chrono::Utc::now().timestamp();
    let online = json!({
        "canary_version": 2, "repository_id": 123, "label": "plangraph-queue-test",
        "observed_at": now - 1,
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
        for command in ["select-pool", "select-jobs"] {
            let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
                .args(["runner", command, "unused-event.json"])
                .env("CI_SELF_HOSTED", enabled)
                .env("GITHUB_EVENT_NAME", event)
                .env("GITHUB_REPOSITORY", "fixture/project")
                .env("GITHUB_REPOSITORY_ID", "123")
                .env("GITHUB_RUN_ID", "5")
                .env("GITHUB_RUN_ATTEMPT", "1")
                .env("CI_QUEUE_LINUX_POOL", record.to_string())
                .output()
                .unwrap();
            assert!(output.status.success(), "{command}: {output:?}");
            assert_eq!(output.stdout, b"ubuntu-24.04\n");
            assert!(String::from_utf8_lossy(&output.stderr).contains(reason));
        }
    }
    // A program that does not know a subcommand exits 2; the workflow reads that as an older base.
    let unknown = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["runner", "select-nothing", "unused-event.json"])
        .output()
        .unwrap();
    assert_eq!(unknown.status.code(), Some(2));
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
