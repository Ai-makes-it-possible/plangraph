use super::{json, load, root, steps, workflow, Command, PathBuf, Regex, Value, SETUP};

fn ci_files() -> Vec<PathBuf> {
    let mut out = vec![];
    for dir in [".github/workflows", ".github/actions"] {
        let mut stack = vec![root().join(dir)];
        while let Some(d) = stack.pop() {
            for entry in std::fs::read_dir(&d).unwrap() {
                let p = entry.unwrap().path();
                if p.is_dir() {
                    stack.push(p);
                } else if matches!(p.extension().and_then(|e| e.to_str()), Some("yml" | "yaml")) {
                    out.push(p);
                }
            }
        }
    }
    out
}

fn check_no_toolchain_env(owner: &Value, name: &str) {
    if let Some(env) = owner["env"].as_object() {
        assert!(
            env.keys()
                .all(|k| !k.eq_ignore_ascii_case("RUSTUP_TOOLCHAIN")),
            "{name}"
        );
    }
}

/// One step list: only the shared installer installs Rust, no step selects a toolchain by hand.
fn check_steps(list: &[&Value], name: &str, shared_installer: bool) -> bool {
    let bypass = Regex::new(
        r"(?i)\brustup\s+(?:toolchain|install|update|default|override|run)\b|\brustup-init\b|\bsh\.rustup\.rs\b|--default-toolchain\b|\bcargo\s+\+\S+|\bRUSTUP_TOOLCHAIN\b",
    )
    .unwrap();
    let pinned = Regex::new(r"^dtolnay/rust-toolchain@[0-9a-f]{40}$").unwrap();
    let installer = Regex::new(r"(?i)rust|toolchain").unwrap();
    let mut installs = false;
    for step in list {
        check_no_toolchain_env(step, name);
        let uses = step["uses"].as_str().unwrap_or("");
        if installer.is_match(uses) {
            assert!(
                uses == SETUP || (shared_installer && pinned.is_match(uses)),
                "{name}: {uses}"
            );
        }
        assert!(
            !shell_commands(step).any(|command| bypass.is_match(command)),
            "{name}: {step}"
        );
        if uses == SETUP {
            let with = step["with"].as_object().cloned().unwrap_or_default();
            assert!(
                with.keys()
                    .all(|k| matches!(k.as_str(), "components" | "targets" | "configure-cache")),
                "{name}"
            );
            installs = true;
        }
    }
    installs
}

/// The fallback builds in one bounded step what the shared job builds, so it needs as many cargo jobs.
#[test]
fn the_fallback_helper_build_is_the_shared_build() {
    let build = |owner: &Value| {
        let step = steps(owner).into_iter().find(|step| {
            step["with"]["command"]
                .as_str()
                .is_some_and(|command| command.starts_with("cargo build "))
        });
        let with = &step.expect("a bounded cargo build")["with"];
        (with["command"].clone(), with["seconds"].clone())
    };
    let action = load(".github/actions/fleet-helper/action.yml");
    assert_eq!(build(&action["runs"]), build(&workflow()["jobs"]["helper"]));
}

fn shell_commands(step: &Value) -> impl Iterator<Item = &str> {
    let command = (step["uses"] == "./.github/actions/bounded-step")
        .then(|| step["with"]["command"].as_str())
        .flatten();
    step["run"].as_str().into_iter().chain(command)
}

fn check_shared_pin(action: &Value) {
    let list = steps(&action["runs"]);
    let pin = list.iter().find(|step| step["id"] == "pin").unwrap();
    assert_eq!(pin["shell"], "bash");
    assert_eq!(pin["working-directory"], "${{ github.workspace }}");
    let installer = list
        .iter()
        .find(|step| {
            step["uses"]
                .as_str()
                .is_some_and(|uses| uses.starts_with("dtolnay/rust-toolchain@"))
        })
        .unwrap();
    assert_eq!(
        installer["with"]["toolchain"],
        "${{ steps.pin.outputs.toolchain }}"
    );
    let script = pin["run"].as_str().unwrap();
    assert!(
        script.contains("rust-toolchain.toml"),
        "pin step does not read the checkout pin"
    );
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("github-output");
    for channel in ["1.2.3", "1.45.6"] {
        std::fs::write(
            dir.path().join("rust-toolchain.toml"),
            format!("[toolchain]\nchannel = \"{channel}\"\n"),
        )
        .unwrap();
        std::fs::write(&output, "").unwrap();
        let result = Command::new("bash")
            .args(["-euo", "pipefail", "-c", script])
            .current_dir(dir.path())
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("GITHUB_OUTPUT", &output)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(
            std::fs::read_to_string(&output).unwrap(),
            format!("toolchain={channel}\n")
        );
    }
}

