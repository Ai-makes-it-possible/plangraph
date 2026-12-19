use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use regex::Regex;
use serde::Deserialize;

use super::{
    inputs::contains as rust_input,
    selection::{select, KEYS},
};

/// Find the checkout used by Cargo or by a remapped nextest archive.
fn root() -> PathBuf {
    std::env::current_dir()
        .unwrap()
        .ancestors()
        .find(|directory| directory.join("rust/Cargo.toml").is_file())
        .expect("CI selector test checkout")
        .canonicalize()
        .unwrap()
}

/// Walk repository Rust sources without descending into generated targets.
fn sources(directory: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(directory).unwrap() {
        let entry = entry.unwrap();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() && entry.file_name() != "target" {
            sources(&entry.path(), files);
        } else if kind.is_file() && entry.path().extension().is_some_and(|ext| ext == "rs") {
            files.push(entry.path());
        }
    }
}

/// Resolve Rust include literals, manifest-relative paths and checkout-root joins.
fn repo_inputs(root: &Path) -> BTreeMap<String, String> {
    let include = Regex::new(r"include_(str|bytes)!\s*\(\s*$").unwrap();
    let join = Regex::new(r"\.join\(\s*$").unwrap();
    let root_read = Regex::new(r"\b(?:read|read_to_string|open)\(\s*$").unwrap();
    let manifest_ref = Regex::new(r#"env!\s*\(\s*"CARGO_MANIFEST_DIR"\s*\)"#).unwrap();
    let tokens = Regex::new(concat!(
        r#"(?s)//[^\n]*|/\*.*?\*/|"#,
        r#"b?'(?:\\(?:u\{[0-9a-fA-F_]+\}|x[0-9a-fA-F]{2}|[^\n])|[^'\\\n])'|"#,
        r#"r(#{0,16})"|"(?:\\.|[^"\\])*""#,
    ))
    .unwrap();
    let mut files = Vec::new();
    sources(&root.join("rust"), &mut files);
    files.sort();
    let mut inputs = BTreeMap::new();
    for source in files {
        let directory = source.parent().unwrap();
        let manifest = directory
            .ancestors()
            .find(|dir| dir.join("Cargo.toml").is_file())
            .unwrap();
        let text = fs::read_to_string(&source).unwrap();
        let uses_manifest = manifest_ref.is_match(&text);
        let mut pos = 0;
        while let Some(token) = tokens.captures_at(&text, pos) {
            let hit = token.get(0).unwrap();
            pos = hit.end();
            let mut value = if let Some(hashes) = token.get(1) {
                let closing = format!("\"{}", hashes.as_str());
                let Some(end) = text[pos..].find(&closing) else {
                    continue;
                };
                let value = &text[pos..pos + end];
                pos += end + closing.len();
                value
            } else if hit.as_str().starts_with('"') {
                &hit.as_str()[1..hit.as_str().len() - 1]
            } else {
                continue;
            };
            let before = &text[..hit.start()];
            // Inspect the last 40 characters rather than every prefix of the source.
            let context_start = before
                .char_indices()
                .rev()
                .nth(39)
                .map_or(0, |(offset, _)| offset);
            let context = &before[context_start..];
            if value.contains('\n') && !context.contains("include_") {
                continue;
            }
            let mut bases = Vec::new();
            if include.is_match(context) || (context.trim().is_empty() && include.is_match(before))
            {
                bases.push(directory);
            }
            // Test helpers such as read(relative) resolve named files against the checkout.
            if root_read.is_match(context) {
                bases.push(root);
            }
            if uses_manifest {
                if let Some(relative) = value.strip_prefix("{}/") {
                    value = relative;
                    bases.push(manifest);
                }
                if join.is_match(context) || (context.trim().is_empty() && join.is_match(before)) {
                    bases.push(root);
                }
            }
            if value.contains("../") {
                bases.extend([directory, manifest]);
                if uses_manifest && value.starts_with("/../") {
                    value = value.trim_start_matches('/');
                }
            }
            for base in bases {
                let Ok(path) = base.join(value).canonicalize() else {
                    continue;
                };
                let Ok(relative) = path.strip_prefix(root) else {
                    continue;
                };
                if path.is_file()
                    && !relative.starts_with("rust")
                    && !relative.components().any(|p| p.as_os_str() == ".git")
                {
                    let line = before.bytes().filter(|byte| *byte == b'\n').count() + 1;
                    inputs.insert(
                        relative.to_string_lossy().replace('\\', "/"),
                        format!("{}:{line}", source.strip_prefix(root).unwrap().display()),
                    );
                }
            }
        }
    }
    inputs
}

/// Require every out-of-tree Rust test input to be registered explicitly.
#[test]
fn ci_select_rust_repository_inputs_are_selected() {
    let inputs = repo_inputs(&root());
    for witness in [
        "docs/schemas/examples/hosts.example.json",
        "catalog/review-leg-limits.json",
        "tests/fixtures/redact_parity.json",
        "tools/check_changelog_docs.py",
        "tools/probe_admission_policy_guard.py",
        "tests/test_fleet_snapshot.py",
        "deploy/omniroute/lib/invoke-go-gate.ps1",
        "deploy/omniroute/README.md",
        "deploy/omniroute/clients/models.md",
        "docs/specs/TRAIN-SELECTION-MODEL.tree.tsv",
        "AGENTS.md",
        "skills/fleet-handoff/SKILL.md",
        ".mcp.json",
        "skills/batch-writer/references/procedures.md",
    ] {
        assert!(
            inputs.contains_key(witness),
            "input scan did not find {witness}"
        );
    }
    let missing: Vec<_> = inputs
        .iter()
        .filter(|(path, _)| !rust_input(path))
        .map(|(path, location)| format!("{location}: unlisted Rust input {path}"))
        .collect();
    assert!(missing.is_empty(), "{}", missing.join("\n"));
    assert!(inputs
        .keys()
        .all(|path| select(std::slice::from_ref(path))[2]));
}

/// Compare all paths in the pre-port tree with the Python selector's saved decisions.
#[test]
fn ci_select_selection_golden() {
    #[derive(Deserialize)]
    struct Golden {
        paths: Vec<(String, [bool; 7])>,
    }
    // Snapshot selection for every Git path before the port. Bundle it so shallow CI
    // checkouts and archived test binaries do not need the historical commit.
    let archive = include_bytes!("selection-golden.zip");
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(archive)).unwrap();
    let fixture: Golden =
        serde_json::from_reader(archive.by_name("selection.json").unwrap()).unwrap();
    assert_eq!(fixture.paths.len(), 5671);
    for (path, mut expected) in fixture.paths {
        if matches!(
            path.as_str(),
            "deploy/omniroute/clients/models.md"
                | "deploy/omniroute/README.md" // The central gateway cutover test reads this guide.
                | "docs/specs/TRAIN-SELECTION-MODEL.tree.tsv"
                | "AGENTS.md"
                | "skills/fleet-handoff/SKILL.md"
                | "skills/batch-writer/references/procedures.md"
                | "tools/affected_tests.py"
                | "tools/merge_batch_plan.py"
                | ".github/actions/fleet-helper/action.yml"
                | "README.md"
                | "catalog/ai-registry.json"
                | "catalog/ai-registry.schema.json"
                | "deploy/omniroute/clients/litellm/config.yaml"
                | "deploy/omniroute/combos.json"
                | "docs/ci-gate.md"
                | "docs/contract/keeper-contract-v1-routes.md"
                | "docs/operations/spawner-card-routing.md"
                | "docs/operations/spawner-disk-admission.md"
                | "docs/spawner-operations.md"
                | "src/plangraph/config/improve_protected_paths.json"
                | "tests/_split_ci_environment.py"
                | "tests/merge_batch_env.py"
                | "tests/test_spawner_overflow.py"
                | "tests/test_fleet_snapshot.py"
                | "tools/sync-openhands-profiles.py"
        ) {
            expected[2] = true; // Checkout-relative test inputs gain Rust coverage.
        }
        assert_eq!(select(std::slice::from_ref(&path)), expected, "{path}");
    }
}

