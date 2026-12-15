//! Drive the workflow's selector and gate using a fixture for the GitHub API.
use std::process::Command;

/// Reuse links identify a successful attempt, while a cache miss selects every suite.
#[test]
fn exact_tree_reuse_or_full_ci() {
    let workflow = super::workflow();
    let select = &workflow["jobs"]["select"];
    let step = |id| {
        super::steps(select)
            .into_iter()
            .find(|step| step["id"] == id)
            .unwrap_or_else(|| panic!("missing selector step {id}"))
    };
    let lookup = step("tree-proof")["run"].as_str().unwrap();
    let selector = step("sel")["run"].as_str().unwrap();
    let gate = &workflow["jobs"]["ci-gate"];
    let gate_step = super::steps(gate)
        .into_iter()
        .find(|step| step["name"] == "Gate")
        .unwrap()["run"]
        .as_str()
        .unwrap();
    let fixture = tempfile::tempdir().unwrap();
    let output = fixture.path().join("output");
    let summary = fixture.path().join("summary");
    let tree = "a".repeat(40);
    let other_tree = "b".repeat(40);
    let api = r#"
        git() {
          case "$2" in
            "$GITHUB_SHA^{tree}") echo "$FIXTURE_TREE" ;;
            "$GITHUB_SHA:.github/workflows/tests.yml") echo target-workflow ;;
            "$SOURCE_HEAD:.github/workflows/tests.yml")
              if [[ "$FIXTURE_STATE" == wrong-workflow ]]; then
                echo different-workflow
              else
                echo target-workflow
              fi ;;
            *) return 1 ;;
          esac
        }
        timeout() { shift; "$@"; }
        gh() {
          case "$*" in
            'api -X GET repos/fixture/repo/actions/artifacts '*)
              if [[ "$FIXTURE_STATE" == unavailable ]]; then return 1; fi
              if [[ "$*" == *"name=ci-full-tree-$MATCH_TREE"* ]]; then printf '18\n17\n'; fi ;;
            'api repos/fixture/repo/actions/runs/17 '*)
              if [[ "$FIXTURE_STATE" != red ]]; then printf '2\t%s\n' "$SOURCE_HEAD"; fi ;;
            'api repos/fixture/repo/actions/runs/17/attempts/2/jobs?per_page=100 '*)
              if [[ "$FIXTURE_STATE" != no-current-proof && "$*" == *"Publish full CI tree $MATCH_TREE"* ]]; then
                echo true
              fi ;;
            *) return 1 ;;
          esac
        }
    "#;
    for (event, tested_tree, state, reuse) in [
        ("merge_group", &tree, "green", true),
        ("push", &tree, "green", true),
        ("merge_group", &other_tree, "green", false),
        ("push", &other_tree, "green", false),
        ("push", &tree, "red", false),
        ("push", &tree, "no-current-proof", false),
        ("push", &tree, "wrong-workflow", false),
        ("merge_group", &tree, "unavailable", false),
    ] {
        let selection = selector.replace("${{ github.event_name }}", event);
        let script = format!(
            "{api}\n({lookup}\n)\nTREE_REUSE=$(sed -n 's/^run=//p' \"$GITHUB_OUTPUT\")\n({selection}\n)\n\
             if [[ -n $TREE_REUSE ]]; then TREE_RUN=$TREE_REUSE SELECT_RESULT=success; {gate_step}\nfi"
        );
        std::fs::write(&output, "").unwrap();
        let result = Command::new("bash")
            .args(["-euo", "pipefail", "-c", &script])
            .current_dir(super::root())
            .env("FIXTURE_TREE", tested_tree)
            .env("MATCH_TREE", &tree)
            .env("SOURCE_HEAD", "c".repeat(40))
            .env("FIXTURE_STATE", state)
            .env("GITHUB_OUTPUT", &output)
            .env("GITHUB_STEP_SUMMARY", &summary)
            .env("GITHUB_SERVER_URL", "https://example.invalid")
            .env("GITHUB_REPOSITORY", "fixture/repo")
            .env("GITHUB_REPOSITORY_ID", "1")
            .env("GITHUB_RUN_ID", "18")
            .env("GITHUB_SHA", format!("candidate-{event}"))
            .env("BASE_SHA", "base")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let selected = std::fs::read_to_string(&output).unwrap();
        assert_eq!(
            selected.lines().any(|line| line == "run=17/attempts/2"),
            reuse
        );
        if reuse {
            let link = std::fs::read_to_string(&summary).unwrap();
            assert!(link.contains("/fixture/repo/actions/runs/17/attempts/2"));
            std::fs::remove_file(&summary).unwrap();
        } else {
            assert!(!summary.exists());
        }
        for suite in [
            "full",
            "pytest",
            "pytest-postgres",
            "rust",
            "rust-worker",
            "rust-spike",
            "browser",
        ] {
            assert!(
                selected
                    .lines()
                    .any(|line| line == format!("{suite}={}", !reuse)),
                "{suite}: {selected}"
            );
        }
    }
}

/// Measure the checkout only for an eligible full run and require its event commit.
#[test]
fn only_eligible_checkouts_record_a_tested_tree() {
    let workflow = super::workflow();
    let gate = &workflow["jobs"]["ci-gate"];
    let record_step = super::steps(gate)
        .into_iter()
        .find(|step| step["id"] == "tested-tree")
        .unwrap();
    let record = record_step["run"].as_str().unwrap();
    let script = format!(
        "git() {{ if [[ $2 == HEAD ]]; then echo checkout; else echo example-tree; fi; }}\n{record}"
    );
    for (eligible, event_head, expected_exit, expected_tree) in [
        ("false", "checkout", true, false),
        ("true", "wrong-commit", false, false),
        ("true", "checkout", true, true),
    ] {
        let fixture = tempfile::tempdir().unwrap();
        let output = fixture.path().join("output");
        let result = Command::new("bash")
            .args(["-euo", "pipefail", "-c", &script])
            .env("PUBLISH_ELIGIBLE", eligible)
            .env("GITHUB_SHA", event_head)
            .env("RUNNER_TEMP", fixture.path())
            .env("GITHUB_OUTPUT", &output)
            .output()
            .unwrap();
        assert_eq!(result.status.success(), expected_exit);
        assert_eq!(output.exists(), expected_tree);
        if expected_tree {
            assert_eq!(
                std::fs::read_to_string(&output).unwrap(),
                "tree=example-tree\n"
            );
        }
    }
}
