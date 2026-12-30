use super::*;

/// Create the fixture roots without reading any configured harness or user directory.
fn fixture_roots(home: &Path) -> [PathBuf; 2] {
    let roots = [home.join("sessions"), home.join("projects")];
    fs::create_dir_all(roots[0].join("year/month/day")).unwrap();
    fs::create_dir_all(roots[1].join("fixture-project")).unwrap();
    roots
}

/// A late inventory role handoff still returns the recorded role on the normal reply path.
#[test]
fn harness_reply_budget_starts_when_roles_arrive() {
    let temp = tempfile::tempdir().unwrap();
    let roots = fixture_roots(temp.path());
    append(
        &mut File::create(roots[0].join("year/month/day/rollout-fixture.jsonl")).unwrap(),
        json!({
            "type":"session_meta", "timestamp":AT, "payload":{"id":ID,"git":{"branch":"codex/batch-fixture"}}
        }),
    );
    // Exercise the default host reply budget with real checkpoint writes.
    let limit = Duration::from_secs(3);
    let join = start_with_roots(temp.path(), roots, 1_795_258_860, limit);
    std::thread::sleep(limit + Duration::from_millis(20));
    let mut roles = checkout::Roles::default();
    roles.observe(&json!({"session_id":ID,"role":"review","started":1}));
    let page = join(roles);
    assert!(page.coverage.complete, "{:?}", page.coverage);
    assert_eq!(page.records[0].role.as_deref(), Some("review"));
}

/// Deduplicate inherited child usage and label a parent that used more than one model.
#[test]
fn harness_collector_joins_claude_subagents_and_keeps_ordinary_roles() {
    let temp = tempfile::tempdir().unwrap();
    let roots = fixture_roots(temp.path());
    let project = roots[1].join("fixture-project");
    let checkout = temp.path().join("checkout");
    fs::create_dir_all(checkout.join(".git")).unwrap();
    fs::write(checkout.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(
        checkout.join(".git/config"),
        "[ReMoTe \"origin\"] # section\nURL = \"https://example.invalid/fixture/repo\" ; value\n",
    )
    .unwrap();
    let dir = project.join(ID).join("subagents");
    fs::create_dir_all(&dir).unwrap();
    let mut parent = File::create(project.join(format!("{ID}.jsonl"))).unwrap();
    let mut agent = File::create(dir.join("agent-fixture.jsonl")).unwrap();
    let usage = |id, message, model, sidechain| {
        json!({
            "type":"assistant", "sessionId":id, "timestamp":AT, "cwd":checkout,
            "isSidechain":sidechain, "message":{"id":message, "model":model, "usage":{
                "input_tokens":3,"output_tokens":2
            }}
        })
    };
    let child_id = "21234567-0123-4567-8123-0123456789ab";
    append(
        &mut parent,
        usage(ID, "inherited", "anthropic/claude-sonnet-5", false),
    );
    append(
        &mut agent,
        usage(child_id, "inherited", "anthropic/claude-sonnet-5", true),
    );
    append(
        &mut agent,
        usage(child_id, "new", "openai/gpt-oss-120b", true),
    );
    append(
        &mut agent,
        json!({"type":"progress","sessionId":child_id,
        "timestamp":"2026-11-21T11:01:00Z","data":{"text":"fixture-private"}}),
    );

    for _ in 0..2 {
        let page = collect(
            temp.path(),
            roots.clone(),
            1_795_258_860,
            Duration::from_secs(2),
            || Some(checkout::Roles::default()),
        )
        .unwrap();
        assert!(page.coverage.complete, "{:?}", page.coverage);
        assert_eq!(page.records.len(), 1);
        let row = &page.records[0];
        assert_eq!(row.id, session_tag(ID));
        assert_eq!(row.role.as_deref(), Some("unknown"));
        assert!(row.repository.is_some());
        assert_eq!(row.last, Some(1_795_258_860));
        assert_eq!(row.model.as_deref(), Some("mixed"));
        assert_eq!(row.tokens.unwrap().total, 10);
        assert!(!serde_json::to_string(&page)
            .unwrap()
            .contains("fixture-private"));
    }
}

/// Invalid state is reported once, and a failed role handoff never guesses an implementer.
#[test]
fn harness_collector_rebuilds_and_replays_after_a_role_gap() {
    let temp = tempfile::tempdir().unwrap();
    let roots = fixture_roots(temp.path());
    let state_path = temp
        .path()
        .join(".local/state/plangraph/agents-harness-cursors.json");
    fs::create_dir_all(state_path.parent().unwrap()).unwrap();
    fs::write(&state_path, b"{").unwrap();
    let checkout = temp.path().join("checkout");
    fs::create_dir_all(checkout.join(".git")).unwrap();
    fs::write(
        checkout.join(".git/HEAD"),
        "ref: refs/heads/codex/batch-fixture\n",
    )
    .unwrap();
    fs::write(
        checkout.join(".git/config"),
        "[remote \"origin\"]\nurl = https://example.invalid/fixture/repo\n",
    )
    .unwrap();
    let mut transcript =
        File::create(roots[0].join("year/month/day/rollout-fixture.jsonl")).unwrap();
    append(
        &mut transcript,
        json!({"type":"session_meta","timestamp":AT,"payload":{
            "id":ID,"cwd":checkout,"git":{"branch":"codex/batch-fixture"}
        }}),
    );
    let collect_with = |roles| {
        collect(
            temp.path(),
            roots.clone(),
            1_795_258_860,
            Duration::from_secs(2),
            || roles,
        )
        .unwrap()
    };
    assert_eq!(
        collect_with(None).coverage.reason.as_deref(),
        Some("checkpoint_rebuilt")
    );
    let page = collect_with(None);
    assert_eq!(page.coverage.reason.as_deref(), Some("roles_unavailable"));
    assert_eq!(page.records[0].role.as_deref(), Some("unknown"));
    let mut roles = checkout::Roles::default();
    roles.observe(&json!({"session_id":ID,"role":"review","started":1}));
    let page = collect_with(Some(roles));
    assert!(page.coverage.complete);
    assert_eq!(page.records[0].role.as_deref(), Some("review"));
}

/// A configured symlink and native non-UTF-8 transcript path can both resume across polls.
#[cfg(unix)]
#[test]
fn harness_checkpoint_round_trips_a_native_transcript_path() {
    use std::{
        ffi::OsStr,
        os::unix::{ffi::OsStrExt, fs::symlink},
    };
    let temp = tempfile::tempdir().unwrap();
    let mut roots = fixture_roots(temp.path());
    let root_link = temp.path().join("sessions-link");
    symlink(&roots[0], &root_link).unwrap();
    let path = roots[0]
        .join("year/month/day")
        .join(OsStr::from_bytes(b"rollout-\xff.jsonl"));
    let mut transcript = File::create(&path).unwrap();
    append(
        &mut transcript,
        json!({"type":"session_meta","timestamp":AT,"payload":{
            "id":ID,"git":{"branch":"codex/batch-fixture"}
        }}),
    );
    roots[0] = root_link;
    for _ in 0..2 {
        let page = collect(
            temp.path(),
            roots.clone(),
            1_795_258_860,
            Duration::from_secs(2),
            || Some(checkout::Roles::default()),
        )
        .unwrap();
        assert!(page.coverage.complete, "{:?}", page.coverage);
        assert_eq!(page.records[0].id, session_tag(ID));
    }
}

/// An offer discarded by the caller can be replayed even after discovery has aged out.
#[test]
fn harness_collector_replays_a_discarded_aged_offer() {
    let temp = tempfile::tempdir().unwrap();
    let roots = fixture_roots(temp.path());
    let now = 1_795_258_860;
    let mut file = File::create(roots[0].join("year/month/day/rollout-fixture.jsonl")).unwrap();
    append(
        &mut file,
        json!({"type":"session_meta","timestamp":AT,"payload":{
            "id":ID,"git":{"branch":"codex/batch-fixture"}
        }}),
    );
    file.set_times(fs::FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(now as u64)))
        .unwrap();
    let poll = |at| {
        collect(
            temp.path(),
            roots.clone(),
            at,
            Duration::from_secs(2),
            || Some(checkout::Roles::default()),
        )
        .unwrap()
    };
    assert_eq!(poll(now).records.len(), 1);
    let reply = poll(now + RETAIN + 1);
    assert!(reply.coverage.complete);
    assert_eq!(reply.records[0].id, session_tag(ID));
}

