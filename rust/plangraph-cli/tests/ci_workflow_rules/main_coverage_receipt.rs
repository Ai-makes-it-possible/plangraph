use super::{json, step_named, workflow, SUITES};

/// Exercise the exact coverage status written by the workflow against the scheduled selector.
pub(super) fn round_trip() {
    let wf = workflow();
    let step = step_named(&wf["jobs"]["ci-gate"], "Record main coverage").unwrap();
    assert_eq!(step["env"]["NEEDS_JSON"], "${{ toJSON(needs) }}");
    assert!(step["if"]
        .as_str()
        .unwrap()
        .contains("github.event_name == 'merge_group'"));
    assert!(step["if"]
        .as_str()
        .unwrap()
        .contains("always() && !cancelled()"));
    assert_eq!(
        step["env"]["RESULT"],
        "${{ job.status == 'success' && 'success' || 'failure' }}"
    );
    let script = step["run"].as_str().unwrap();
    let root = tempfile::tempdir().unwrap();
    let head = "a".repeat(40);
    let write = |file, value: serde_json::Value| {
        std::fs::write(root.path().join(file), value.to_string()).unwrap()
    };
    let cli = env!("CARGO_BIN_EXE_plangraph");
    let shim = r#"
gh() { printf '%s\n' "$@"; }
env() {
    if [ "$3" = cargo ]; then
        shift 3
        while [ "$1" != -- ]; do shift; done
        shift
        command env -u GH_TOKEN "$POLICY" "$@"
    else
        command env "$@"
    fi
}
"#;
    for (event, full, coverage, outcome) in [
        ("merge_group", false, "selected", "success"),
        ("schedule", false, "selected", "success"),
        ("schedule", true, "full", "failure"),
        ("schedule", true, "full", "success"),
    ] {
        let mut needs = json!({"select": {"result": "success", "outputs": {"full": "true"}}});
        for job in SUITES.into_iter().chain([
            "helper",
            "postgres-fixtures",
            "rust-test",
            "rust-lint",
            "rust-cross",
            "rust-worker-guard",
        ]) {
            needs[job]["result"] = json!("success");
        }
        for job in ["rust-windows", "rust-windows-core"] {
            needs[job]["result"] = json!(if full { "success" } else { "skipped" });
        }
        write(
            "runs",
            json!({"workflow_runs":[{"id":42,"run_attempt":2,"event":event,
            "display_title":"Main full coverage","head_branch":"main","head_sha":head,
            "run_started_at":chrono::Utc::now().to_rfc3339(),
            "repository":{"id":7},"head_repository":{"id":7},
            "status":"completed","conclusion":outcome,"path":".github/workflows/tests.yml"}]}),
        );
        let result = std::process::Command::new("bash")
            .args(["-ec", &format!("{shim}\n{script}")])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("POLICY", cli)
            .env(
                "CI_BASE_POLICY",
                if event == "merge_group" { cli } else { "" },
            )
            .env("NEEDS_JSON", needs.to_string())
            .env("RESULT", outcome)
            .env("GITHUB_EVENT_NAME", event)
            .env("GITHUB_REPOSITORY", "fixture/repo")
            .env("GITHUB_SHA", &head)
            .env("GITHUB_RUN_ID", "42")
            .env("GITHUB_RUN_ATTEMPT", "2")
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        if !full {
            let report = String::from_utf8_lossy(&result.stderr);
            for job in ["rust-windows", "rust-windows-core"] {
                assert!(report.contains(&format!("{job}: skipped")), "{report}");
            }
        }
        let call = String::from_utf8(result.stdout).unwrap();
        let fields = call
            .lines()
            .filter_map(|line| line.split_once('='))
            .collect::<std::collections::BTreeMap<_, _>>();
        assert_eq!(
            call.lines().nth(1),
            Some(format!("repos/fixture/repo/statuses/{head}").as_str())
        );
        assert_eq!(fields["state"], outcome);
        assert!(fields["description"].starts_with(&format!("{coverage} run 42 attempt 2 suites ")));
        write(
            "statuses",
            json!([{"context":fields["context"],"state":fields["state"],
            "creator":{"id":41898282},"description":fields["description"]}]),
        );
        let args = "ci select --event schedule --head-ref main --statuses statuses --runs runs --repo-id 7 --head";
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .current_dir(root.path())
            .env_remove("GITHUB_OUTPUT")
            .env_remove("PLANGRAPH_CI_APP_ID")
            .args(args.split_ascii_whitespace())
            .arg(&head)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            String::from_utf8(output.stdout)
                .unwrap()
                .contains("schedule-idle=true"),
            full && outcome == "success"
        );
    }
}
