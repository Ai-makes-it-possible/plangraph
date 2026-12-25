//! An alarm of the publisher that reaches nobody becomes an oversight finding.
use super::{capture, deployment, fs, json, Command, Path, LIMIT};

/// The rows an attended session finds open in its inbox.
fn open_rows(root: &Path) -> Vec<serde_json::Value> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    command.args([
        "oversight",
        "inbox",
        "--role",
        "attended-impl",
        "--json",
        "--open",
    ]);
    let out = capture(deployment(&mut command, root), LIMIT).unwrap();
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    serde_json::from_str(text.split_once('\n').unwrap().1).unwrap()
}

/// An alarm the handler refuses, or that has no handler, waits in the oversight inbox.
#[test]
fn live_page_alarm_that_cannot_be_delivered_is_an_oversight_finding() {
    for handler in [None, Some("false")] {
        let scratch = pg_page_check::Scratch::new().unwrap();
        let root = scratch.path();
        fs::create_dir(root.join("state")).unwrap();
        let stale = |head: &str| {
            fs::write(
                root.join("state/ledger.json"),
                json!({"green_sha": head, "green_since": 1}).to_string(),
            )
            .unwrap();
        };
        let check = |handler: Option<&str>| {
            let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
            let run = deployment(command.args(["live-page", "check"]), root);
            if let Some(program) = handler {
                run.env("PLANGRAPH_ALERT_CMD", program);
            }
            assert!(capture(run, LIMIT).unwrap().status.success());
        };

        stale("1111111111111111111111111111111111111111");
        check(handler);
        let rows = open_rows(root);
        assert_eq!(rows.len(), 1, "{handler:?}: {rows:?}");
        let text = rows[0].to_string();
        assert!(text.contains("page stale"), "{text}");
        assert!(text.contains("1111111111"), "{text}");

        // A later alarm that gets through closes the row.
        stale("2222222222222222222222222222222222222222");
        check(Some("true"));
        assert!(open_rows(root).is_empty(), "{handler:?}");
    }
}
