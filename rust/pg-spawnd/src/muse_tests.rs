use super::*;

#[test]
fn muse_routes_ahead_of_both_opencode_paths_only_when_available() {
    let request =
        json!({"role":"review","card":{"estimate_tokens":1000},"writer_families":["gpt"]});
    let plan = json!({
        "legs":[{"id":"stronger","family":"google"},{"id":"opencode-go-muse-ember","family":"muse"},{"id":"opencode-meta-muse-ember","family":"muse"}],
        "review_seats":[{"id":"opencode-go-muse-ember","family":"muse"}],
        "seat_coverage":[{"leg":"opencode-go-muse-ember","covers":["gpt"]}]
    });
    let mut available = plan.clone();
    extend_route(&mut available, request.as_object().unwrap(), true);
    let ids: Vec<_> = available["legs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|leg| leg["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        [
            "stronger",
            "muse-ember-1.1",
            "opencode-go-muse-ember",
            "opencode-meta-muse-ember"
        ]
    );
    assert_eq!(available["review_seats"][0]["family"], "meta");
    assert_eq!(available["seat_coverage"][0]["leg"], "muse-ember-1.1");
    let mut missing = plan.clone();
    extend_route(&mut missing, request.as_object().unwrap(), false);
    assert_eq!(missing["legs"], plan["legs"]);
    assert_eq!(
        missing["skipped"],
        json!([{"leg":"muse-ember-1.1","reason":"client_missing"}])
    );
    for alias in ["meta", "muse"] {
        let request =
            json!({"role":"review","card":{"estimate_tokens":1000},"writer_families":[alias]});
        let mut excluded = plan.clone();
        extend_route(&mut excluded, request.as_object().unwrap(), true);
        assert_eq!(excluded["legs"], plan["legs"]);
    }
}

#[cfg(unix)]
#[test]
fn muse_spawn_renders_private_prompt_and_reads_a_fake_cli() {
    let temp = tempfile::tempdir().unwrap();
    let checkout = temp.path().join("checkout");
    std::fs::create_dir(&checkout).unwrap();
    let executable = temp.path().join("muse");
    pg_worker_core::executable_test_support::write_executable(
        &executable,
        r#"#!/bin/sh
test "$1 $2 $3 $4 $5 $6" = 'exec --model muse-ember-1.1 --reasoning-effort max --prompt-file' || exit 2
case "$TMPDIR/" in "$PWD/"*) exit 3;; esac
test "$(cat "$7")" = 'Read only.' || exit 4
printf '%s\n' '{"payload_type":"run.terminal.completed","payload":{"terminal":"completed","text":"VERDICT: ACCEPT"}}'
"#,
    );
    let run_id = pg_worker_core::run::record::new_run_id();
    let request =
        json!({"role":"review","cwd":checkout,"prompt":"Read only.","leg":leg(),"run_id":run_id});
    let mut launch = launch(temp.path(), &request, executable)
        .map_err(|error| error.into_error_data().message)
        .unwrap();
    let mut record = json!({});
    crate::runs::store_prompt(
        temp.path(),
        &run_id,
        &mut launch,
        &mut record,
        false,
        &Default::default(),
    )
    .map_err(|error| error.into_error_data().message)
    .unwrap();
    assert!(launch.stdin.is_none());
    let output = Command::new(&launch.argv[0])
        .args(&launch.argv[1..])
        .envs(&launch.env)
        .current_dir(&launch.cwd)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        pg_worker_core::review_split::parse_verdict_text(
            &pg_worker_core::muse::answer(&String::from_utf8(output.stdout).unwrap()).unwrap()
        ),
        Some(pg_worker_core::review_split::SeatVerdict::Pass)
    );
}
