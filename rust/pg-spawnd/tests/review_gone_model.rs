//! A review whose first leg names a model the provider deleted takes the next leg of its route.
#![cfg(unix)]

#[path = "common/binary.rs"]
mod binary;
mod common;
#[allow(dead_code)]
#[path = "common/placement.rs"]
mod placement;
use pg_worker_core::run::record::Status;
use placement::{payload, Fixture};
use serde_json::{json, Value};

/// An id the catalog holds and the provider no longer serves, and the answer OpenCode printed.
const DEAD: &str = "opencode-go/muse-ember-1.1-free";
const GONE: &str = "Model muse-ember-1.1-free has been deprecated. Use muse-ember-1.1 instead.";
const WRITER: &str = "run-00000000000000000000000000000001";

fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// A fixture whose route leads with the dead leg. Each launch of that leg is counted.
/// `complaint` is what the dead leg's process writes to stderr beside its error frame.
fn fixture(dead: &Value, next: &Value, complaint: &str) -> Fixture {
    // A paired review assigns its two seats with the repository's family allocator.
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src");
    let fixture = Fixture::with_env(&[("PYTHONPATH", &source)]);
    let state = fixture.state.path();
    let plan = json!({"first_leg":dead, "legs":[dead, next], "skipped":[]});
    std::fs::write(
        state.join("route"),
        format!("#!/bin/sh\nprintf '%s' {}\n", quote(&plan.to_string())),
    )
    .unwrap();
    let seat = |frame: Value, complaint: &str, exit: u8| {
        let script = format!(
            "printf '%s\\n' {}; printf '%s' {} >&2; exit {exit}",
            quote(&frame.to_string()),
            quote(complaint),
        );
        quote(
            &json!({"argv":["/bin/sh","-c",script], "cwd":state, "env":{},
                    "prompt":"review", "stdin":"review"})
            .to_string(),
        )
    };
    let refusal = seat(
        json!({"type":"error", "error":{"type":"provider.invalid-request",
               "message":GONE, "status":410}}),
        complaint,
        1,
    );
    let verdict = seat(
        json!({"type":"result", "is_error":false,
               "result":"FILES READ: src/lib.rs\nVERDICT: PASS"}),
        "",
        0,
    );
    std::fs::write(
        state.join("launch"),
        format!(
            "#!/bin/sh\nrequest=$(cat)\ncase \"$request\" in *{DEAD}*) echo asked >> {}; printf '%s' {refusal};; *) printf '%s' {verdict};; esac\n",
            quote(state.join("asked").to_str().unwrap()),
        ),
    )
    .unwrap();
    fixture
}

/// Spawn one review of the writer run and wait for its end.
fn review(fixture: &mut Fixture, extra: Value) -> Value {
    let mut args = json!({"prompt":"review", "card":{"native_writer_run":WRITER}, "role":"review",
        "writer_families":["openai"], "wait_seconds":0, "verbose":true});
    args.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    let record = payload(fixture.call("spawn", args));
    finished(fixture, record)
}

/// Wait for a started run to end.
fn finished(fixture: &mut Fixture, mut record: Value) -> Value {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
    while !Status::parse(record["status"].as_str().unwrap())
        .unwrap()
        .is_terminal()
    {
        assert!(std::time::Instant::now() < deadline, "{record}");
        std::thread::sleep(std::time::Duration::from_millis(50));
        record =
            payload(fixture.call("status", json!({"run_id":record["run_id"], "verbose":true})));
    }
    record
}

fn asked(fixture: &Fixture) -> usize {
    std::fs::read_to_string(fixture.state.path().join("asked"))
        .map_or(0, |lines| lines.lines().count())
}

