use super::*;
use crate::agent_view_projection::session_wire::transfer;
use pg_worker_core::resource_history::harness::{branch_tag, session_tag, MAX_RECORDS};
use serde_json::{json, Value};
use std::{fs::File, io::Write};

#[path = "agent_view_harness_scan_tests.rs"]
mod scan;

const ID: &str = "01234567-0123-4567-8123-0123456789ab";
const AT: &str = "2026-11-21T11:00:00Z";

/// Append a fixture row as the harness would.
fn append(file: &mut File, row: Value) {
    writeln!(file, "{row}").unwrap();
}

/// A growing rollout advances its checkpoint only through complete records.
#[test]
fn codex_offsets_and_partial_lines_keep_only_telemetry() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("rollout.jsonl");
    let mut file = File::create(&path).unwrap();
    append(
        &mut file,
        json!({"type":"session_meta","timestamp":AT,
        "payload":{"id":ID,"timestamp":AT,"cwd":"/fixture/private","instructions":"fixture secret"}}),
    );
    append(
        &mut file,
        json!({"type":"turn_context","timestamp":AT,"payload":{"model":"gpt-fixture"}}),
    );
    append(
        &mut file,
        json!({"type":"event_msg","timestamp":AT,"payload":{
        "type":"token_count","info":{"total_token_usage":{"input_tokens":11,"cached_input_tokens":5,"output_tokens":3,"reasoning_output_tokens":2,"total_tokens":14}}}}),
    );
    write!(file, "{{\"type\":\"event_msg\",\"timestamp\":\"{AT}\"").unwrap();
    let mut cursor = Cursor::default();
    let deadline = Instant::now() + Duration::from_secs(2);
    cursor
        .scan(&path, Harness::Codex, deadline, &mut BTreeMap::new())
        .unwrap();
    assert!(cursor.offset < file.metadata().unwrap().len());
    assert_eq!(cursor.summary.tokens.unwrap().total, 14);
    let first = cursor.offset;
    cursor
        .scan(&path, Harness::Codex, deadline, &mut BTreeMap::new())
        .unwrap();
    assert_eq!(cursor.offset, first);
    writeln!(file, ",\"payload\":{{\"type\":\"task_complete\"}}}}").unwrap();
    cursor
        .scan(&path, Harness::Codex, deadline, &mut BTreeMap::new())
        .unwrap();
    assert_eq!(cursor.offset, file.metadata().unwrap().len());
    assert_eq!(cursor.turn_end, cursor.summary.last);
    assert!(cursor.summary.ended.is_none());
    let summaries = events::summaries(&BTreeMap::from([(LocalPath::new(path).unwrap(), cursor)]));
    assert_eq!(summaries[0].turn_ended, summaries[0].last);
    assert!(summaries[0].ended.is_none());
    let public = serde_json::to_string(&summaries[0]).unwrap();
    assert!(!public.contains("fixture secret"));
    assert!(!public.contains("/fixture/private"));
    assert!(!public.contains(ID));
}

/// Claude usage is per message and may repeat a message as its output grows.
#[test]
fn claude_usage_is_counted_once_and_has_no_session_end_marker() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("transcript.jsonl");
    let mut file = File::create(&path).unwrap();
    let mut row = json!({"type":"assistant","timestamp":AT,"sessionId":ID,
        "cwd":"/fixture/private","message":{"id":"one","model":"claude-fixture",
        "usage":{"input_tokens":2,"cache_read_input_tokens":10,"cache_creation_input_tokens":3,"output_tokens":1}}});
    append(&mut file, row.clone());
    row["message"]["usage"]["output_tokens"] = json!(4);
    append(&mut file, row);
    let mut cursor = Cursor::default();
    let deadline = Instant::now() + Duration::from_secs(2);
    cursor
        .scan(&path, Harness::Claude, deadline, &mut BTreeMap::new())
        .unwrap();
    assert_eq!(
        events::claude_summary(&cursor, &[]).tokens.unwrap().total,
        19
    );
    cursor
        .scan(&path, Harness::Claude, deadline, &mut BTreeMap::new())
        .unwrap();
    assert_eq!(
        events::claude_summary(&cursor, &[]).tokens.unwrap().total,
        19
    );
    assert!(cursor.summary.ended.is_none());
}

