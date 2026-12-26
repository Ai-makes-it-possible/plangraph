#![cfg(unix)]

use pg_worker_core::executable_test_support::write_executable;
use serde_json::json;
use std::{fs, process::Command};

/// The scheduled command preserves its critical-path call and dispatches each idle episode once.
#[test]
fn scheduled_claim_watchdog_delivers_one_message_per_recipient() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let keeper = root.join("keeper.json");
    let reply = root.join("reply.json");
    let next = root.join("next.json");
    let pending = root.join("pending.json");
    let deliveries = root.join("deliveries");
    let site = root.join("site.toml");
    let python = root.join("critical");
    fs::write(&site, "[paths]\nfleet_msg = '~/fleet-msg'\n").unwrap();
    fs::write(root.join("fixture.token"), "fixture").unwrap();
    write_executable(&python, "#!/bin/sh\n[ \"$1:$2:$3\" = '-m:plangraph.keeper.crit_path_stall:--config' ] || exit 2\nprintf '%s\\n' 'critical-path-stall fixture'\n");
    write_executable(
        root.join("curl"),
        r#"#!/bin/sh
case "$*" in */v1/claim_watchdog*) ;; *) exit 2;; esac
case "$*" in *'"delivery":'*) [ "$4" -le 20 ] || exit 2;; esac
case "$*" in
    *'"pending_after":0'*) reply=$(cat "$FIXTURE_PENDING" 2>/dev/null) || reply='{"pending":[]}';;
    *'"pending_after":'*) reply='{"pending":[]}';;
    *'"accepted":1'*) rm -f "$FIXTURE_PENDING"; reply='{"accepted":1}';;
    *'"after":"demo:LAMPS"'*) reply=$(cat "$FIXTURE_NEXT");;
    *) reply=$(cat "$FIXTURE_REPLY");;
esac
printf '%s\n200\napplication/json\n%s' "$reply" "${#reply}"
"#,
    );
    write_executable(root.join("fleet-msg"), "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$FIXTURE_DELIVERIES\"\nprintf '%s\\n' 'sent aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa seq=1'\n");
    let set_reply = |last_work, alert, action| {
        let notice = json!({
            "key":"demo:LAMPS","epoch":2,"holder":"fixture-writer","idle_hours":3.0,
            "last_work":last_work,"action":action,"alert":alert
        });
        fs::write(&reply, json!({"idle_claims":[notice]}).to_string()).unwrap();
        if action == "released" {
            fs::write(
                &pending,
                json!({"pending":[{"id":1,"notice":notice}]}).to_string(),
            )
            .unwrap();
        }
    };
    let run = |successful| {
        let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args(["keeper-policy", "claim-watchdog", "--config"])
            .arg(&keeper)
            .env_clear()
            .env("HOME", root)
            .env(
                "PATH",
                std::env::join_paths([root, std::path::Path::new("/usr/bin")]).unwrap(),
            )
            .env("PG_URL", "http://keeper.invalid")
            .env("PG_TOKEN_FILE", root.join("fixture.token"))
            .env("PG_KEEPER_PYTHON", &python)
            .env("PLANGRAPH_SITE_CONFIG", &site)
            .env("FIXTURE_REPLY", &reply)
            .env("FIXTURE_NEXT", &next)
            .env("FIXTURE_PENDING", &pending)
            .env("FIXTURE_DELIVERIES", &deliveries)
            .output()
            .unwrap();
        assert_eq!(output.status.success(), successful, "{output:?}");
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(text.contains("critical-path-stall fixture"), "{text}");
        assert!(text.contains("\"idle_hours\":3.0"), "{text}");
        text
    };

    set_reply(1_800_000_000, false, "idle");
    run(true);
    assert!(!deliveries.exists());
    set_reply(1_800_000_000, true, "idle");
    run(true);
    let saved = keeper.with_file_name("claim-watchdog.json");
    let mut previous: Vec<Vec<serde_json::Value>> =
        serde_json::from_slice(&fs::read(&saved).unwrap()).unwrap();
    for row in &mut previous {
        row.truncate(4);
    }
    fs::write(&saved, serde_json::to_string(&previous).unwrap()).unwrap();
    run(true);
    let first = fs::read_to_string(&deliveries).unwrap();
    assert_eq!(first.lines().count(), 2);
    assert!(first.contains("-- routing demo:LAMPS"));
    assert!(first.contains("-- fixture-writer demo:LAMPS"));
    set_reply(1_800_000_000, true, "released");
    run(true);
    assert!(
        !pending.exists(),
        "Keeper did not receive the acknowledgement"
    );
    run(true);
    let release = fs::read_to_string(&deliveries).unwrap();
    assert_eq!(release.lines().count(), 4);
    assert!(release
        .lines()
        .skip(2)
        .all(|line| line.contains("was released")));
    assert_ne!(
        first.lines().next().unwrap().split_whitespace().nth(2),
        release.lines().nth(2).unwrap().split_whitespace().nth(2)
    );
    set_reply(1_800_020_000, true, "idle");
    run(true);
    let after = fs::read_to_string(&deliveries).unwrap();
    assert_eq!(after.lines().count(), 6);
    set_reply(1_800_020_000, false, "work_unreadable");
    let mut page: serde_json::Value = serde_json::from_slice(&fs::read(&reply).unwrap()).unwrap();
    page["next_after"] = json!("demo:LAMPS");
    fs::write(&reply, page.to_string()).unwrap();
    fs::write(
        &next,
        json!({"idle_claims": [
            {"key":"demo:NEXT","alert":false,"action":"check_failed"}
        ]})
        .to_string(),
    )
    .unwrap();
    assert!(run(false).contains("\"key\":\"demo:NEXT\""));
}

