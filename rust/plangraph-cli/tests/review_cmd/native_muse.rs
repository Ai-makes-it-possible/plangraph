use super::*;
use serde_json::json;

/// Exercise the native transport and the legacy route when its supervisor is absent.
#[test]
fn review_uses_muse_seats_or_falls_back_when_the_supervisor_is_unavailable() {
    let (tmp, work, _, base) = init_repo_with_origin();
    fs::write(work.join("caller.rs"), "pub fn caller() {}\n").unwrap();
    git(&work, &["add", "caller.rs"]);
    git(&work, &["commit", "-m", "feature\n\nWriter: gpt run-1"]);
    let head = git(&work, &["rev-parse", "HEAD"]);
    let bin = tmp.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let write = pg_worker_core::executable_test_support::write_executable;
    write(bin.join("muse"), "#!/bin/sh\nexit 1\n");
    write(
        bin.join("pg-spawnd"),
        r#"#!/bin/sh
printf 'supervisor:%s\n' "$1" >> "$MUSE_FIXTURE_LOG"
cat >/dev/null
case "$1" in
  review-route) printf '%s\n' "$MUSE_FIXTURE_ROUTE";;
  review-parts) printf '%s\n' "$MUSE_FIXTURE_SEATS";;
  *) exit 2;;
esac
"#,
    );
    let python = bin.join("fixture-python");
    write(
        python.clone(),
        r#"#!/bin/sh
if [ "$1" = -m ] && [ "$2" = plangraph.spawner.cli ]; then
    case " $* " in
      *' route '*) printf 'legacy:route\n' >> "$MUSE_FIXTURE_LOG"; printf '%s\n' "$MUSE_FIXTURE_LEGACY_ROUTE";;
      *' spawn '*) printf 'legacy:spawn\n' >> "$MUSE_FIXTURE_LOG"; printf '%s\n' "$MUSE_FIXTURE_LEGACY_SEATS";;
      *) exit 2;;
    esac
else
    exec "$MUSE_FIXTURE_PYTHON" "$@"
fi
"#,
    );
    let make_route = |leg: &Value, second: &Value| json!({"first_leg":leg,"legs":[leg,second],"review_seats":[leg,second]});
    let make_seats = |first: &Value, second: &Value| {
        json!({"seats":[
            {"run_id":"run-first","status":"dry_run","chosen_leg":first},
            {"run_id":"run-second","status":"dry_run","chosen_leg":second}
        ]})
    };
    let muse = json!({"id":"muse-ember-1.1","harness":"muse","family":"meta","tool_mode":"tools"});
    let opencode =
        json!({"id":"opencode-muse","harness":"opencode","family":"muse","tool_mode":"tools"});
    let second = json!({"id":"subq","harness":"opencode","family":"subq","tool_mode":"tools"});
    let path = std::env::var_os("PATH").unwrap_or_default();
    let path =
        std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&path))).unwrap();
    for (route, expected) in [
        (
            make_route(&muse, &second),
            "supervisor:review-route\nsupervisor:review-parts\n",
        ),
        (
            json!({"supervisor_unavailable":true}),
            "supervisor:review-route\nlegacy:route\nlegacy:spawn\n",
        ),
    ] {
        let log = tmp.path().join("transport.log");
        fs::write(&log, "").unwrap();
        let result = Command::new(plangraph_bin())
            .args([
                "review",
                "--repo",
                work.to_str().unwrap(),
                "--base",
                &base,
                "--head",
                &head,
                "--dry-run",
                "--seats",
                "--no-fetch",
            ])
            .env_remove("PLANGRAPH_SPAWNER_CMD")
            .env("PATH", &path)
            .env("PG_SPAWND_PYTHON", &python)
            .env("MUSE_FIXTURE_PYTHON", test_python::command().get_program())
            .env("MUSE_FIXTURE_LOG", &log)
            .env("MUSE_FIXTURE_ROUTE", route.to_string())
            .env("MUSE_FIXTURE_SEATS", make_seats(&muse, &second).to_string())
            .env(
                "MUSE_FIXTURE_LEGACY_ROUTE",
                make_route(&opencode, &second).to_string(),
            )
            .env(
                "MUSE_FIXTURE_LEGACY_SEATS",
                make_seats(&opencode, &second).to_string(),
            )
            .env("PYTHONPATH", repo_root().join("src"))
            .env("XDG_STATE_HOME", tmp.path().join("site-state"))
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(fs::read_to_string(&log).unwrap(), expected);
    }
}
