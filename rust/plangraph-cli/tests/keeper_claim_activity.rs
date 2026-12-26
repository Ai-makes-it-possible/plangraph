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

/// Resume at the saved position, then return to the older notices.
#[test]
fn scheduled_claim_watchdog_resumes_then_wraps_pending_notices() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let site = root.join("site.toml");
    fs::write(&site, "[paths]\nfleet_msg = '~/fleet-msg'\n").unwrap();
    fs::write(root.join("fixture.token"), "fixture").unwrap();
    write_executable(
        root.join("curl"),
        r#"#!/bin/sh
dir=${0%/*}
case "$*" in
    *'"pending_after":0'*)
        if [ -e "$dir/older" ]; then reply=$(cat "$dir/older");
        elif [ -e "$dir/newer" ]; then reply=$(cat "$dir/newer");
        else reply='{"pending":[]}'; fi;;
    *'"pending_after":1'*)
        if [ -e "$dir/newer" ]; then reply=$(cat "$dir/newer");
        else reply='{"pending":[]}'; fi;;
    *'"pending_after":'*) reply='{"pending":[]}';;
    *'"accepted":1'*) rm "$dir/older" || exit 2; reply='{"accepted":1}';;
    *'"accepted":2'*) rm "$dir/newer" || exit 2; reply='{"accepted":2}';;
    *'"accepted":3'*) rm "$dir/older" || exit 2; reply='{"accepted":3}';;
    *)
        reply='{"idle_claims":[]}';;
esac
printf '%s\n200\napplication/json\n%s' "$reply" "${#reply}"
"#,
    );
    write_executable(
        root.join("fleet-msg"),
        r#"#!/bin/sh
dir=${0%/*}
printf '%s\n' "$6" >> "$dir/attempts"
printf '%s\n' 'queued'
"#,
    );
    let notice = |id, key| {
        json!({"id":id, "notice":{
            "key":key,"action":"released","alert":true,"epoch":1,"holder":"routing",
            "last_work":1_800_000_000,"idle_hours":7.0
        }})
    };
    let queue = |id, name, key| {
        fs::write(
            root.join(name),
            json!({"pending":[notice(id, key)]}).to_string(),
        )
        .unwrap();
    };
    let cursor = root.join("claim-watchdog-pending.json");
    fs::write(&cursor, "1").unwrap();
    queue(1, "older", "demo:OLD");
    queue(2, "newer", "demo:NEW");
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
    let lock = fs::File::create(root.join("claim-watchdog.json.plangraph-lock")).unwrap();
    lock.lock().unwrap();
    let blocked = run();
    drop(lock);
    assert!(!blocked.status.success(), "{blocked:?}");
    assert!(String::from_utf8_lossy(&blocked.stdout).contains("\"claim_watchdog\":\"scan\""));
    assert_eq!(fs::read_to_string(&cursor).unwrap(), "1");
    assert!(!root.join("attempts").exists());

    let resumed = run();
    assert!(resumed.status.success(), "{resumed:?}");
    assert!(!root.join("newer").exists());
    assert!(!root.join("older").exists(), "{resumed:?}");
    let attempts = fs::read_to_string(root.join("attempts")).unwrap();
    let keys: Vec<_> = attempts
        .lines()
        .map(|line| line.split_whitespace().next().unwrap())
        .collect();
    assert_eq!(keys, ["demo:NEW", "demo:OLD"]);
    assert_eq!(fs::read_to_string(&cursor).unwrap(), "0");

    fs::write(&cursor, "invalid").unwrap();
    queue(3, "older", "demo:RECOVER");
    let recovered = run();
    assert!(recovered.status.success(), "{recovered:?}");
    assert!(!root.join("older").exists());
    assert_eq!(fs::read_to_string(&cursor).unwrap(), "0");
}
