use regex::Regex;
use saphyr::{LoadableYamlNode, Yaml};
use std::{fs, path::Path};

const ALWAYS: [&str; 4] = ["scrub", "file-size", "new-code-lang", "changelog-docs"];
const SELECTED_PACKAGES: &str = "${{ needs.select.outputs.rust-packages }}";
const SETUP_RUST: &str = "./.github/actions/setup-rust";
const WORKFLOW: &str = include_str!("../../../.github/workflows/tests.yml");

fn node<'a, 'yaml>(yaml: &'a Yaml<'yaml>, key: &str) -> &'a Yaml<'yaml> {
    yaml.as_mapping_get(key)
        .unwrap_or_else(|| panic!("missing {key}"))
}

fn text<'a>(yaml: &'a Yaml<'_>, key: &str) -> &'a str {
    node(yaml, key).as_str().unwrap()
}

fn steps<'a, 'yaml>(job: &'a Yaml<'yaml>) -> &'a [Yaml<'yaml>] {
    node(job, "steps").as_sequence().unwrap()
}

fn step<'a, 'yaml>(job: &'a Yaml<'yaml>, name: &str) -> &'a Yaml<'yaml> {
    steps(job)
        .iter()
        .find(|entry| entry.as_mapping_get("name").and_then(Yaml::as_str) == Some(name))
        .unwrap_or_else(|| panic!("missing {name} step"))
}

#[test]
fn ci_gate_needs_every_always_job_and_passes_the_ratchet_bases() {
    let workflow = Yaml::load_from_str(WORKFLOW).unwrap();
    let jobs = node(&workflow[0], "jobs");
    let gate = node(jobs, "ci-gate");
    assert_eq!(text(gate, "if"), "${{ always() }}");
    for name in ALWAYS {
        assert!(
            node(gate, "needs")
                .as_sequence()
                .unwrap()
                .iter()
                .any(|job| job.as_str() == Some(name)),
            "{name}"
        );
        let job = node(jobs, name);
        assert_eq!(text(job, "needs"), "select");
        assert_eq!(text(job, "if"), "${{ !cancelled() && needs.select.outputs.duplicate == '' && needs.select.result != 'skipped' }}");
    }
    for (job, var, base) in [
        ("file-size", "FILESIZE_REQUIRE_BASE", "github.event.before || github.event_name == 'pull_request' && 'origin/main' || 'HEAD~1'"),
        ("changelog-docs", "CHANGELOG_BASE", "github.event.before || github.event.merge_group.base_sha || ''"),
    ] {
        let steps = steps(node(jobs, job));
        assert_eq!(node(node(&steps[0], "with"), "fetch-depth").as_integer(), Some(0));
        let env = steps.iter().find_map(|s| s.as_mapping_get("env").and_then(|e| e.as_mapping_get(var))).unwrap();
        assert_eq!(env.as_str().unwrap(), format!(
            "${{{{ github.event_name == 'push' && github.event.before != '{}' && {base} }}}}", "0".repeat(40)
        ));
    }
}

#[test]
fn all_hosted_rust_consumers_keep_selected_crates_and_full_workspace_fallback() {
    let workflow = Yaml::load_from_str(WORKFLOW).unwrap();
    let jobs = node(&workflow[0], "jobs");
    for (job, name, command) in [
        (
            "rust",
            "cargo nextest archive",
            "cargo nextest archive --profile ci \"${packages[@]}\"",
        ),
        (
            "rust-lint",
            "cargo clippy",
            "cargo clippy \"${packages[@]}\" --all-targets",
        ),
    ] {
        let step = step(node(jobs, job), name);
        assert_eq!(text(node(step, "env"), "RUST_PACKAGES"), SELECTED_PACKAGES);
        let run = text(step, "run");
        assert!(
            run.contains("packages=(); for p in $RUST_PACKAGES; do packages+=(-p \"$p\"); done")
        );
        assert!(run.contains(command), "{job}");
    }
    for (job, package) in [
        ("rust-windows", "pg-spawnd"),
        ("rust-windows-core", "pg-worker-core"),
    ] {
        let job = node(jobs, job);
        assert!(steps(job).iter().any(|s| s
            .as_mapping_get("run")
            .and_then(Yaml::as_str)
            .is_some_and(|run| run.contains(&format!("cargo test -p {package}")))));
    }
}

