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
    let deliveries = root.join("deliveries");
    let site = root.join("site.toml");
    let python = root.join("critical");
    fs::write(&site, "[paths]\nfleet_msg = '~/fleet-msg'\n").unwrap();
    fs::write(root.join("fixture.token"), "fixture").unwrap();
    write_executable(&python, "#!/bin/sh\n[ \"$1:$2:$3\" = '-m:plangraph.keeper.crit_path_stall:--config' ] || exit 2\nprintf '%s\\n' 'critical-path-stall fixture'\n");
    write_executable(root.join("curl"), "#!/bin/sh\ncase \"$*\" in */v1/claim_watchdog*) ;; *) exit 2;; esac\ncase \"$*\" in *'\"after\":\"demo:LAMPS\"'*) reply=$(cat \"$FIXTURE_NEXT\");; *) reply=$(cat \"$FIXTURE_REPLY\");; esac\nprintf '%s\\n200\\napplication/json\\n%s' \"$reply\" \"${#reply}\"\n");
    write_executable(root.join("fleet-msg"), "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$FIXTURE_DELIVERIES\"\nprintf '%s\\n' 'sent aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa seq=1'\n");
    let set_reply = |last_work, alert, action| {
        fs::write(
            &reply,
            json!({"idle_claims":[{
                "key":"demo:LAMPS","epoch":2,"holder":"fixture-writer","idle_hours":3.0,
                "last_work":last_work,"action":action,"alert":alert
            }]})
            .to_string(),
        )
        .unwrap()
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
