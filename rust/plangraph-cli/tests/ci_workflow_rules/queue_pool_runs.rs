//! What a pool run keeps to itself and needs from its runner: its state, the archive namespace, the canary.
use super::expressions::evaluate;
use super::steps::{assignments, executable, position, replay, script};
use crate::apt_retries::apt_cache;
use crate::toolchain::quoted;
use crate::{load, step_named, steps, workflow};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;

const ISOLATION: &str = "Pool run isolation";
const NAMESPACE: &str = "Set up Rust archive namespace";

/// The whole condition of a cache step is false once a run is on the pool, for a merge group and for the push
/// that would otherwise save.
fn assert_off_in_a_pool_run(step: &serde_json::Value) {
    let condition = step["if"].as_str().unwrap();
    let condition = condition.trim_start_matches("${{").trim_end_matches("}}");
    for event in ["merge_group", "push"] {
        let context: BTreeMap<String, String> = [
            ("env.CI_SELF_HOSTED_RUN", "1"),
            ("github.event_name", event),
            ("github.event.repository.default_branch", "main"),
            ("github.ref", "refs/heads/main"),
            ("github.run_attempt", "1"),
            ("runner.environment", "self-hosted"),
            ("env.CI_RUST_WARM", ""),
            ("steps.apt-bubblewrap.outputs.cache-hit", "false"),
            ("steps.apt-protobuf.outputs.cache-hit", "false"),
            ("env.CI_APT_STORED_bubblewrap", "1"),
            ("env.CI_APT_STORED_protobuf", "1"),
            ("needs.select.outputs.affected", "false"),
            ("needs.postgres-fixtures-build.result", "success"),
            ("steps.rust-cache.outputs.cache-hit", "false"),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect();
        let holds = evaluate(&format!("${{{{ {condition} }}}}"), &context).truthy();
        assert!(!holds, "{event}: {step}");
    }
}

/// A pool run builds, fetches and installs inside its own folder under RUNNER_TEMP.
#[test]
fn queue_pool_runs_keep_cargo_and_python_state_to_the_run() {
    let wf = workflow();
    let mut scripts = vec![];
    let mut caches_of_jobs = 0;
    for id in [
        "helper",
        "postgres-fixtures-build",
        "rust",
        "rust-test",
        "rust-spike",
    ] {
        let job = &wf["jobs"][id];
        let step = step_named(job, ISOLATION).unwrap_or_else(|| panic!("{id}"));
        assert_eq!(
            step["if"],
            "github.event_name == 'merge_group' && env.CI_SELF_HOSTED_RUN == '1'"
        );
        scripts.push(step["run"].as_str().unwrap().to_owned());
        let at = position(job, |step| step["name"] == ISOLATION);
        // Each job holds the one restore and the one save around its own installer, or none.
        match apt_cache::INSTALLERS.iter().find(|entry| entry.0 == id) {
            Some((_, name, kind, target)) => {
                apt_cache::assert_apt_cache_wraps_installer(job, name, kind, target)
            }
            None => assert!(
                steps(job)
                    .iter()
                    .all(|s| !apt_cache::is_apt_package_cache(s)),
                "{id}"
            ),
        }
        // Only the checkout, the system packages and the toolchain come first.
        for earlier in &steps(job)[..at] {
            let uses = earlier["uses"].as_str().unwrap_or_default();
            assert!(
                uses.starts_with("actions/checkout@")
                    || uses == "./.github/actions/setup-rust"
                    || apt_cache::is_apt_package_cache(earlier)
                    || earlier["name"] == "Install protobuf compiler"
                    || earlier["name"] == "Hosted cargo build settings"
                    || earlier["name"] == "Self-hosted cargo build settings",
                "{id}: {earlier}"
            );
        }
        for step in steps(job) {
            if step["uses"]
                .as_str()
                .is_some_and(|uses| uses.contains("cache"))
            {
                assert_off_in_a_pool_run(step);
                caches_of_jobs += usize::from(!apt_cache::is_apt_package_cache(step));
            }
        }
    }
    assert_eq!(caches_of_jobs, 6);
    assert!(scripts.windows(2).all(|pair| pair[0] == pair[1]));

    let temp = tempfile::tempdir().unwrap();
    let written = |name: &str| {
        let env = temp.path().join(name);
        replay(
            &scripts[0],
            temp.path(),
            &[
                ("PATH", "/usr/bin:/bin"),
                ("RUNNER_TEMP", temp.path().to_str().unwrap()),
                ("GITHUB_ENV", env.to_str().unwrap()),
            ],
        );
        assignments(&env)
    };
    let (first, second) = (written("first"), written("second"));
    for name in ["CARGO_HOME", "PIP_CACHE_DIR", "PYTHONUSERBASE"] {
        let folder = Path::new(&first[name]);
        assert!(folder.starts_with(temp.path()), "{name}");
        assert_ne!(first[name], second[name], "{name}");
    }
    assert_eq!(first["RUSTC_WRAPPER"], "");
    assert_eq!(first["CARGO_INCREMENTAL"], "0");

    let nextest = load(".github/actions/setup-nextest/action.yml");
    let caches: Vec<_> = steps(&nextest["runs"])
        .into_iter()
        .filter(|step| {
            step["uses"]
                .as_str()
                .is_some_and(|uses| uses.starts_with("actions/cache"))
        })
        .collect();
    assert_eq!(caches.len(), 1);
    assert_eq!(
        caches[0]["if"],
        "github.event_name != 'merge_group' || env.CI_SELF_HOSTED_RUN != '1'"
    );
}

/// The archive is built in `rust` or `postgres-fixtures-build` and run by jobs that may be on another
/// computer: `env!("CARGO")` must name the same file in both.
#[test]
fn queue_archive_namespace_gives_the_toolchain_one_path() {
    for (job, users) in [
        ("rust", &["cargo nextest archive"][..]),
        (
            "postgres-fixtures-build",
            &["Build PostgreSQL fixture test archive"][..],
        ),
        (
            "postgres-fixtures",
            &["Select the fixture test programs"][..],
        ),
        (
            "rust-test",
            &[
                "Extract Rust test archive",
                "cargo nextest run",
                "Native writer lifecycle (Python 3.14)",
            ][..],
        ),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        executable(dir, "bwrap", r#"printf '%s\n' "$@""#);
        // Only the namespace may run cargo; the fake one above starts nothing.
        executable(dir, "cargo", "exit 9");
        let sysroot = dir.join("toolchains/pinned");
        fs::create_dir_all(sysroot.join("bin")).unwrap();
        executable(dir, "rustc", &format!("echo {}", quoted(&sysroot)));
        fs::create_dir(dir.join(".config")).unwrap();
        fs::write(dir.join(".config/nextest.toml"), "").unwrap();
        let env_file = dir.join("env");
        let path = format!("{}:/usr/bin:/bin", dir.display());
        let base = [
            ("PATH", path.as_str()),
            ("CI_SELF_HOSTED_RUN", "1"),
            ("RUNNER_TEMP", dir.to_str().unwrap()),
            ("RUST_SHARD_DIR", dir.to_str().unwrap()),
            ("RUST_PACKAGES", ""),
            ("GITHUB_ENV", env_file.to_str().unwrap()),
            ("GITHUB_WORKSPACE", dir.to_str().unwrap()),
            ("PREBUILT", "1"),
            ("FIXTURE_TARGETS", "-p pg-spawnd --lib"),
        ];
        replay(&script(job, NAMESPACE), dir, &base);
        let exported = assignments(&env_file);
        let mut env = base.to_vec();
        env.extend(exported.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        let mount = format!(
            "--ro-bind\n{}\n/.plangraph-ci/toolchain\n--setenv\nPATH\n/.plangraph-ci/toolchain/bin:{path}\n",
            sysroot.display()
        );
        for name in users {
            let script = script(job, name).replace("${{ matrix.shard }}", "1");
            let args = replay(&script, dir, &env);
            assert!(args.contains(&mount), "{job} {name}: {args}");
            assert!(args.contains("\ncargo\nnextest\n"), "{job} {name}: {args}");
        }
    }
}

/// The canary is where a runner earns its label, so it refuses one that could not run a pool job.
#[test]
fn queue_canary_refuses_a_runner_without_the_archive_prerequisites() {
    let support = load(".github/workflows/ci-queue-support.yml");
    let script = steps(&support["jobs"]["runner-canary"])[0]["run"]
        .as_str()
        .unwrap()
        .to_owned();
    let admits = |os: &str, uid: u32, bwrap: Option<i32>, glibc: &str, pythons: &[&str]| {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        executable(dir, "id", &format!("[ \"$1\" = -u ] || exit 9\necho {uid}"));
        let answer = format!("[ \"$1\" = GNU_LIBC_VERSION ] || exit 9\necho '{glibc}'");
        executable(dir, "getconf", &answer);
        if let Some(status) = bwrap {
            // Installed bubblewrap reports its version also where user namespaces are off.
            let probe = "[ \"$1\" = --version ] && exit 0\n[ \"$1\" = --unshare-user ] || exit 9";
            executable(dir, "bwrap", &format!("{probe}\nexit {status}"));
        }
        for python in pythons {
            let installed = dir.join("Python").join(python);
            fs::create_dir_all(&installed).unwrap();
            fs::write(installed.join("x64.complete"), "").unwrap();
        }
        Command::new("/bin/bash")
            .args(["-e", "-c", &script])
            .env_clear()
            .env("PATH", dir)
            .env("RUNNER_OS", os)
            .env("RUNNER_TOOL_CACHE", dir)
            .status()
            .unwrap()
            .success()
    };
    let python = &["3.12.9"][..];
    assert!(admits("Linux", 1000, Some(0), "glibc 2.39", python));
    assert!(!admits("macOS", 1000, Some(0), "glibc 2.39", python));
    assert!(!admits("Linux", 0, Some(0), "glibc 2.39", python));
    assert!(!admits("Linux", 1000, None, "glibc 2.39", python));
    assert!(!admits("Linux", 1000, Some(1), "glibc 2.39", python));
    assert!(!admits("Linux", 1000, Some(0), "glibc 2.35", python));
    for others in [&[][..], &["3.14.2"][..]] {
        assert!(!admits("Linux", 1000, Some(0), "glibc 2.39", others));
    }
}

/// A runner that passed the canary has every Python version a job of the pool sets up.
#[test]
fn queue_canary_asks_for_each_python_a_pool_job_sets_up() {
    let support = load(".github/workflows/ci-queue-support.yml");
    let canary = steps(&support["jobs"]["runner-canary"])[0]["run"]
        .as_str()
        .unwrap()
        .to_owned();
    let tests = load(".github/workflows/tests.yml");
    let mut versions = Vec::new();
    for (name, job) in tests["jobs"].as_object().unwrap() {
        let pool = job["runs-on"]
            .as_str()
            .is_some_and(|place| place.contains("queue-linux-runner"));
        if !pool {
            continue;
        }
        for step in steps(job) {
            let uses = step["uses"].as_str().unwrap_or_default();
            if uses.starts_with("actions/setup-python@") {
                let version = step["with"]["python-version"].as_str().unwrap();
                assert!(
                    canary.contains(&format!("/Python/{version}.*/x64.complete")),
                    "{name} sets up Python {version}"
                );
                versions.push(version.to_owned());
            }
        }
    }
    assert!(!versions.is_empty(), "no pool job sets up Python");
}