/// Verify the scanner recognizes all supported runtime and compile-time path forms.
#[test]
fn ci_select_scans_unlisted_inputs() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let source = root.join("rust/sample/src/lib.rs");
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    fs::write(
        root.join("rust/sample/Cargo.toml"),
        "[package]\nname = 'sample'\n",
    )
    .unwrap();
    let expressions = [
        r#"include_str!("../../../docs/unlisted.json")"#,
        r##"include_bytes!(r#"../../../docs/unlisted.json"#)"##,
        r#"include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/unlisted.json"))"#,
        r#"std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/unlisted.json"))"#,
        r#"std::fs::read("../../docs/unlisted.json")"#,
        r#"std::fs::read(format!("{}/../../docs/unlisted.json", env!("CARGO_MANIFEST_DIR")))"#,
        r#"{ let _ = '"'; let _ = b'"'; read("docs/unlisted.json") }"#,
        r#"{ let _ = b'"'; include_str!("../../../docs/unlisted.json") }"#,
        r#"include_str!(concat!(env! ( "CARGO_MANIFEST_DIR" ), "/../../docs/unlisted.json"))"#,
        r#"std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap().join("docs/unlisted.json"))"#,
    ];
    for path in ["docs/unlisted.json", "setup/unlisted.json"] {
        let asset = root.join(path);
        fs::create_dir_all(asset.parent().unwrap()).unwrap();
        fs::write(&asset, "{}").unwrap();
        for expression in expressions {
            let expression = expression.replace("docs/unlisted.json", path);
            fs::write(
                &source,
                format!("#[test]\nfn input() {{ let _ = {expression}; }}\n"),
            )
            .unwrap();
            let inputs = repo_inputs(&root);
            assert!(
                inputs
                    .get(path)
                    .is_some_and(|location| location.ends_with("lib.rs:2")),
                "{expression}"
            );
            assert!(!rust_input(path), "{expression}");
        }
    }
    fs::create_dir(root.join(".git")).unwrap();
    fs::write(root.join(".git/config"), "").unwrap();
    fs::write(
        &source,
        format!(
            r##"
fn fixture() {{
    let _ = env!("CARGO_MANIFEST_DIR");
    let _ = Path::new(root).join(".git/config");
    let _ = r#"a multiline snippet
{}../docs/unlisted.json"#;
}}
"##,
            "fixture text\n".repeat(400)
        ),
    )
    .unwrap();
    assert!(repo_inputs(&root).is_empty());
}