/// A remote answer cannot forward transcript fields or a checkout path as a branch name.
#[test]
fn fleet_transfer_accepts_only_the_session_wire_fields() {
    let source = json!({"harness_sessions":{"complete":true,"records":[{
        "id":"0123456701234567","started":1,"last":2,"prompt":"fixture secret",
        "branch":"/fixture/private","cwd":"/fixture/private"
    }]}});
    let mut host = json!({});
    transfer(&mut host, &source);
    let projected = host.to_string();
    assert!(projected.contains("0123456701234567"));
    assert!(!projected.contains("fixture secret"));
    assert!(!projected.contains("/fixture/private"));
}

/// Legacy branch paths and model aliases stay private even with an empty scrub list.
#[test]
fn harness_wire_hides_nested_branch_paths_with_empty_scrub_words() {
    use crate::agent_view_projection::mask_words;
    let fixture = tempfile::tempdir().unwrap();
    let words = fixture.path().join("words.txt");
    fs::write(&words, "").unwrap();
    let branch = "codex/batch-sync/fixture/area/tree";
    let source = json!({"harness_sessions":{"complete":true,"records":[{
        "id":session_tag("fixture"),"last":2,"role":"implement",
        "branch":branch,"model":"fixture-nightly","item":"fixture:/fixture/area/tree"
    }]}});
    let mut host = json!({});
    transfer(&mut host, &source);
    for incoming in [host, source] {
        let mut data = json!({"hosts":[incoming]});
        mask_words(&mut data, &words);
        let row = &data["hosts"][0]["harness_sessions"]["records"][0];
        assert!(!row.to_string().contains("/fixture/area/tree"), "{row}");
        assert_eq!(row["branch"], branch_tag(branch).unwrap());
        assert!(row["model"] == "unknown" && row["item"].is_null(), "{row}");
        assert_eq!(row["role"], "implement");
    }
}

/// A large transcript entry must not strand the usage before or after it.
#[test]
fn oversized_harness_line_keeps_following_claude_usage() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("transcript.jsonl");
    let mut file = File::create(&path).unwrap();
    let usage = |key| {
        json!({"type":"assistant","timestamp":AT,"sessionId":ID,
        "message":{"id":key,"usage":{"input_tokens":2,"output_tokens":1}}})
    };
    append(&mut file, usage("first"));
    file.write_all(&vec![b'x'; MAX_LINE as usize + 100])
        .unwrap();
    writeln!(file).unwrap();
    append(&mut file, usage("second"));
    let mut cursor = Cursor::default();
    cursor
        .scan(
            &path,
            Harness::Claude,
            Instant::now() + Duration::from_secs(2),
            &mut BTreeMap::new(),
        )
        .unwrap();
    assert_eq!(cursor.offset, file.metadata().unwrap().len());
    assert_eq!(
        events::claude_summary(&cursor, &[]).tokens.unwrap().total,
        6
    );
    assert_eq!(cursor.summary.skipped_lines, 1);
}

