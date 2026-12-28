//! The PostgreSQL fixtures of a merge run. The pool has no container engine for the database service, so it
//! only compiles the test programs; a hosted job runs them, and compiles them itself when the pool did not.
use super::expressions::evaluate;
use super::steps::{assignments, executable, replay, script};
use super::{placed, POOL};
use crate::shared_helper::condition::holds;
use crate::{step_named, steps, workflow};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;

const BUILD: &str = "postgres-fixtures-build";
const FIXTURES: &str = "postgres-fixtures";
const SELECT: &str = "Select the fixture test programs";
const TESTS: [&str; 2] = [
    "Keeper integration fixture on PostgreSQL",
    "Spawner integration fixture on PostgreSQL",
];
const BUILT: &str = "needs.postgres-fixtures-build.result == 'success'";
const RESULTS: [&str; 4] = ["success", "skipped", "failure", "cancelled"];

fn values(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect()
}

#[test]
fn queue_fixture_build_starts_only_when_the_pool_was_handed_it() {
    let wf = workflow();
    let job = &wf["jobs"][BUILD];
    assert_eq!(job["needs"], "select");
    let condition = job["if"].as_str().unwrap();
    let guard = placed("' postgres-fixtures-build '");
    assert_eq!(
        condition,
        format!("needs.select.outputs.pytest-postgres == 'true' && {guard}")
    );
    let starts = |selected, event, attempt, handed, label| {
        let context = values(&[
            ("needs.select.outputs.pytest-postgres", selected),
            ("github.event_name", event),
            ("github.run_attempt", attempt),
            ("needs.select.outputs.queue-linux-jobs", handed),
            ("needs.select.outputs.queue-linux-runner", label),
        ]);
        evaluate(&format!("${{{{ {condition} }}}}"), &context).truthy()
    };
    let handed = "helper postgres-fixtures-build";
    assert!(starts("true", "merge_group", "1", handed, POOL));
    assert!(!starts("false", "merge_group", "1", handed, POOL));
    assert!(!starts("true", "pull_request", "1", handed, POOL));
    assert!(!starts("true", "push", "1", handed, POOL));
    assert!(!starts("true", "merge_group", "2", handed, POOL));
    assert!(!starts("true", "merge_group", "1", "helper", POOL));
    assert!(!starts("true", "merge_group", "1", handed, "ubuntu-24.04"));
}

#[test]
fn queue_fixtures_wait_for_the_build_and_run_when_it_is_skipped() {
    let wf = workflow();
    let job = &wf["jobs"][FIXTURES];
    assert_eq!(job["needs"], json!(["select", BUILD]));
    assert_eq!(job["runs-on"], "ubuntu-24.04");
    // The namespace step reads it, and no self-hosted settings step runs here.
    assert_eq!(job["env"]["CI_SELF_HOSTED_RUN"], "0");
    let condition = job["if"].as_str().unwrap();
    assert!(condition.starts_with("${{ !cancelled() && "), "{condition}");
    for select in RESULTS {
        for selected in ["true", "false", ""] {
            for build in RESULTS {
                let wanted = select == "success"
                    && selected == "true"
                    && matches!(build, "success" | "skipped");
                let given = values(&[
                    ("select.result", select),
                    ("pytest-postgres", selected),
                    ("postgres-fixtures-build.result", build),
                ]);
                assert_eq!(
                    holds(condition, &given),
                    wanted,
                    "select {select}, selected {selected:?}, build {build}"
                );
            }
        }
    }
}

/// The step of `job` that uses the action `action`.
fn action<'a>(job: &'a Value, action: &str) -> &'a Value {
    let found = steps(job).into_iter().find(|step| step["uses"] == action);
    found.unwrap_or_else(|| panic!("no {action}"))
}

#[test]
fn queue_fixture_programs_are_compiled_in_one_place_and_handed_over() {
    let wf = workflow();
    let (build, fixtures) = (&wf["jobs"][BUILD], &wf["jobs"][FIXTURES]);
    assert_eq!(
        build["env"]["FIXTURE_TARGETS"],
        fixtures["env"]["FIXTURE_TARGETS"]
    );
    let upload = action(build, "actions/upload-artifact@v4");
    let download = action(fixtures, "actions/download-artifact@v4");
    // Both name no other run, so the archive can only be the one this run built.
    assert_eq!(
        upload["with"],
        json!({
            "name": "postgres-fixture-tests",
            "path": "${{ runner.temp }}/postgres-fixtures.tar.zst",
            "if-no-files-found": "error",
            "retention-days": 1,
            "compression-level": 0,
            "overwrite": true,
        })
    );
    assert_eq!(
        download["with"],
        json!({"name": "postgres-fixture-tests", "path": "${{ runner.temp }}/postgres-fixtures"})
    );
    for name in [
        "Allow unprivileged user namespaces on hosted runners",
        "Set up Rust archive namespace",
    ] {
        let step = step_named(fixtures, name).unwrap_or_else(|| panic!("{name}"));
        assert_eq!(step["if"], BUILT, "{name}");
        assert_eq!(
            step["run"],
            step_named(&wf["jobs"]["rust"], name).unwrap()["run"]
        );
    }
    assert_eq!(download["if"], BUILT);
    let compiles = step_named(fixtures, "Build PostgreSQL fixtures").unwrap();
    for result in RESULTS {
        let given = values(&[("postgres-fixtures-build.result", result)]);
        let here = holds(compiles["if"].as_str().unwrap(), &given);
        assert_eq!(here, result != "success", "{result}");
    }
    let select = step_named(fixtures, SELECT).unwrap();
    assert!(select["if"].is_null());
    assert_eq!(
        select["env"]["PREBUILT"],
        format!("${{{{ {BUILT} && '1' || '0' }}}}")
    );
    let order: Vec<_> = steps(fixtures)
        .iter()
        .filter_map(|step| step["name"].as_str())
        .filter(|name| *name == SELECT || TESTS.contains(name))
        .collect();
    assert_eq!(order, [SELECT, TESTS[0], TESTS[1]]);
    for name in TESTS {
        assert!(step_named(fixtures, name).unwrap()["if"].is_null());
    }
}