#[test]
fn every_ci_file_uses_the_shared_rust_toolchain_installer_and_every_cargo_job_installs_it() {
    let cargo = Regex::new(r"\bcargo\b").unwrap();
    for path in ci_files() {
        let name = path.strip_prefix(root()).unwrap().display().to_string();
        let doc = load(&name);
        check_no_toolchain_env(&doc, &name);
        if let Some(all) = doc["jobs"].as_object() {
            for (id, job) in all {
                let label = format!("{name}:{id}");
                check_no_toolchain_env(job, &label);
                for key in ["container", "services"] {
                    if let Some(map) = job[key].as_object() {
                        if key == "container" {
                            check_no_toolchain_env(&job[key], &label);
                        } else {
                            map.values().for_each(|s| check_no_toolchain_env(s, &label));
                        }
                    }
                }
                let list = steps(job);
                let installs = check_steps(&list, &label, false);
                // A job that runs cargo, itself or through the action that builds the fleet helper, installs the pin.
                let runs_cargo = list.iter().any(|s| {
                    shell_commands(s).any(|command| cargo.is_match(command))
                        || s["uses"] == json!("./.github/actions/fleet-helper")
                });
                if runs_cargo {
                    assert!(installs, "{label} runs cargo without the shared installer");
                }
            }
        } else if doc["runs"]["steps"].is_array() {
            let list = steps(&doc["runs"]);
            let shared = path.parent().unwrap() == root().join(".github/actions/setup-rust");
            check_steps(&list, &name, shared);
            if shared {
                check_shared_pin(&doc);
            }
        }
    }
}

#[test]
fn bounded_step_commands_cannot_select_a_different_toolchain() {
    for command in ["rustup toolchain install nightly", "cargo +nightly test"] {
        let step = json!({
            "uses": "./.github/actions/bounded-step",
            "with": {"command": command}
        });
        assert!(
            std::panic::catch_unwind(|| check_steps(&[&step], "fixture", false)).is_err(),
            "accepted {command}"
        );
    }
}

/// Both Windows spawner test modes need pytest and a CI executable Cargo can relink around.
#[test]
fn windows_spawner_tests_prepare_pytest_and_a_staged_policy() {
    let workflow = workflow();
    let list = steps(&workflow["jobs"]["rust-windows"]);
    let index = |field: &str, value: &str| {
        list.iter()
            .position(|step| step[field] == json!(value))
            .unwrap_or_else(|| panic!("missing Windows step {value}"))
    };
    let python = index("uses", "actions/setup-python@v5");
    let packages = index(
        "name",
        "Install pinned Python dependencies for Windows Rust tests",
    );
    let policy = index("name", "Build the Windows CI policy");
    assert!(list[python]["if"].is_null());
    assert!(list[packages]["if"].is_null());
    assert!(list[policy]["if"].is_null());
    let install = list[packages]["run"].as_str().unwrap();
    assert!(install.contains("--require-hashes") && install.contains("../requirements-ci.txt"));
    let build = list[policy]["run"].as_str().unwrap();
    assert!(build.contains("cargo build --locked -p plangraph-cli --bin plangraph"));
    assert!(build.contains("cp ") && build.contains("PLANGRAPH_CI_BIN="));
    for test in ["cargo test -p pg-spawnd", "Affected Windows Rust tests"] {
        let test = index("name", test);
        assert!(python < packages && packages < test && policy < test);
    }
}