/// Require explicit registration for deployment unit templates and Rust test assets.
#[test]
fn ci_select_registered_input_cases() {
    for suffix in crate::deploy_manifest::scan::UNIT_EXTENSIONS {
        for tail in ["", ".in"] {
            for prefix in [
                "deploy/x",
                "deploy/systemd/x",
                "deploy/a/b/x",
                "deploy/systemd/CHANGELOG",
            ] {
                let path = format!("{prefix}{suffix}{tail}");
                assert!(rust_input(&path), "{path}");
                assert!(select(&[path])[2]);
            }
        }
    }

    for (path, expected) in [
        ("docs/guide.md", &[][..]),
        ("docs/schemas-other/input.json", &[][..]),
        ("docs/schemas/hosts.schema.json", &["rust"][..]),
        ("docs/schemas/new/nested/input.json", &["rust"][..]),
        ("./docs/schemas/workspace.schema.json", &["rust"][..]),
        (r"docs\schemas\examples\hosts.example.json", &["rust"][..]),
        ("docs/placement-rules.md", &["rust"][..]),
        ("docs/rust-hooks.md", &["rust"][..]),
        (".docs-map", &["rust"][..]),
        ("docs-map.d/policy", &["rust"][..]),
        ("docs-map.d/sample.map", &["rust"][..]),
        (
            "tests/fixtures/redact_parity.json",
            &["pytest", "pytest-postgres", "rust"][..],
        ),
        (
            "tests/hooks/parity_payloads.json",
            &["pytest", "pytest-postgres", "rust"][..],
        ),
        (
            "src/plangraph/web/agents_schema.json",
            &["pytest", "pytest-postgres", "rust", "browser"][..],
        ),
        (
            "tools/check_changelog_docs.py",
            &["pytest", "pytest-postgres", "rust"][..],
        ),
        (
            "tools/new_code_allowlist.txt",
            &["pytest", "pytest-postgres", "rust"][..],
        ),
        (
            "tools/probe_admission_policy_guard.py",
            &["pytest", "pytest-postgres", "rust", "rust-worker"][..],
        ),
        (
            "src/plangraph/config/secret_paths.json",
            &["pytest", "pytest-postgres", "rust", "rust-worker"][..],
        ),
        (
            "tests/fixtures/unrelated.json",
            &["pytest", "pytest-postgres"][..],
        ),
        ("setup/placement-rules.schema.toml", &KEYS[..]),
        ("deploy/systemd/plangraph-agents-view.service", &KEYS[..]),
        ("rust-toolchain.toml", &KEYS[..]),
    ] {
        let selected: Vec<_> = KEYS
            .into_iter()
            .zip(select(&[path.into()]))
            .filter_map(|(job, enabled)| enabled.then_some(job))
            .collect();
        assert_eq!(selected, expected, "{path}");
    }

    let checkout = root();
    let docs_policy = if checkout.join("docs-map.d").is_dir() {
        "docs-map.d/policy"
    } else {
        ".docs-map"
    };
    for path in [
        docs_policy,
        "docs/rust-hooks.md",
        "tests/hooks/parity_payloads.json",
        "tests/_split_ci_environment.py",
        "tests/merge_batch_env.py",
        "tests/test_spawner_overflow.py",
        "tools/new_code_allowlist.txt",
        "rust-toolchain.toml",
        "deploy/manifest.toml",
        "deploy/systemd/disk-hygiene.env.example",
        "deploy/systemd/keeper-backup.env.example",
        "deploy/systemd/pg-disk-hygiene.service",
        "deploy/systemd/pg-keeper-backup.service",
        "deploy/systemd/pg-keeper-backup.timer",
        "deploy/systemd/pg-throughput.service",
        "deploy/systemd/pg-worktree-sweep.service",
        "deploy/systemd/plangraph-state-shadow@.service",
        "tools/merge_batch_build.py",
        "tools/pgtest.py",
        "tests/fixtures/operator_turns/valid/router/operator-turns.tsv",
        "tests/fixtures/operator_turns/relay-scope-mismatch/router/operator-turns.tsv",
    ] {
        assert!(checkout.join(path).is_file(), "missing {path}");
        assert!(rust_input(path), "{path}");
        assert!(select(&[path.into()])[2]);
    }
    assert!(rust_input("deploy/omniroute/clients/example.jsonc"));
    assert!(select(&["deploy/omniroute/clients/example.jsonc".into()])[2]);

    let payloads = checkout.join("tests/fixtures/operator_turns/valid/router/operator-turns");
    let mut found_payload = false;
    for entry in fs::read_dir(payloads).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|ext| ext == "txt") {
            found_payload = true;
            let relative = path.strip_prefix(&checkout).unwrap().to_string_lossy();
            let relative = relative.replace('\\', "/");
            assert!(rust_input(&relative), "{relative}");
            assert!(select(&[relative])[2]);
        }
    }
    assert!(found_payload, "missing operator-turn text fixture");
}
