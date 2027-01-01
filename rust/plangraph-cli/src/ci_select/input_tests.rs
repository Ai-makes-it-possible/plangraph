use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use pg_worker_core::git::git_bytes;
use regex::Regex;

#[path = "input_inventory.rs"]
mod inventory;
use inventory::repo_inputs;

use super::{
    inputs::{contains as rust_input, database_page},
    selection::{paths, pr_suites, select, KEYS},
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

/// A change to the batch graph or its integration target must run the PostgreSQL fixtures on a PR.
#[test]
fn ci_select_pull_requests_run_postgres_for_keeper_batch_inputs() {
    let checkout = root();
    let mut inputs = vec![
        "rust/plangraph-cli/src/keeper_policy/refresh_preview.rs".to_owned(),
        "rust/plangraph-cli/src/keeper_policy/refresh_preview/python/batch_graph.rs".to_owned(),
        "rust/plangraph-cli/src/keeper_policy/refresh_preview/python/daemon.rs".to_owned(),
        "rust/plangraph-cli/src/keeper_policy/refresh_preview/python/deployment.rs".to_owned(),
        "rust/plangraph-cli/src/keeper_policy/refresh_preview/python/spawner_claims.rs".to_owned(),
        "rust/plangraph-cli/src/keeper_policy/refresh_preview/python/claim_activity.rs".to_owned(),
        "rust/plangraph-cli/src/keeper_policy/refresh_preview/python/claim_activity/bindings.rs"
            .to_owned(),
        "rust/pg-spawnd/src/batch_launch_claim.rs".to_owned(),
        "rust/pg-spawnd/src/batch_launch_claim_postgres_tests.rs".to_owned(),
        "rust/pg-spawnd/src/batch_claim_watch.rs".to_owned(),
        "rust/pg-spawnd/src/batch_claim_services.rs".to_owned(),
        "rust/pg-spawnd/src/lane_keeper.rs".to_owned(),
        "rust/pg-spawnd/src/native_batch_services.rs".to_owned(),
        "rust/plangraph-cli/src/keeper_policy/refresh_preview/python/keeper_rules/claim_activity_tests.rs".to_owned(),
        "rust/plangraph-cli/src/keeper_policy/refresh_preview/python/keeper_rules/claim_activity_tests/spawner_claims.rs".to_owned(),
        "rust/plangraph-cli/src/keeper_policy/refresh_preview/python/keeper_rules/claim_activity_tests/spawner_claims_dispatch.rs".to_owned(),
        "rust/plangraph-cli/src/keeper_policy/refresh_preview/python/keeper_rules/claim_activity_tests/spawner_claims_regressions.rs".to_owned(),
        "rust/plangraph-cli/src/site/keeper_as.rs".to_owned(),
        "rust/plangraph-cli/tests/keeper_storage_schema.rs".to_owned(),
        "rust/worker-core/src/run/chain_record.rs".to_owned(),
    ];
    for dir in [
        "rust/plangraph-cli/src/keeper_policy/refresh_preview/python/batch_graph/",
        "rust/plangraph-cli/src/keeper_policy/refresh_preview/python/spawner_claims/",
        "rust/plangraph-cli/tests/keeper_batch_graph/",
        "rust/plangraph-cli/tests/keeper_storage_schema/",
    ] {
        let tracked = paths(&git_bytes(&checkout, &["ls-files", "-z", "--", dir]).unwrap());
        assert!(!tracked.is_empty(), "no tracked inputs under {dir}");
        inputs.extend(tracked);
    }

    let postgres = KEYS
        .iter()
        .position(|key| *key == "pytest-postgres")
        .unwrap();
    let unrelated = [
        "rust/plangraph-cli/src/keeper_policy/refresh_preview/python/batch.rs",
        "rust/worker-core/src/gate_path_tables.rs",
    ];
    let cases = inputs
        .into_iter()
        .map(|path| (path, true))
        .chain(unrelated.map(|path| (path.to_owned(), false)));
    for (path, expected) in cases {
        let mut changed = vec![path];
        let selected = select(&changed);
        assert!(!selected[7], "{changed:?}");
        assert_eq!(
            pr_suites(Some(&changed), selected)[postgres],
            expected,
            "{changed:?}"
        );

        changed.push("unknown.file".to_owned());
        let selected = select(&changed);
        assert_eq!(selected, [true; 8], "{changed:?}");
        let narrowed = pr_suites(Some(&changed), selected);
        assert!(!narrowed[7], "{changed:?}");
        assert_eq!(narrowed[postgres], expected, "{changed:?}");
    }
}

/// Require every out-of-tree Rust test input to be registered explicitly.
#[test]
fn ci_select_rust_repository_inputs_are_selected() {
    let inputs = repo_inputs(&root());
    for witness in [
        "docs/schemas/examples/hosts.example.json",
        "tests/fixtures/redact_parity.json",
        "tools/check_changelog_docs.py",
        "tools/probe_admission_policy_guard.py",
        "tests/test_fleet_snapshot.py",
        "deploy/watchdog/watchdog.xml",
        "deploy/bootstrap.ps1",
        "deploy/bootstrap.sh",
        "deploy/omniroute/README.md",
        "docs/specs/TRAIN-SELECTION-MODEL.tree.tsv",
        "changelog.d/FLEET-WINDOW-CATALOG.md",
        "changelog.d/PLACEMENT-RULES-AUDIT.md",
        "changelog.d/SPAWNER-RL12-B1.md",
        "deploy/omniroute/lib/invoke-go-gate.ps1",
        "deploy/omniroute/clients/models.md",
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

/// Verify the scanner recognizes file reads, includes, and selected test names.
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
    let selector = "tests/test_unlisted.py";
    fs::create_dir(root.join("tests")).unwrap();
    fs::write(root.join(selector), "").unwrap();
    let rust = format!("fn selected(test: &str) -> bool {{ test == {selector:?} }}");
    fs::write(&source, rust).unwrap();
    assert!(repo_inputs(&root).contains_key(selector));
    assert!(!rust_input(selector));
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
            &["pytest", "pytest-postgres", "rust", "browser", "ui"][..],
        ),
        (
            "tools/check_changelog_docs.py",
            &["pytest", "pytest-postgres", "rust"][..],
        ),
        (
            "tools/new_code_allowlist.txt",
            &["pytest", "pytest-postgres", "rust", "ui"][..],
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
        "deploy/systemd/hand-writer-reaper.env.example",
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

/// A queue run selects the database suite for a page only through the registry, so every page that a
/// test of that suite names in a string literal is registered. The general shards find their readers by
/// name when they run.
#[test]
fn ci_select_pages_that_database_tests_read_are_registered() {
    let checkout = root();
    let workflow = fs::read_to_string(checkout.join(".github/workflows/tests.yml")).unwrap();
    // The partition is the workflow's own: its listed files, its keeper names and its content pattern.
    let between = |start: &str, end: &str| {
        let rest = workflow.split_once(start).unwrap().1;
        rest.split_once(end).unwrap().0.to_owned()
    };
    let listed = between("explicit_pg=(", ")");
    let content = Regex::new(&between("grep -lE \"", "\" tests/test_*.py")).unwrap();
    let tracked = paths(&git_bytes(&checkout, &["ls-files", "-z"]).unwrap());
    let pages = tracked
        .iter()
        .filter(|path| path.ends_with(".md") || path.starts_with("docs/"))
        .collect::<Vec<_>>();
    // One literal, or several joined by `/`.
    let chain = Regex::new(r#"["'][\w.\-/]+["'](?:\s*/\s*["'][\w.\-/]+["'])*"#).unwrap();
    let literal = Regex::new(r#"["']([\w.\-/]+)["']"#).unwrap();
    let mut read = BTreeSet::new();
    for file in tracked.iter().filter(|file| file.ends_with(".py")) {
        let contract = file.starts_with("tests/contract/");
        let top = file
            .strip_prefix("tests/")
            .is_some_and(|name| name.starts_with("test_") && !name.contains('/'));
        if !contract && !top {
            continue;
        }
        let text = fs::read_to_string(checkout.join(file)).unwrap();
        if !contract
            && !file.starts_with("tests/test_keeper_")
            && !listed.split_whitespace().any(|name| name == file)
            && !content.is_match(&text)
        {
            continue;
        }
        for found in chain.find_iter(&text) {
            let joined = literal
                .captures_iter(found.as_str())
                .map(|part| part[1].to_owned())
                .collect::<Vec<_>>()
                .join("/");
            // A bare name after a folder variable names its page when only one docs or fixture page has it.
            let named = pages
                .iter()
                .filter(|page| {
                    (page.starts_with("docs/") || page.starts_with("tests/fixtures/"))
                        && page.rsplit('/').next() == Some(joined.as_str())
                })
                .collect::<Vec<_>>();
            let exact = pages.iter().find(|page| ***page == joined);
            if let Some(page) = exact.or(match named[..] {
                [only] => Some(only),
                _ => None,
            }) {
                read.insert((page.to_string(), file.clone()));
            }
        }
    }
    for witness in [
        "docs/contract/keeper-contract-v1.md",
        "tests/fixtures/md_sync/sample_answers.md",
    ] {
        assert!(read.iter().any(|(page, _)| page == witness), "{witness}");
    }
    let missing = read
        .iter()
        .filter(|(page, _)| !rust_input(page) && !database_page(page))
        .collect::<Vec<_>>();
    assert!(
        missing.is_empty(),
        "add a `postgres` line to rust-inputs.txt: {missing:?}"
    );
}