#[test]
fn affected_python_jobs_pin_checkout_selection_and_postgres_inputs() {
    let workflow = Yaml::load_from_str(WORKFLOW).unwrap();
    let triggers = node(&workflow[0], "on");
    assert!(triggers.as_mapping_get("schedule").is_none());
    for event in ["push", "merge_group", "workflow_dispatch"] {
        assert!(triggers.as_mapping_get(event).is_some(), "{event}");
    }
    let jobs = node(&workflow[0], "jobs");
    assert!(steps(node(jobs, "select")).iter().any(|s| s
        .as_mapping_get("run")
        .and_then(Yaml::as_str)
        .is_some_and(|run| run.contains(r#" -- ci select --event "${{ github.event_name }}""#))));
    for (job, name) in [
        ("pytest", "pytest (affected_tests.py run)"),
        (
            "pytest-postgres",
            "pytest (affected_tests.py run, contract suite + keeper storage tests on Postgres)",
        ),
    ] {
        let job_doc = node(jobs, job);
        assert_eq!(
            node(node(&steps(job_doc)[0], "with"), "fetch-depth").as_integer(),
            Some(0)
        );
        let step = step(job_doc, name);
        assert_eq!(
            text(node(step, "env"), "BASE_SHA"),
            "${{ needs.select.outputs.base }}"
        );
        let script = text(node(step, "with"), "command");
        if job == "pytest-postgres" {
            let sources = script
                .lines()
                .find(|line| line.contains("printf '%s\\n' tests/test_keeper_*.py"))
                .unwrap();
            for path in [
                "tests/test_projector_ddl.py",
                "tests/test_worker_claim.py",
                "tests/test_claim_parity_dispatch.py",
            ] {
                assert!(
                    sources.split_whitespace().any(|word| word == path),
                    "{path}"
                );
            }
            assert_eq!(
                script
                    .matches("--within tests/contract \"${FILES[@]}\"")
                    .count(),
                2
            );
        } else {
            assert!(script.contains("tools/affected_tests.py --base \"$BASE_SHA\""));
        }
    }
}

fn yaml_files(dir: &Path, files: &mut Vec<std::path::PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            yaml_files(&entry.path(), files);
        } else if entry
            .path()
            .extension()
            .is_some_and(|e| e == "yaml" || e == "yml")
        {
            files.push(entry.path());
        }
    }
}

/// Scan every step and environment scope, including nested composite actions.
fn bypass(yaml: &Yaml<'_>, shared: bool, installers: &Regex, shell: &Regex) -> bool {
    if let Some(map) = yaml.as_mapping() {
        let uses = yaml
            .as_mapping_get("uses")
            .and_then(Yaml::as_str)
            .unwrap_or("");
        let action = uses.split('@').next().unwrap_or_default();
        if installers.is_match(action) && uses != SETUP_RUST {
            let direct_pin = uses
                .strip_prefix("dtolnay/rust-toolchain@")
                .is_some_and(|sha| sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()));
            if !shared || !direct_pin {
                return true;
            }
            if yaml
                .as_mapping_get("with")
                .and_then(|with| with.as_mapping_get("toolchain"))
                .and_then(Yaml::as_str)
                != Some("${{ steps.pin.outputs.toolchain }}")
            {
                return true;
            }
        }
        if uses == SETUP_RUST
            && yaml
                .as_mapping_get("with")
                .and_then(Yaml::as_mapping)
                .is_some_and(|with| {
                    with.keys().any(|key| {
                        !matches!(
                            key.as_str(),
                            Some("components" | "targets" | "configure-cache")
                        )
                    })
                })
        {
            return true;
        }
        if yaml
            .as_mapping_get("env")
            .and_then(Yaml::as_mapping)
            .is_some_and(|env| {
                env.keys().any(|key| {
                    key.as_str()
                        .is_some_and(|key| key.eq_ignore_ascii_case("RUSTUP_TOOLCHAIN"))
                })
            })
        {
            return true;
        }
        if yaml
            .as_mapping_get("run")
            .and_then(Yaml::as_str)
            .is_some_and(|run| shell.is_match(run))
        {
            return true;
        }
        return map
            .values()
            .any(|child| bypass(child, shared, installers, shell));
    }
    yaml.as_sequence().is_some_and(|children| {
        children
            .iter()
            .any(|child| bypass(child, shared, installers, shell))
    })
}

#[test]
fn workflows_and_composite_actions_use_the_shared_rust_pin() {
    let installers = Regex::new(r"(?i)rust|toolchain").unwrap();
    let shell = Regex::new(r"(?i)\brustup\s+(?:toolchain|install|update|default|override|run)\b|\brustup-init\b|\bsh\.rustup\.rs\b|--default-toolchain\b|\bcargo\s+\+\S+|\bRUSTUP_TOOLCHAIN\b").unwrap();
    for sample in [
        "run: rustup toolchain install nightly",
        "run: cargo +stable test",
        "env: { rustup_toolchain: nightly }",
        "uses: dtolnay/rust-toolchain@nightly",
        "uses: ./.github/actions/setup-rust\nwith: { toolchain: nightly }",
    ] {
        let doc = Yaml::load_from_str(sample).unwrap();
        assert!(bypass(&doc[0], false, &installers, &shell), "{sample}");
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(".github");
    let mut files = Vec::new();
    yaml_files(&root.join("workflows"), &mut files);
    yaml_files(&root.join("actions"), &mut files);
    for file in files {
        let source = fs::read_to_string(&file).unwrap();
        let doc = Yaml::load_from_str(&source).unwrap_or_else(|error| panic!("{file:?}: {error}"));
        let shared = file == root.join("actions/setup-rust/action.yml");
        assert!(
            doc.iter()
                .all(|node| !bypass(node, shared, &installers, &shell)),
            "{file:?} bypasses the shared Rust installer"
        );
    }
}

#[test]
fn legacy_lander_display_names_match_the_hosted_workflow() {
    let workflow = Yaml::load_from_str(WORKFLOW).unwrap();
    let jobs = node(&workflow[0], "jobs");
    let lander = include_str!("../../../tools/merge_batch_land.py");
    let names = Regex::new(r#""([^"]+)":\s*"([^"]+)""#).unwrap();
    for mapping in ["JOB_DISPLAY", "SHARD_DISPLAY"] {
        let table = lander
            .split_once(&format!("{mapping} = {{"))
            .unwrap()
            .1
            .split_once("\n}")
            .unwrap()
            .0;
        let entries: Vec<_> = names.captures_iter(table).collect();
        assert_eq!(entries.len(), if mapping == "JOB_DISPLAY" { 10 } else { 3 });
        for entry in entries {
            let (id, expected) = (&entry[1], &entry[2]);
            let displayed = text(node(jobs, id), "name");
            if mapping == "SHARD_DISPLAY" {
                assert!(
                    displayed.starts_with(&format!("{expected} (shard ")),
                    "{id}: {displayed}"
                );
            } else if id == "ci-gate" {
                assert!(
                    displayed.ends_with(&format!("|| '{expected}' }}}}")),
                    "{id}: {displayed}"
                );
            } else if id == "rust-worker" {
                let (prefix, partition_name) = expected.split_once(": ").unwrap();
                assert!(displayed.starts_with(&format!("{prefix}: ")));
                assert!(displayed.contains(&format!("'{}'", partition_name)));
            } else {
                assert_eq!(displayed, expected, "{id}");
            }
        }
    }
}
