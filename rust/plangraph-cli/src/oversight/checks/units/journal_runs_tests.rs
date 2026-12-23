use super::*;
use crate::oversight::config::{Config, BUILTIN};
use crate::oversight::probe_fake::FakeProbe;
use serde_json::json;

const NOW: i64 = 1_700_000_000;

fn line(invocation: &str, fields: Value) -> String {
    let mut row = json!({"__REALTIME_TIMESTAMP": (NOW * 1_000_000).to_string(),
        "USER_UNIT":"pg-disk-hygiene.service", "USER_INVOCATION_ID": invocation});
    for (key, value) in fields.as_object().unwrap() {
        row[key] = value.clone();
    }
    row.to_string()
}

fn said(invocation: &str, message: &str) -> String {
    line(
        invocation,
        json!({"MESSAGE":message, "SYSLOG_IDENTIFIER":"pg-disk-hygiene"}),
    )
}

fn systemd(invocation: &str, id: &str, message: &str) -> String {
    line(
        invocation,
        json!({"MESSAGE":message, "MESSAGE_ID":id, "SYSLOG_IDENTIFIER":"systemd"}),
    )
}

/// A clean exit counts as failed when the run reports no effect; an unfinished run counts not.
#[test]
fn journal_rows_become_runs_with_their_reported_outcome() {
    let done = SUCCEEDED;
    let journal = [
        said("a", r#"{"alarm":true,"freed_bytes":0,"error":null}"#),
        systemd("a", done, "Finished."),
        said("b", r#"{"alarm":false,"freed_bytes":0,"error":null}"#),
        systemd("b", done, "Finished."),
        said("c", "cannot open the store"),
        systemd("c", FAILED[0], "Failed with result 'exit-code'."),
        said("d", "ALERT still running"),
        // Up for no time at all: perhaps the next turn of a crash loop.
        systemd("e", STARTED, "Started."),
    ]
    .join("\n");
    let config = Config::parse(BUILTIN).unwrap();
    let check = config
        .check
        .iter()
        .find(|row| row.id == "checks.always-failing");
    let units = [Unit {
        name: "pg-disk-hygiene.service".into(),
        scope: Scope::User,
        period: None,
        expected: false,
    }];
    let mut probe = FakeProbe::default();
    probe.commands.insert(
        "systemctl --user show --property=Id,ActiveState pg-disk-hygiene.service".into(),
        (
            0,
            "Id=pg-disk-hygiene.service\nActiveState=inactive\n".into(),
        ),
    );
    let args = journal_args(Scope::User, &["pg-disk-hygiene.service"]);
    probe
        .commands
        .insert(format!("journalctl {}", args.join(" ")), (0, journal));
    let env = Default::default();
    let roles = Default::default();
    let ctx = Context {
        check: check.unwrap(),
        config: &config,
        probe: &probe,
        env: &env,
        home: std::path::Path::new("/nonexistent"),
        host: "build",
        roles: &roles,
        prior: Value::Null,
        now: NOW,
        heartbeat_age: None,
    };
    let mut read = Read::default();
    scope_runs(&ctx, Scope::User, &units, &mut read);
    assert!(read.problems.is_empty(), "{:?}", read.problems);
    let mut causes: Vec<_> = read.runs.iter().map(|run| run.failed.clone()).collect();
    causes.sort();
    assert_eq!(
        causes,
        [
            None,
            Some("alarm without effect".into()),
            Some("cannot open the store".into())
        ]
    );
    // No timer in the list and inactive: somebody or something stopped it.
    assert!(read.stopped.contains("pg-disk-hygiene.service"));
}