/// The hosted build sees the same Python setup and PATH as both fixture test steps.
#[test]
fn hosted_fixture_build_and_tests_share_python_and_path() {
    let wf = workflow();
    let list = steps(&wf["jobs"][FIXTURES]);
    let index = |field: &str, value: &str| {
        list.iter()
            .position(|step| step[field] == value)
            .unwrap_or_else(|| panic!("no step with {field} = {value}"))
    };
    let python = index("uses", "actions/setup-python@v5");
    let build = index("name", "Build PostgreSQL fixtures");
    let [keeper, spawner] = TESTS.map(|name| index("name", name));
    assert!(
        python < build && build < keeper && build < spawner,
        "fixture steps must set up Python, build, then run the tests"
    );
    assert!(list[python]["if"].is_null());

    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().canonicalize().unwrap();
    fs::create_dir(dir.join("rust")).unwrap();
    let env = [("PATH", "/usr/bin:/bin"), ("FIXTURE_SOURCE", "--locked")];
    let print_path = "command -p printenv PATH";
    let inherited = replay(print_path, &dir, &env);
    let expected = format!("{}:{inherited}", dir.join("rust/target/debug").display());
    for step in [list[build], list[keeper], list[spawner]] {
        let command = step["with"]["command"].as_str().unwrap();
        let (before_cargo, _) = command.split_once("cargo ").unwrap();
        let (prelude, _) = before_cargo.rsplit_once('\n').unwrap();
        let prelude = prelude
            .lines()
            .skip_while(|line| line.trim() != "cd rust")
            .collect::<Vec<_>>()
            .join("\n");
        let actual = replay(&format!("{prelude}\n{print_path}"), &dir, &env);
        assert_eq!(
            actual, expected,
            "{} must set PATH from the Rust directory before invoking Cargo",
            step["name"]
        );
    }
}

/// Both test steps run what the job took: the pool's programs inside the namespace, or its own build.
#[test]
fn queue_fixture_tests_run_the_programs_the_job_selected() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::create_dir(dir.join("rust")).unwrap();
    let log = dir.join("log");
    executable(dir, "cargo", r#"echo cargo "$@" >> "$LOG""#);
    executable(dir, "namespace", r#"echo inside "$@" >> "$LOG""#);
    executable(dir, "psql", "exit 0");
    let path = format!("{}:/usr/bin:/bin", dir.display());
    let namespace = dir.join("namespace");
    let (temp_dir, namespace) = (dir.to_str().unwrap(), namespace.to_str().unwrap());
    let metadata = "/.plangraph-ci/build/target/nextest";
    let listed = format!(
        "inside cargo nextest list --archive-file {temp_dir}/postgres-fixtures/postgres-fixtures.tar.zst \
         --workspace-remap . --extract-to /.plangraph-ci/build --list-type binaries-only\n"
    );
    let reused = format!(
        "inside cargo nextest run --binaries-metadata {metadata}/binaries-metadata.json \
         --cargo-metadata {metadata}/cargo-metadata.json --no-tests=fail -E "
    );
    let built = "cargo nextest run --locked -p a --lib --no-tests=fail -E ".to_owned();
    for (prebuilt, selecting, running) in [("1", listed, reused), ("0", String::new(), built)] {
        let env_file = dir.join(format!("env-{prebuilt}"));
        fs::write(&log, "").unwrap();
        let mut env = vec![
            ("PATH", path.as_str()),
            ("LOG", log.to_str().unwrap()),
            ("PREBUILT", prebuilt),
            ("FIXTURE_TARGETS", "-p a --lib"),
            ("RUNNER_TEMP", temp_dir),
            ("GITHUB_ENV", env_file.to_str().unwrap()),
            ("RUST_ARCHIVE_NAMESPACE", namespace),
            ("RUST_ARCHIVE_ROOT", "/.plangraph-ci"),
            ("PG_DSN", "postgresql://postgres@localhost/keeper"),
        ];
        replay(&script(FIXTURES, SELECT), dir, &env);
        assert_eq!(fs::read_to_string(&log).unwrap(), selecting);
        let exported = assignments(&env_file);
        env.extend(exported.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        for name in TESTS {
            fs::write(&log, "").unwrap();
            replay(&script(FIXTURES, name), dir, &env);
            let ran = fs::read_to_string(&log).unwrap();
            assert!(ran.starts_with(&running), "{prebuilt} {name}: {ran}");
        }
    }
}
