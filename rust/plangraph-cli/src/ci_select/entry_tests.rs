use super::*;
use crate::test_python;
use saphyr::{LoadableYamlNode, Yaml};

/// Match the browser workflow and use the live Postgres inventory for both command forms.
#[test]
fn ci_select_entry_class_commands_match_the_selected_suite() {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let temp = tempfile::tempdir().unwrap();
    let checkout = Checkout {
        root: temp.path().to_path_buf(),
        tools: repository.clone(),
        python: test_python::command()
            .get_program()
            .to_str()
            .unwrap()
            .into(),
    };
    std::fs::create_dir_all(checkout.root.join("tests/contract")).unwrap();
    std::fs::write(checkout.root.join("tests/contract/test_fixture.py"), "").unwrap();
    let git = |args: &[&str]| {
        let output = pg_worker_core::git_test_support::command(&checkout.root)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
    };
    git(&["init", "-q"]);
    std::fs::write(
        checkout.root.join("tests/test_database.py"),
        "from plangraph.keeper import store\n",
    )
    .unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "fixture"]);

    let mut plan = Plan {
        paths: vec![],
        suites: Default::default(),
        python_tests: vec![],
        rust_packages: vec![],
        rust_tests: vec![],
        fallback: false,
        windows: false,
    };
    let browser = commands(&plan, "browser", &checkout, "HEAD^", "HEAD").unwrap();
    let workflow = std::fs::read_to_string(repository.join(".github/workflows/tests.yml")).unwrap();
    let docs = Yaml::load_from_str(&workflow).unwrap();
    let steps = docs[0]
        .as_mapping_get("jobs")
        .and_then(|jobs| jobs.as_mapping_get("browser"))
        .and_then(|job| job.as_mapping_get("steps"))
        .and_then(Yaml::as_sequence)
        .unwrap();
    let run = steps
        .iter()
        .find(|step| step.as_mapping_get("name").and_then(Yaml::as_str) == Some("browser tests"))
        .unwrap();
    let command = run
        .as_mapping_get("with")
        .and_then(|with| with.as_mapping_get("command"))
        .and_then(Yaml::as_str)
        .unwrap();
    assert_eq!(
        command.lines().next().unwrap(),
        format!("python {}", browser[0][1..].join(" "))
    );
    assert_eq!(browser[0][0], checkout.python);

    let root = checkout.root.to_str().unwrap();
    let tool = checkout.tools.join("tools/affected_tests.py");
    let python = checkout.python.as_str();
    let postgres =
        |plan: &Plan| commands(plan, "pytest-postgres", &checkout, "HEAD^", "HEAD").unwrap();
    assert_eq!(
        postgres(&plan),
        [[
            "env",
            "PG_KEEPER_BACKEND=postgres",
            python,
            tool.to_str().unwrap(),
            "--base",
            "HEAD^",
            "--head",
            "HEAD",
            "--root",
            root,
            "--within",
            "tests/contract",
            "tests/test_database.py",
            "--run"
        ]]
    );
    plan.fallback = true;
    assert_eq!(
        postgres(&plan),
        [[
            "env",
            "PG_KEEPER_BACKEND=postgres",
            python,
            "-m",
            "pytest",
            "-q",
            "tests/contract",
            "tests/test_database.py"
        ]]
    );
}