/// A failed origin lookup retries at EOF without reading a later branch or brief.
#[test]
fn harness_repository_recovers_without_changing_session_checkout_facts() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join(".git")).unwrap();
    fs::write(
        root.join(".git/HEAD"),
        "ref: refs/heads/codex/batch-first\n",
    )
    .unwrap();
    fs::write(root.join("BRIEF.md"), "Plan item: fixture:FIRST\n").unwrap();
    let path = root.join("rollout.jsonl");
    append(
        &mut File::create(&path).unwrap(),
        json!({"type":"session_meta","timestamp":AT,"payload":{"id":ID,"cwd":root}}),
    );
    let mut cursor = Cursor::default();
    let scan = |cursor: &mut Cursor| {
        cursor
            .scan(
                &path,
                Harness::Codex,
                Instant::now() + Duration::from_secs(2),
                &mut BTreeMap::new(),
            )
            .unwrap();
    };
    scan(&mut cursor);
    assert!(cursor.summary.repository.is_none());
    assert_eq!(cursor.summary.branch, branch_tag("codex/batch-first"));
    let item = cursor.summary.item.clone();
    assert_eq!(item.as_deref(), Some("fixture:FIRST"));
    let offset = cursor.offset;
    fs::write(
        root.join(".git/HEAD"),
        "ref: refs/heads/codex/batch-later\n",
    )
    .unwrap();
    fs::write(root.join("BRIEF.md"), "Plan item: fixture:LATER\n").unwrap();
    fs::write(
        root.join(".git/config"),
        "[remote \"origin\"]\nurl = https://github.com/fixture/repo\n",
    )
    .unwrap();
    let mut cursor: Cursor = serde_json::from_value(json!(cursor)).unwrap();
    scan(&mut cursor);
    assert_eq!(
        cursor.summary.repository,
        pg_worker_core::resource_history::harness::repository_tag("github.com", "fixture/repo")
    );
    assert_eq!(cursor.offset, offset);
    assert_eq!(cursor.summary.branch, branch_tag("codex/batch-first"));
    assert_eq!(cursor.summary.item, item);
}

/// A broken complete line counts once even if the same transcript is polled again.
#[test]
fn malformed_complete_line_is_a_named_coverage_gap() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("rollout-fixture.jsonl");
    fs::write(&path, "{bad json}\n[]\n{partial").unwrap();
    let mut cursor = Cursor::default();
    for _ in 0..2 {
        cursor
            .scan(
                &path,
                Harness::Codex,
                Instant::now() + Duration::from_secs(1),
                &mut BTreeMap::new(),
            )
            .unwrap();
        assert_eq!(cursor.offset, 14);
        assert_eq!(cursor.summary.skipped_lines, 2);
    }
}

/// New writers cannot displace the still-unoffered end of a full page.
#[test]
fn harness_pages_reach_old_sessions_during_steady_load() {
    let mut offers = BTreeMap::new();
    let mut rows = Vec::new();
    let mut inbox = pg_worker_core::resource_history::harness::Inbox::default();
    for (tick, newcomers) in [
        (1, MAX_RECORDS + 20),
        (2, MAX_RECORDS - 20),
        (3, MAX_RECORDS),
    ] {
        rows.extend((0..newcomers).map(|n| Session {
            id: session_tag(&format!("fixture {tick} {n}")),
            last: Some(tick),
            ended: Some(tick),
            role: Some("implement".into()),
            ..Session::default()
        }));
        let page = Snapshot {
            rows: rows.clone(),
            incomplete: false,
            skipped: 0,
            errors: 0,
            reason: None,
        }
        .page(Some(&checkout::Roles::default()), tick, &mut offers);
        assert_eq!(page.records.len(), MAX_RECORDS);
        assert_eq!(page.coverage.complete, tick > 1);
        inbox.receive("fixture-node", true, Some(page), tick);
        if tick > 1 {
            assert_eq!(inbox.rows.len(), rows.len());
        }
    }
}

