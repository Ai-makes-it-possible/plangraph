use super::*;
use crate::oversight::config::{Config, BUILTIN};
use crate::oversight::probe_fake::FakeProbe;
use serde_json::json;

const NOW: i64 = 1_700_000_000;
/// The message ids as journald writes them, and the query as the check must send it.
const DEACTIVATED: &str = "7ad2d189f7e94e70a38c781354912448";
const EXITED: &str = "d9b373ed55a64feb8242e02dbe79a49c";
const JOB_DONE: &str = "39f53479d3a045ac8e11786248231fbf";
const SERVICE: &str = "pg-disk-hygiene.service";
const TIMER: &str = "pg-disk-hygiene.timer";
const QUERY: &str = "journalctl --user --since -30h --output=json --output-fields=MESSAGE,\
MESSAGE_ID,JOB_RESULT,USER_UNIT,UNIT,_SYSTEMD_UNIT,_SYSTEMD_USER_UNIT,USER_INVOCATION_ID,\
INVOCATION_ID,_SYSTEMD_INVOCATION_ID,SYSLOG_IDENTIFIER --no-pager -q --all -u \
pg-disk-hygiene.service";

/// A pass of the always-failing check on a host that has nothing but what `probe` serves.
fn with_context<T>(probe: &FakeProbe, run: impl FnOnce(&Context<'_>) -> T) -> T {
    let config = Config::parse(BUILTIN).unwrap();
    let check = config
        .check
        .iter()
        .find(|row| row.id == "checks.always-failing");
    let env = Default::default();
    let roles = Default::default();
    run(&Context {
        check: check.unwrap(),
        config: &config,
        probe,
        env: &env,
        home: std::path::Path::new("/nonexistent"),
        host: "build",
        roles: &roles,
        prior: Value::Null,
        now: NOW,
        heartbeat_age: None,
    })
}

/// Read the service from a manager that reports `state` for it and from `journal`.
fn observed(state: &str, journal: Vec<String>) -> Read {
    observed_units(&[SERVICE], state, journal)
}

fn observed_units(names: &[&str], state: &str, journal: Vec<String>) -> Read {
    let units: Vec<_> = names
        .iter()
        .map(|name| Unit {
            name: (*name).into(),
            scope: Scope::User,
            period: None,
            expected: false,
        })
        .collect();
    let mut probe = FakeProbe::default();
    probe.commands.insert(
        format!(
            "systemctl --user show --property=Id,ActiveState,Type {}",
            names.join(" ")
        ),
        (0, format!("Id={SERVICE}\n{state}\n")),
    );
    probe.commands.insert(QUERY.into(), (0, journal.join("\n")));
    with_context(&probe, |ctx| {
        let mut read = Read::default();
        scope_runs(ctx, Scope::User, &units, &mut read);
        assert!(read.problems.is_empty(), "{:?}", read.problems);
        read
    })
}

/// The Keeper of one owning item that counts what is posted to it.
#[derive(Default)]
struct Owner(usize);

impl crate::oversight::checks::always_failing::Incidents for Owner {
    fn items(&mut self) -> Result<Vec<Value>, String> {
        Ok(vec![json!({"key":"plangraph:FIX-HYGIENE", "state":"open",
            "description":format!("Friction-Signature: failed systemd unit {SERVICE}")})])
    }

    fn incident(&mut self, _: &str, _: &str) -> Result<(), String> {
        self.0 += 1;
        Ok(())
    }
}

#[test]
fn a_service_with_a_stopped_timer_gets_no_incident() {
    for (timer, expected) in [("active", 1), ("inactive", 0)] {
        let journal = (0..=30)
            .flat_map(|hour| {
                let id = format!("run-{hour}");
                let at = ((NOW - hour * 3600) * 1_000_000).to_string();
                [
                    line(
                        &id,
                        json!({"MESSAGE":"ERROR no_room: nothing freed",
                        "__REALTIME_TIMESTAMP":at}),
                    ),
                    line(
                        &id,
                        json!({"MESSAGE":"Failed.", "MESSAGE_ID":EXITED,
                        "SYSLOG_IDENTIFIER":"systemd", "__REALTIME_TIMESTAMP":at}),
                    ),
                ]
            })
            .collect();
        let state =
            format!("ActiveState=inactive\nType=oneshot\n\nId={TIMER}\nActiveState={timer}");
        let mut keeper = Owner::default();
        let seen = with_context(&FakeProbe::default(), |ctx| {
            let read = observed_units(&[SERVICE, TIMER], &state, journal);
            crate::oversight::checks::always_failing::evaluate_with(ctx, &mut keeper, read)
        })
        .unwrap();
        assert_eq!(
            (seen.signals.len(), keeper.0),
            (expected, expected),
            "{timer}"
        );
    }
}

fn causes(read: Read) -> Vec<Option<String>> {
    let mut causes: Vec<_> = read.runs.into_iter().map(|run| run.failed).collect();
    causes.sort();
    causes
}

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
    let journal = vec![
        said("a", r#"{"alarm":true,"freed_bytes":0,"error":null}"#),
        systemd("a", DEACTIVATED, "Finished."),
        said("b", r#"{"alarm":false,"freed_bytes":0,"error":null}"#),
        systemd("b", DEACTIVATED, "Finished."),
        said("c", "cannot open the store"),
        systemd("c", EXITED, "Failed with result 'exit-code'."),
        said("d", "ALERT still running"),
        // Up for no time at all: perhaps the next turn of a crash loop.
        systemd("e", JOB_DONE, "Started."),
    ];
    let read = observed("ActiveState=inactive\nType=simple", journal);
    // No timer in the list and inactive: somebody or something stopped it.
    assert!(read.stopped.contains(SERVICE));
    assert_eq!(
        causes(read),
        [
            None,
            Some("alarm without effect".into()),
            Some("cannot open the store".into())
        ]
    );
}

/// A start is a success for a run-once service and for a daemon that stays up, not for a
/// service that is only old.
#[test]
fn a_start_counts_only_where_it_is_a_result() {
    let early = |id: &str| {
        line(
            id,
            json!({"MESSAGE":"Started.", "MESSAGE_ID":JOB_DONE, "SYSLOG_IDENTIFIER":"systemd",
                "__REALTIME_TIMESTAMP": ((NOW - 3600) * 1_000_000).to_string()}),
        )
    };
    for (state, ended) in [
        ("ActiveState=inactive\nType=oneshot", 1),
        ("ActiveState=active\nType=notify", 1),
        ("ActiveState=activating\nType=simple", 0),
    ] {
        assert_eq!(
            observed(state, vec![early("a")]).runs.len(),
            ended,
            "{state}"
        );
    }
}

/// A shadow tick's refusal is its failure; a freeing receipt answers its own alert.
#[test]
fn a_report_is_read_from_what_the_run_says_at_its_end() {
    let finished = |id: &str| systemd(id, DEACTIVATED, "Finished.");
    let shadow = r#"{"decision":"refused","reason":"keeper_principal:x:none","dry_run":true,
        "refusals":["keeper_principal:x:none"]}"#
        .replace('\n', " ");
    let journal = vec![
        said("a", &shadow),
        finished("a"),
        said("b", "ALERT root is filling"),
        said("b", r#"{"alarm":true,"freed_bytes":9,"error":null}"#),
        finished("b"),
    ];
    let read = observed("ActiveState=inactive\nType=oneshot", journal);
    let causes = causes(read);
    assert_eq!(causes[0], None, "{causes:?}");
    assert!(causes[1]
        .as_deref()
        .unwrap()
        .starts_with("keeper_principal"));
}

/// The last words of a failed run are read from all its rows: no line of a key is its cause.
#[test]
fn a_key_that_a_failed_run_printed_is_no_part_of_its_cause() {
    let begin = ["-----", "BEGIN TEST PRIVATE", " KEY-----"].concat();
    let mut journal: Vec<_> = ["cannot sign", &begin, "invented", "tail"]
        .iter()
        .map(|message| said("a", message))
        .collect();
    journal.push(systemd("a", EXITED, "Failed with result 'exit-code'."));
    let causes = causes(observed("ActiveState=inactive\nType=oneshot", journal));
    assert_eq!(causes, [Some("unspecified failure".into())]);
}