/// The native admission successor must run even when only the spawner is selected on Windows.
#[test]
fn decision_admission_regressions_keep_windows_and_postgres_selection() {
    let workflow = workflow();
    let windows = &workflow["jobs"]["rust-windows"];
    let admission = steps(windows)
        .into_iter()
        .find(|step| step["name"] == "Protected decision admission on Windows")
        .expect("missing Windows admission selection");
    assert!(admission["if"].is_null());
    let command = admission["run"].as_str().unwrap();
    assert!(command.contains("cargo test --locked -p plangraph-cli --test decision_text"));
    assert!(command.contains(
        "--exact spawn_base::spawner_admission_honors_only_the_unique_protected_operator_waiver"
    ));
    assert!(command.contains("grep -Fx 'running 1 test'"));

    let fixtures = &workflow["jobs"]["postgres-fixtures"];
    assert_eq!(
        fixtures["env"]["FIXTURE_TARGETS"],
        workflow["jobs"]["postgres-fixtures-build"]["env"]["FIXTURE_TARGETS"]
    );
    let targets = fixtures["env"]["FIXTURE_TARGETS"].as_str().unwrap();
    for target in [
        "decision_text",
        "keeper_decision_rows",
        "keeper_decision_reads",
        "owner_web",
    ] {
        assert!(targets.contains(&format!("--test {target}")), "{target}");
    }
}