/// The origin comes from files alone, and an address that only Git could resolve stays open.
#[test]
fn a_checkout_names_its_origin_without_starting_git() {
    use super::checkout::{origin, resolve};
    let root = tempfile::tempdir().unwrap();
    let (common, tree) = (root.path().join("main/.git"), root.path().join("tree"));
    let linked = common.join("worktrees/tree");
    fs::create_dir_all(&linked).unwrap();
    fs::create_dir(&tree).unwrap();
    fs::write(linked.join("commondir"), "../..\n").unwrap();
    fs::write(tree.join(".git"), format!("gitdir: {}\n", linked.display())).unwrap();
    let config = "[remote \"fork\"]\n\turl = https://github.com/other/repo\n[remote \"origin\"]\n\
        \tfetch = +refs/heads/*:refs/remotes/origin/*\n\turl = git@example.invalid:fixture/repo.git\n\
        \tpushurl = https://github.com/other/push\n";
    fs::write(common.join("config"), config).unwrap();
    let tag = pg_worker_core::resource_history::harness::repository_tag(
        "example.invalid",
        "fixture/repo",
    );
    assert!(tag.is_some());
    for checkout in [&tree, &root.path().join("main")] {
        assert_eq!(resolve(checkout, &mut BTreeMap::new()), tag);
    }
    for config in [
        "",
        "[remote \"fork\"]\nurl = https://github.com/other/repo\n",
        "[remote \"origin\"]\npushurl = https://github.com/other/repo\n",
        "[remote \"origin\"]\nurl = https://example.invalid/fixture/repo\n[url \"https://other.invalid/\"]\n insteadOf = https://example.invalid/\n",
    ] {
        assert_eq!(origin(config), None, "{config}");
    }
    assert_eq!(origin("[ReMoTe \"origin\"] # section\nUrL = \"https://example.invalid/fixture/repo\" ; value\n"), Some("https://example.invalid/fixture/repo"));
}

/// A changed directory restarts its continuation and does not skip remaining transcripts.
#[test]
fn harness_walk_restarts_when_an_earlier_entry_disappears() {
    let root = tempfile::tempdir().unwrap();
    let mut expected = std::collections::BTreeSet::new();
    for n in 0..300 {
        let path = root.path().join(format!("rollout-{n}.jsonl"));
        fs::write(&path, "").unwrap();
        expected.insert(path);
    }
    let mut walk = Walk::default();
    walk.begin(root.path(), 0, 1).unwrap();
    assert!(walk.step(true).unwrap().is_none());
    let first = walk.step(true).unwrap().unwrap().into_path();
    fs::remove_file(&first).unwrap();
    expected.remove(&first);
    let mut seen = std::collections::BTreeSet::new();
    let mut revisited = false;
    while walk.pending() {
        if let Some(path) = walk.step(true).unwrap() {
            revisited |= !seen.insert(path.into_path());
        }
    }
    assert!(revisited);
    assert_eq!(seen, expected);
}

/// A bounded usage ledger reports pressure and can reread when capacity is available.
#[test]
fn harness_message_limit_does_not_lose_the_resume_cursor() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("fixture.jsonl");
    let mut file = File::create(&path).unwrap();
    for id in ["first", "second"] {
        append(
            &mut file,
            json!({"type":"assistant","timestamp":AT,"sessionId":ID,
                "message":{"id":id,"usage":{"input_tokens":3,"output_tokens":2}}
            }),
        );
    }
    let mut cursor = Cursor {
        message_limit: Some(1),
        ..Cursor::default()
    };
    let scan = |cursor: &mut Cursor| {
        cursor
            .scan(
                &path,
                Harness::Claude,
                Instant::now() + Duration::from_secs(1),
                &mut BTreeMap::new(),
            )
            .unwrap()
    };
    scan(&mut cursor);
    assert!(cursor.usage_limited);
    assert_eq!(cursor.offset, file.metadata().unwrap().len());
    cursor.message_limit = Some(2);
    scan(&mut cursor);
    assert!(!cursor.usage_limited);
    assert_eq!(
        events::claude_summary(&cursor, &[]).tokens.unwrap().total,
        10
    );
}

/// Reopening a checkpoint retains a sweep failure until that sweep finishes.
#[test]
fn harness_walk_keeps_errors_until_the_end_of_the_sweep() {
    let root = tempfile::tempdir().unwrap();
    let mut walk = Walk::default();
    walk.begin(root.path(), 0, 1).unwrap();
    walk.fail();
    let mut walk: Walk = serde_json::from_value(json!(walk)).unwrap();
    walk.step(true).unwrap();
    assert!(!walk.pending());
    assert!(walk.finish());
    walk.begin(root.path(), 0, 2).unwrap();
    walk.step(true).unwrap();
    assert!(!walk.finish());
}