/// An old notice that uses the remaining budget leaves the next notice first on the next pass.
#[test]
fn scheduled_claim_watchdog_resumes_after_a_budget_limited_notice() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let site = root.join("site.toml");
    fs::write(&site, "[paths]\nfleet_msg = '~/fleet-msg'\n").unwrap();
    fs::write(root.join("fixture.token"), "fixture").unwrap();
    // The first empty poll spends enough time to leave less than one send timeout.
    write_executable(
        root.join("curl"),
        r#"#!/bin/sh
dir=${0%/*}
case "$*" in
    *'"pending_after":0'*)
        if [ ! -e "$dir/polled" ]; then
            : > "$dir/polled"
            sleep 14
            reply='{"pending":[]}'
        else
            reply=$(cat "$dir/pending.json")
        fi;;
    *'"pending_after":1'*)
        reply=$(cat "$dir/newer.json");;
    *'"pending_after":'*)
        reply='{"pending":[]}';;
    *'"accepted":2'*)
        rm -f "$dir/newer.json"
        printf '%s' '{"pending":[]}' > "$dir/newer.json"
        reply='{"accepted":2}';;
    *)
        reply='{"idle_claims":[{"key":"demo:NEW","action":"released","alert":true}]}';;
esac
printf '%s\n200\napplication/json\n%s' "$reply" "${#reply}"
"#,
    );
    write_executable(
        root.join("fleet-msg"),
        r#"#!/bin/sh
dir=${0%/*}
printf '%s\n' "$6" >> "$dir/attempts"
case "$6" in demo:OLD*) sleep 30;; esac
printf '%s\n' 'queued'
"#,
    );
    let notice = |id, key| {
        json!({"id":id, "notice":{
            "key":key,"action":"released","alert":true,"epoch":1,"holder":"routing",
            "last_work":1_800_000_000,"idle_hours":7.0
        }})
    };
    let old = notice(1, "demo:OLD");
    let new = notice(2, "demo:NEW");
    fs::write(
        root.join("pending.json"),
        json!({"pending":[old, new]}).to_string(),
    )
    .unwrap();
    fs::write(
        root.join("newer.json"),
        json!({"pending":[new]}).to_string(),
    )
    .unwrap();
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args(["keeper-policy", "claim-watchdog", "--config"])
            .arg(root.join("keeper.json"))
            .env_clear()
            .env("HOME", root)
            .env(
                "PATH",
                std::env::join_paths([root, std::path::Path::new("/usr/bin")]).unwrap(),
            )
            .env("PG_URL", "http://keeper.invalid")
            .env("PG_TOKEN_FILE", root.join("fixture.token"))
            .env("PG_KEEPER_PYTHON", "/usr/bin/true")
            .env("PLANGRAPH_SITE_CONFIG", &site)
            .output()
            .unwrap()
    };
    let first = run();
    assert!(!first.status.success(), "{first:?}");
    assert!(
        String::from_utf8_lossy(&first.stderr).contains("pending delivery budget exhausted"),
        "{first:?}"
    );
    let attempts = || fs::read_to_string(root.join("attempts")).unwrap();
    assert_eq!(attempts().lines().count(), 1, "{}", attempts());
    let second = run();
    assert!(second.status.success(), "{second:?}");
    let attempts = attempts();
    assert_eq!(attempts.lines().count(), 2, "{attempts}");
    assert!(
        attempts.lines().nth(1).unwrap().starts_with("demo:NEW "),
        "{attempts}"
    );
}