/// Native selection leaves windows-required empty. Exercise the projection and both downstream gates.
#[cfg(unix)]
#[test]
fn native_decision_admission_adds_windows_and_preserves_pytest_coverage() {
    use super::shared_helper::condition::holds;
    use std::collections::BTreeMap;

    let workflow = workflow();
    let jobs = &workflow["jobs"];
    let select = &jobs["select"];
    assert_eq!(
        select["outputs"]["decision-admission"],
        "${{ steps.decision-regressions.outputs.required }}"
    );
    let step = steps(select)
        .into_iter()
        .find(|step| step["id"] == "decision-regressions")
        .unwrap();
    let run = step["run"].as_str().unwrap();
    let windows = jobs["rust-windows"]["if"].as_str().unwrap();
    let fixture = jobs["postgres-fixtures"]["if"].as_str().unwrap();
    assert!(fixture.contains("needs.select.outputs.pytest-postgres == 'true'"));
    let gate = steps(&jobs["ci-gate"])
        .into_iter()
        .find(|step| step["name"] == "Gate (jobs added beside the suites)")
        .unwrap();
    assert!(gate["run"]
        .as_str()
        .unwrap()
        .contains(r#"if [ "$DECISION_ADMISSION" = true ]; then require rust-windows; fi"#));
    assert!(gate["run"]
        .as_str()
        .unwrap()
        .contains(r#"if [ "$PYTEST_PG" = true ]; then require postgres-fixtures; fi"#));
    for (rust, pytest, affected, expected) in [
        ("true", "false", "src/plangraph/spawner/base_fresh.py", true),
        ("false", "true", "", true),
        ("true", "false", "", false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("output");
        let command = format!("{}\n{run}", r#"git() { printf '%s' "$FIXTURE_DIFF"; }"#);
        let result = Command::new("bash")
            .args(["-ec", &command])
            .env("BASE_SHA", "a".repeat(40))
            .env("HEAD_SHA", "b".repeat(40))
            .env("PYTEST_PG", pytest)
            .env("FIXTURE_DIFF", affected)
            .env("GITHUB_OUTPUT", &output)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        let selected = std::fs::read_to_string(&output).unwrap_or_default();
        assert_eq!(selected.trim(), if expected { "required=true" } else { "" });
        let values = BTreeMap::from([
            ("windows-required".to_owned(), String::new()),
            ("rust".to_owned(), rust.to_owned()),
            ("decision-admission".to_owned(), expected.to_string()),
        ]);
        assert_eq!(holds(windows, &values), expected);
    }
}

/// Check setup and cache rules for each Rust job with both placement tiers.
#[test]
fn self_hosted_rust_jobs_use_local_target_and_skip_cache() {
    super::runner_routing::assert_rust_runner_setup();
}

const PLACEMENT: &str = "pg-placement-rules";

/// `path` as one word of a shell script.
pub(super) fn quoted(path: &std::path::Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', "'\\''"))
}

/// The shared job, the fallback build, the staging and the action's check handle one set of binaries, and the
/// placement helper lands where the Python fixture looks before it starts its own build.
#[cfg(target_os = "linux")]
#[test]
fn the_fleet_helper_hands_every_built_binary_to_its_users() {
    use pg_worker_core::executable_test_support::write_ready_script;
    let workflow = workflow();
    let action = load(".github/actions/fleet-helper/action.yml");
    let step = |owner: &Value, name: &str| {
        let found = super::step_named(owner, name).unwrap_or_else(|| panic!("{name}"));
        let script = found["run"].as_str().or(found["with"]["command"].as_str());
        script.unwrap().to_owned()
    };
    let binaries = |command: String| {
        let named = Regex::new(r"--bin (\S+)").unwrap();
        let found = named.captures_iter(&command).map(|c| c[1].to_owned());
        found.collect::<std::collections::BTreeSet<_>>()
    };
    let shared = &workflow["jobs"]["helper"];
    let built = binaries(step(shared, "Build Rust CLIs for Python integration tests"));
    assert_eq!(
        built,
        binaries(step(&action["runs"], "Build fleet projection helper"))
    );
    assert!(built.contains(PLACEMENT), "{built:?}");

    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let ran = dir.join("helper-ran");
    // The stubs name their source and their binary, so a swapped one is seen.
    let marker = quoted(&ran);
    let stub = |source: &str, name: &str| format!("#!/bin/sh\necho {source}:{name} >> {marker}\n");
    let build = |release: &std::path::Path, source: &str| {
        std::fs::create_dir_all(release).unwrap();
        for name in &built {
            write_ready_script(release, name, &stub(source, name));
        }
        std::fs::write(release.join("libpg_spawnd.so"), "routing library").unwrap();
    };
    build(&dir.join("target/release"), "shared");
    let run = |script: &str, env: &[(&str, &std::path::Path)]| {
        let out = Command::new("bash")
            .args(["-c", script])
            .current_dir(root())
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("RUNNER_TEMP", dir)
            .env("GITHUB_PATH", dir.join("path"))
            .env("GITHUB_ENV", dir.join("env"))
            .envs(env.iter().copied())
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    run(
        &step(shared, "Stage the helper with its tree id"),
        &[("CARGO_TARGET_DIR", &dir.join("target"))],
    );

    let take = step(&action["runs"], "Take the shared helper");
    let taken = |name: &str| {
        let output = dir.join(name);
        run(&take, &[("GITHUB_OUTPUT", &output)]);
        std::fs::read_to_string(output).unwrap_or_default()
    };
    assert_eq!(taken("complete"), "ready=true\n");

    // A helper of another tree, or one that cannot run, fails the job and builds nothing.
    let refuse = |name: &str, message: &str| {
        let output = dir.join(name);
        let out = Command::new("bash")
            .args(["-c", &take])
            .current_dir(root())
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("RUNNER_TEMP", dir)
            .env("GITHUB_OUTPUT", &output)
            .output()
            .unwrap();
        assert!(!out.status.success(), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stdout).contains(message),
            "{out:?}"
        );
        assert_eq!(std::fs::read_to_string(output).unwrap_or_default(), "");
    };
    let tree = dir.join("fleet-helper/tree");
    let own_tree = std::fs::read_to_string(&tree).unwrap();
    std::fs::write(&tree, "another tree\n").unwrap();
    refuse("other-tree", "built from another tree");
    std::fs::write(&tree, own_tree).unwrap();
    let broken = dir.join("fleet-helper/pg-spawnd");
    let working = std::fs::read_to_string(&broken).unwrap();
    std::fs::write(&broken, "#!/bin/sh\nexit 3\n").unwrap();
    refuse("broken", "cannot run on this runner");
    std::fs::write(&broken, working).unwrap();
    assert_eq!(taken("restored"), "ready=true\n");

    // The fixture compares the helper's time with every Rust source of the checkout.
    let source = dir.join("source.rs");
    std::fs::write(&source, "").unwrap();
    let staged = dir.join("fleet-helper");
    let aside = dir.join("fleet-helper-aside");
    let expose = step(&action["runs"], "Expose the fleet helper");
    let configured = dir.join("configured target");
    let checkout = dir.join("checkout/rust/target");
    let fallback = dir.join("fallback");
    std::fs::create_dir(&fallback).unwrap();
    // A shared run has no local release build; a fallback run has no shared artifact.
    for (ready, from) in [("true", "shared"), ("", "local")] {
        if ready.is_empty() {
            std::fs::rename(&staged, &aside).unwrap();
        }
        for (target, variable, value) in [
            (&configured, "CARGO_TARGET_DIR", &configured),
            (&checkout, "GITHUB_WORKSPACE", &dir.join("checkout")),
        ] {
            if ready.is_empty() {
                build(&target.join("release"), from);
            }
            let ready = std::path::Path::new(ready);
            run(
                &expose,
                &[("SHARED_HELPER_READY", ready), (variable, value)],
            );
            let exposed = target.join("debug").join(PLACEMENT);
            let written = |path: &std::path::Path| path.metadata().unwrap().modified().unwrap();
            assert!(written(&exposed) >= written(&source), "{exposed:?}");
            let held = std::fs::read_to_string(&exposed).unwrap();
            assert_eq!(held, stub(from, PLACEMENT));
            assert!(Command::new(&exposed).status().unwrap().success());
            std::fs::remove_file(exposed).unwrap();
        }
    }
    std::fs::rename(&aside, &staged).unwrap();
    std::fs::remove_file(staged.join(PLACEMENT)).unwrap();
    // A helper that did not arrive whole fails the job: nothing builds in its place.
    let refused = Command::new("bash")
        .args(["-c", &take])
        .current_dir(root())
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("RUNNER_TEMP", dir)
        .env("GITHUB_OUTPUT", dir.join("incomplete"))
        .output()
        .unwrap();
    assert!(!refused.status.success(), "{refused:?}");
    assert_eq!(
        std::fs::read_to_string(dir.join("incomplete")).unwrap_or_default(),
        ""
    );

    // The Python fixture runs what the action exposed and starts no cargo build of its own.
    run(
        &expose,
        &[
            ("SHARED_HELPER_READY", std::path::Path::new("")),
            ("CARGO_TARGET_DIR", &configured),
        ],
    );
    let bin = dir.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let cargo = dir.join("cargo-ran");
    let log = quoted(&cargo);
    let log = format!("#!/bin/sh\necho \"$@\" >> {log}\nexit 9\n");
    write_ready_script(&bin, "cargo", &log);
    // Publishing a fixture runs it once.
    std::fs::remove_file(&cargo).unwrap();
    let _ = std::fs::remove_file(&ran);
    let mut python = super::python_inputs::test_python::command();
    let inherited = python
        .get_envs()
        .find_map(|(name, value)| (name == "PATH").then_some(value).flatten())
        .unwrap()
        .to_owned();
    let path = std::iter::once(bin).chain(std::env::split_paths(&inherited));
    // A CI run selects and reorders tests through these; the probe runs the one it names.
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("PYTEST_") {
            python.env_remove(name);
        }
    }
    let out = python
        .current_dir(root())
        .env("PATH", std::env::join_paths(path).unwrap())
        .env("CARGO_TARGET_DIR", &configured)
        .args(["-m", "pytest", "-q", "-p", "no:cacheprovider", "--basetemp"])
        .arg(dir.join("pytest"))
        .args([
            "tests/test_keeper_placement_bridge.py",
            "-k",
            "real_rust_helper",
        ])
        .output()
        .unwrap();
    // The stub answers no request, so that test fails; an interrupted or empty run ends with another status.
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let called = std::fs::read_to_string(&ran).unwrap_or_default();
    assert_eq!(called, format!("local:{PLACEMENT}\n"), "{out:?}");
    assert!(!cargo.exists(), "{out:?}");
}