/// Offers keep a replay opportunity and leave space for a still-active session.
#[test]
fn harness_paging_keeps_open_sessions_and_replays_unchanged_offers() {
    let now = 100;
    let mut offers = BTreeMap::new();
    let open = session_tag("fixture open");
    let rows: Vec<_> = (0..=MAX_RECORDS)
        .map(|n| Session {
            id: if n == 0 {
                open.clone()
            } else {
                session_tag(&format!("fixture {n}"))
            },
            role: Some("implement".into()),
            last: Some(now),
            ended: (n != 0).then_some(now),
            ..Session::default()
        })
        .collect();
    let page = |offers: &mut _| {
        Snapshot {
            rows: rows.clone(),
            ..Snapshot::default()
        }
        .page(Some(&checkout::Roles::default()), now, offers)
    };
    let first = page(&mut offers);
    assert_eq!(first.coverage.backlog, 1);
    assert!(first.records.iter().any(|row| row.id == open));
    let second = page(&mut offers);
    assert!(second.coverage.complete);
    assert!(second.records.iter().any(|row| row.id == open));
    assert!(second
        .records
        .iter()
        .any(|row| row.id != open && first.records.iter().any(|prior| prior.id == row.id)));
}
/// Checkout evidence may become readable after the transcript stopped growing.
#[test]
fn harness_checkout_retries_and_prefers_the_recorded_branch() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let path = root.join("rollout.jsonl");
    let mut file = File::create(&path).unwrap();
    append(
        &mut file,
        json!({"type":"session_meta","timestamp":AT,"payload":{"id":ID,"cwd":root}}),
    );
    let mut cursor = Cursor::default();
    let scan = |cursor: &mut Cursor| {
        cursor
            .scan(
                &path,
                Harness::Codex,
                Instant::now() + Duration::from_secs(1),
                &mut BTreeMap::new(),
            )
            .unwrap()
    };
    scan(&mut cursor);
    fs::create_dir(root.join(".git")).unwrap();
    fs::write(root.join(".git/HEAD"), "ref: refs/heads/codex/batch-live\n").unwrap();
    scan(&mut cursor);
    assert_eq!(cursor.summary.branch, branch_tag("codex/batch-live"));
    let mut recorded = Cursor::default();
    recorded.event(
        &json!({"type":"session_meta","timestamp":AT,"payload":{
            "id":ID,"cwd":root,"git":{"branch":"codex/batch-recorded"}
        }}),
        Harness::Codex,
    );
    assert_eq!(recorded.summary.branch, branch_tag("codex/batch-recorded"));
}