#[test]
fn a_deleted_model_is_skipped_at_once_and_not_asked_again_for_the_writer_run() {
    let dead =
        json!({"id":"opencode-go-muse-ember","harness":"opencode","model":DEAD,"family":"muse"});
    let next =
        json!({"id":"sonnet","harness":"claude","model":"claude-sonnet-5-5","family":"anthropic"});
    // The recorded seat ended with the answer as its reason, so it was on stderr as well.
    let mut f = fixture(&dead, &next, GONE);

    let first = review(&mut f, json!({}));
    assert_eq!(first["status"], "completed", "{first}");
    assert_eq!(first["chosen_leg"], next, "{first}");
    assert_eq!(asked(&f), 1);
    assert_eq!(first["refused_legs"][0]["model"], DEAD, "{first}");
    assert_eq!(first["refused_legs"][0]["answer"], GONE);
    assert_eq!(
        first["attempts"][0]["skip_reason"],
        format!("model_gone: {DEAD} answered: {GONE}")
    );

    // The next review of the same writer run leaves the leg out and says why.
    let second = review(&mut f, json!({}));
    assert_eq!(second["status"], "completed", "{second}");
    assert_eq!(second["chosen_leg"], next, "{second}");
    assert_eq!(asked(&f), 1, "{second}");
    assert_eq!(second["attempts"].as_array().unwrap().len(), 1, "{second}");
    let skipped = second["plan"]["skipped"].to_string();
    assert!(
        skipped.contains("model_gone") && skipped.contains(DEAD),
        "{second}"
    );
}

#[test]
fn a_pinned_review_of_a_deleted_model_stays_on_it_and_names_the_answer() {
    let dead =
        json!({"id":"opencode-go-muse-ember","harness":"opencode","model":DEAD,"family":"muse"});
    let next =
        json!({"id":"sonnet","harness":"claude","model":"claude-sonnet-5-5","family":"anthropic"});
    let mut f = fixture(&dead, &next, "");

    let result = review(&mut f, json!({"no_fallthrough":true}));
    assert_eq!(result["status"], "failed", "{result}");
    assert_eq!(result["attempts"].as_array().unwrap().len(), 1, "{result}");
    assert_eq!(
        result["reason"],
        format!("model_gone: {DEAD} answered: {GONE}"),
        "{result}"
    );
}

#[test]
fn a_paired_review_gives_the_dead_seat_to_the_next_leg_of_its_slot() {
    let leg = |id: &str, harness: &str, model: &str, family: &str| json!({"id":id, "harness":harness, "model":model, "family":family});
    let dead = leg("opencode-go-muse-ember", "opencode", DEAD, "muse");
    let other = leg("sonnet", "claude", "claude-sonnet-5-5", "anthropic");
    let spare = leg("deepseek", "claude", "fixture-deepseek", "deepseek");
    let last = leg("qwen", "claude", "fixture-qwen", "qwen");
    let mut f = fixture(&dead, &spare, GONE);
    let plan = json!({"first_leg":dead, "legs":[dead, other, spare, last],
        "review_seats":[dead, other], "skipped":[]});
    std::fs::write(
        f.state.path().join("route"),
        format!("#!/bin/sh\nprintf '%s' {}\n", quote(&plan.to_string())),
    )
    .unwrap();

    let group = payload(f.call(
        "spawn",
        json!({"prompt":"review", "card":{"native_writer_run":WRITER}, "role":"review",
            "writer_families":["openai"], "seats":true, "wait_seconds":0, "verbose":true}),
    ));
    let ids = group["groups"]
        .as_array()
        .unwrap_or_else(|| panic!("{group}"));
    assert_eq!(ids.len(), 2, "{group}");
    let mut chosen = Vec::new();
    for row in ids {
        let seat = finished(&mut f, json!({"run_id":row["run_id"], "status":"queued"}));
        assert_eq!(seat["status"], "completed", "{seat}");
        chosen.push(seat["chosen_leg"]["id"].as_str().unwrap().to_owned());
    }
    // The dead seat takes the spare of its own slot, never the peer's leg.
    assert_eq!(chosen, ["deepseek", "sonnet"]);
    assert_eq!(asked(&f), 1);
}

/// The same leg is not retried for a transport error that came with the permanent answer.
#[test]
fn a_deleted_model_is_not_retried_for_a_broken_pipe_beside_its_answer() {
    let dead =
        json!({"id":"opencode-go-muse-ember","harness":"opencode","model":DEAD,"family":"muse"});
    let next =
        json!({"id":"sonnet","harness":"claude","model":"claude-sonnet-5-5","family":"anthropic"});
    let mut f = fixture(&dead, &next, "write EPIPE: broken pipe");

    let result = review(&mut f, json!({}));
    assert_eq!(result["status"], "completed", "{result}");
    assert_eq!(result["chosen_leg"], next, "{result}");
    assert_eq!(asked(&f), 1, "{result}");
}
