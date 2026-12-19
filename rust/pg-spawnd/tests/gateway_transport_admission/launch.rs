use super::{next, runs, Args, Status};
use pg_worker_core::{executable_test_support::write_executable, run::record::new_run_id};
use serde_json::json;
use std::{fs, path::Path, process::Command};

/// A retry revalidates saved targets and books only a permitted successor.
#[test]
fn retry_skips_rebound_candidate_and_keeps_attempt_lineage() {
    const STATE: &str = "PG_FIXTURE_RETRY_CATALOG";
    let Some(dir) = std::env::var_os(STATE) else {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let route = dir.join("adapter");
        let render = dir.join("renderer");
        write_executable(
            &route,
            "#!/bin/sh\ncat \"$PG_FIXTURE_RETRY_CATALOG/route.json\"\n",
        );
        write_executable(&render, "#!/bin/sh\ncat > \"$PG_FIXTURE_RETRY_CATALOG/rendered\"\ncat \"$PG_FIXTURE_RETRY_CATALOG/launch.json\"\n");
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                std::thread::current().name().unwrap(),
                "--nocapture",
            ])
            .env(STATE, dir)
            .env("PG_SPAWND_ADAPTER", &route)
            .env("PG_SPAWND_LAUNCH_CMD", &render)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        return;
    };
    let state = Path::new(&dir);
    let previous = json!({"id":"previous","harness":"opencode","model":"opencode-go/previous"});
    let saved = json!({"id":"preferred","harness":"opencode","model":"opencode-go/saved"});
    let changed = json!({"id":"preferred","harness":"opencode","model":"opencode-go/changed"});
    let alternate = json!({"id":"alternate","harness":"opencode","model":"openrouter/model"});
    fs::write(
        state.join("route.json"),
        json!({
            "first_leg":changed,"legs":[changed,alternate]
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        state.join("launch.json"),
        json!({
            "argv":["/bin/sh","-c","exit 0"],"cwd":state,"env":{},
            "stdin":"fixture","prompt":"fixture"
        })
        .to_string(),
    )
    .unwrap();
    let id = new_run_id();
    let mut record = runs::create(
        state,
        &id,
        "fixture",
        json!({
            "role":"review","cwd":state,
            "plan":{"first_leg":previous,"legs":[previous,saved,alternate]},
            "attempts":[{"leg":previous,"status":"failed","skip_reason":"quota"}]
        }),
        Status::Failed,
    )
    .ok()
    .unwrap();
    let args: Args = json!({
        "card":{"estimate_tokens":1000}, "role":"review",
        "writer_families":["gpt"],"prompt":"fixture"
    })
    .as_object()
    .unwrap()
    .clone();
    let successor = next(&mut record, args, &previous, 1, None, &mut None)
        .unwrap_or_else(|| panic!("no retry successor: {:?}", record.get("attempts")));
    assert_eq!(successor.run_id, id);
    let attempts = record.get("attempts").unwrap();
    assert_eq!(attempts[0]["leg"], previous);
    assert_eq!(attempts[1]["leg"], saved);
    assert_eq!(attempts[1]["status"], "skipped");
    assert!(attempts[1]["skip_reason"]
        .as_str()
        .unwrap()
        .starts_with("conflicting_binding:"));
    assert_eq!(attempts[2]["leg"], alternate);
    assert_eq!(attempts[2]["status"], "running");
    let rendered: serde_json::Value =
        serde_json::from_slice(&fs::read(state.join("rendered")).unwrap()).unwrap();
    assert_eq!(rendered["leg"], alternate);
}