/// Turn boundaries and content-free activity both survive alternate event spellings.
#[test]
fn harness_codex_tracks_alternate_turns_and_activity() {
    let mut cursor = Cursor::default();
    cursor.event(
        &json!({"type":"session_meta","timestamp":AT,"payload":{"id":ID}}),
        Harness::Codex,
    );
    cursor.event(
        &json!({"type":"event_msg","timestamp":AT,"payload":{"type":"turn_completed"}}),
        Harness::Codex,
    );
    assert_eq!(cursor.turn_end, cursor.summary.last);
    cursor.event(
        &json!({"type":"turn_started","timestamp":AT}),
        Harness::Codex,
    );
    assert_eq!(cursor.turn_end, None);
    cursor.event(
        &json!({"type":"response_item","timestamp":"2026-11-21T11:01:00Z"}),
        Harness::Codex,
    );
    assert_eq!(cursor.summary.last, Some(1795258860));
    cursor.event(&json!({"type":"event_msg","timestamp":"2026-11-21T11:02:00Z","payload":{"type":"task_aborted"}}), Harness::Codex);
    assert_eq!(cursor.turn_end, cursor.summary.last);
}

/// A masked model still makes cumulative usage from different models mixed.
#[test]
fn harness_codex_marks_cumulative_usage_from_distinct_models() {
    let mut cursor = Cursor::default();
    for (model, total) in [("home/demo", 20), ("openai/gpt-oss-120b[fast]", 40)] {
        cursor.event(
            &json!({"type":"turn_context","timestamp":AT,
            "payload":{"model":model}}),
            Harness::Codex,
        );
        cursor.event(
            &json!({"type":"event_msg","timestamp":AT,"payload":{
                "type":"token_count","info":{"total_token_usage":{
                    "input_tokens":total-1,"output_tokens":1,"total_tokens":total
                }}
            }}),
            Harness::Codex,
        );
    }
    assert_eq!(cursor.summary.tokens.unwrap().total, 40);
    assert_eq!(cursor.summary.model.as_deref(), Some("mixed"));
}

/// A replacement longer than the committed offset must be read from its beginning.
#[test]
fn harness_restarts_a_regrown_transcript() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("rollout.jsonl");
    let meta = |id| json!({"type":"session_meta","timestamp":AT,"payload":{"id":id}});
    append(&mut File::create(&path).unwrap(), meta(ID));
    let mut cursor = Cursor::default();
    let scan = |cursor: &mut Cursor| {
        cursor
            .scan(
                &path,
                Harness::Codex,
                Instant::now() + Duration::from_secs(1),
                &mut BTreeMap::new(),
            )
            .unwrap()
    };
    scan(&mut cursor);
    let old_offset = cursor.offset;
    let replacement = "11234567-0123-4567-8123-0123456789ab";
    let mut file = File::create(&path).unwrap();
    append(&mut file, meta(replacement));
    append(
        &mut file,
        json!({"type":"turn_context","timestamp":AT,"payload":{"model":"fixture"}}),
    );
    assert!(file.metadata().unwrap().len() > old_offset);
    scan(&mut cursor);
    assert_eq!(cursor.summary.id, session_tag(replacement));
}

/// A recorded role update retains writer evidence and qualified batch assignment.
#[test]
fn harness_role_evidence_is_ordered_independently_of_record_listing() {
    let mut roles = checkout::Roles::default();
    roles.observe(&json!({"session_id":ID,"role":"review","started":20}));
    roles.observe(&json!({"session_id":ID,"role":"implement","started":10,
        "item_keys":["fixture:FIRST","fixture:SECOND"]}));
    let mut row = Session {
        id: session_tag(ID),
        item: Some("fixture:SECOND".into()),
        ..Session::default()
    };
    roles.apply(&mut row);
    assert_eq!(row.role.as_deref(), Some("review"));
    assert_eq!(row.item.as_deref(), Some("fixture:SECOND"));
    assert!(row.writer_seen);
}
