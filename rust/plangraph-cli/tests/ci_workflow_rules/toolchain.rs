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

/// Check setup and cache rules for each Rust job with both placement tiers.
#[test]
fn self_hosted_rust_jobs_use_local_target_and_skip_cache() {
    super::runner_routing::assert_rust_runner_setup();
}
