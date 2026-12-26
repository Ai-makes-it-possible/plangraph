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
    let deliveries = root.join("deliveries");
    let site = root.join("site.toml");
    let python = root.join("critical");
    fs::write(&site, "[paths]\nfleet_msg = '~/fleet-msg'\n").unwrap();
    fs::write(root.join("fixture.token"), "fixture").unwrap();
    write_executable(&python, "#!/bin/sh\n[ \"$1:$2:$3\" = '-m:plangraph.keeper.crit_path_stall:--config' ] || exit 2\nprintf '%s\\n' 'critical-path-stall fixture'\n");
    write_executable(root.join("curl"), "#!/bin/sh\ncase \"$*\" in */v1/claim_watchdog*) ;; *) exit 2;; esac\nreply=$(cat \"$FIXTURE_REPLY\")\nprintf '%s\\n200\\napplication/json\\n%s' \"$reply\" \"${#reply}\"\n");
    write_executable(root.join("fleet-msg"), "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$FIXTURE_DELIVERIES\"\nprintf '%s\\n' 'sent aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa seq=1'\n");
    let set_reply = |last_work, alert| {
        fs::write(
            &reply,
            json!({"idle_claims":[{
                "key":"demo:LAMPS","epoch":2,"holder":"fixture-writer","idle_hours":3.0,
                "last_work":last_work,"action":"idle","alert":alert
            }]})
            .to_string(),
        )
        .unwrap()
    };
    let run = || {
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
            .env("FIXTURE_DELIVERIES", &deliveries)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(text.contains("critical-path-stall fixture"), "{text}");
        assert!(text.contains("\"idle_hours\":3.0"), "{text}");
    };

    set_reply(1_800_000_000, false);
    run();
    assert!(!deliveries.exists());
    set_reply(1_800_000_000, true);
    run();
    run();
    let first = fs::read_to_string(&deliveries).unwrap();
    assert_eq!(first.lines().count(), 2);
    assert!(first.contains("-- routing demo:LAMPS"));
    assert!(first.contains("-- fixture-writer demo:LAMPS"));
    set_reply(1_800_020_000, true);
    run();
    let after = fs::read_to_string(&deliveries).unwrap();
    assert_eq!(after.lines().count(), 4);
}
