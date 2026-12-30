use super::*;
use crate::land::main_state::State;

#[test]
fn foreign_and_stale_claims_leave_the_current_writer_eligible() {
    for (repo, same_head, expected_sends) in [
        ("fixture/other", false, 1),
        (SLUG, false, 1),
        (SLUG, true, 0),
    ] {
        let mut fixture = Fixture::new();
        let (head, chain) = batch(&mut fixture, 1);
        let other = run_dir(&fixture, "run-previous");
        let older_head = if same_head {
            head.clone()
        } else {
            "b".repeat(40)
        };
        fs::create_dir_all(other.join("chain")).unwrap();
        save(
            &other.join("record.json"),
            json!({"run_id": "run-previous", "role": "implement",
            "final_head": older_head, "batch_steps_file": "fixture"}),
        );
        for file in ["admission.json", "landing.json"] {
            let mut row: Value =
                serde_json::from_slice(&fs::read(chain.join(file)).unwrap()).unwrap();
            row["writer_run_id"] = json!("run-previous");
            row["repository"] = json!(repo);
            if file == "landing.json" {
                row["reviewed_head"] = json!(older_head);
            }
            save(&other.join("chain").join(file), row);
        }

        fixture.forge.exact_pull = Some(open(&head, Value::Null));
        let tick = fixture.run(true).unwrap();
        assert_eq!(fixture.asked().len(), expected_sends, "{tick}");
    }
}

#[test]
fn a_batch_claim_arriving_at_the_send_hook_blocks_an_ordinary_enqueue() {
    let mut fixture = Fixture::new();
    let head = fixture.pull(1, &[("src/late-claim", "change\n")]);
    fixture.review(&head, "openai", "VERDICT: PASS\n");
    let writer = run_dir(&fixture, WRITER);
    fixture.before_admit = Some(Box::new(move || {
        fs::create_dir_all(&writer).unwrap();
        save(
            &writer.join("record.json"),
            json!({
                "run_id": WRITER, "role": "implement", "final_head": head, "batch_steps_file": "fixture",
            }),
        );
    }));
    let tick = fixture.run(true).unwrap();
    assert_eq!(refusals(&tick, 1), ["handover"], "{tick}");
    let saved: Value =
        serde_json::from_slice(&fs::read(fixture.state("queued.json")).unwrap()).unwrap();
    assert_eq!(saved[0]["state"], "checking");
}

#[test]
fn a_repaired_head_gets_its_own_queue_observation() {
    let mut fixture = Fixture::new();
    let (old_head, chain) = batch(&mut fixture, 1);
    let group = json!({"headCommit": {"oid": GROUP}});
    fixture.forge.queue.push(1);
    fixture.forge.exact_pull = Some(open(&old_head, group.clone()));
    fixture.run(true).unwrap();

    fixture.forge.pulls.clear();
    fixture.forge.queue.clear();
    let head = fixture.pull(1, &[("src/repaired", "repair\n")]);
    bind(&fixture, 1, &head);
    fixture.forge.exact_pull = Some(open(&head, Value::Null));
    let tick = fixture.run(true).unwrap();
    assert_eq!(fixture.asked(), [1], "{tick}");

    fixture.forge.queue.push(1);
    let next_group = "c".repeat(40);
    fixture.forge.exact_pull = Some(open(&head, json!({"headCommit": {"oid": next_group}})));
    let tick = fixture.run(true).unwrap();
    assert_eq!(tick["pulls"][0]["queued"], true, "{tick}");
    let row: Value =
        serde_json::from_slice(&fs::read(chain.join("landing-queue.json")).unwrap()).unwrap();
    assert_eq!(row["reviewed_head"], head);
    assert_eq!(row["attempt"], 2);
    let ledger: Value =
        serde_json::from_slice(&fs::read(fixture.state("queued.json")).unwrap()).unwrap();
    assert_eq!(ledger[0]["head"], old_head);
    assert_eq!(ledger[0]["group"]["commit"], GROUP);
    assert_eq!(ledger[1]["head"], head);
    assert_eq!(ledger[1]["group"]["commit"], next_group);
}

#[test]
fn red_main_can_observe_an_existing_entry_and_reset_allows_only_its_head() {
    let mut fixture = Fixture::new();
    let (head, chain) = batch(&mut fixture, 1);
    fixture.forge.queue.push(1);
    fixture.forge.exact_pull = Some(open(&head, json!({"headCommit": {"oid": GROUP}})));
    fixture.main_state = State::Red { blocking: vec![] };
    let tick = fixture.run(true).unwrap();
    assert_eq!(refusals(&tick, 1), ["main-red"], "{tick}");
    assert_eq!(tick["pulls"][0]["in_queue"], true, "{tick}");
    assert!(fixture.asked().is_empty());
    let bytes = fs::read(chain.join("landing-queue.json")).unwrap();

    fixture.main_state = State::Green;
    fixture.forge.queue.clear();
    fixture.forge.exact_pull = Some(open(&head, Value::Null));
    let ledger = fixture.state("queued.json");
    fs::remove_file(&ledger).unwrap();
    assert_eq!(refusals(&fixture.run(true).unwrap(), 1), ["queued-before"]);
    save(
        &ledger,
        json!([{"pr": 1, "head": "b".repeat(40), "at": 1000, "state": "reset"}]),
    );
    assert_eq!(refusals(&fixture.run(true).unwrap(), 1), ["queued-before"]);
    save(
        &ledger,
        json!([{"pr": 1, "head": head, "at": 1000, "state": "reset"}]),
    );
    fixture.run(true).unwrap();
    assert_eq!(fixture.asked(), [1]);
    assert_eq!(fs::read(chain.join("landing-queue.json")).unwrap(), bytes);
}

#[test]
fn closed_claim_reconciliation_is_bounded_and_rotates() {
    let mut fixture = Fixture::new();
    let (_, chain) = batch(&mut fixture, 1);
    fixture.forge.pulls.clear();
    let landing: Value =
        serde_json::from_slice(&fs::read(chain.join("landing.json")).unwrap()).unwrap();
    for number in 2..=10 {
        let run = format!("run-closed{number}");
        let dir = run_dir(&fixture, &run).join("chain");
        fs::create_dir_all(&dir).unwrap();
        let mut claim = landing.clone();
        claim["number"] = json!(number);
        claim["writer_run_id"] = json!(run);
        save(&dir.join("landing.json"), claim);
    }
    let first = fixture.run(true).unwrap();
    let rows = first["pulls"].as_array().unwrap();
    assert_eq!(rows.len(), 8, "{first}");
    assert!(rows.iter().all(|row| row["merged"].is_null()));
    fixture.now += 60;
    let next = fixture.run(true).unwrap();
    assert_ne!(first["pulls"], next["pulls"]);
    assert!(fixture.asked().is_empty());
}

#[test]
fn the_tick_requires_the_native_seats_exact_whole_range_basis() {
    let mut fixture = Fixture::new();
    let (head, chain) = batch(&mut fixture, 1);
    fixture.forge.exact_pull = Some(open(&head, Value::Null));
    let seat_path = run_dir(&fixture, SEAT).join("record.json");
    let vote_path = chain.join("vote.json");
    let basis = json!({
        "head": head, "base": fixture.tip, "diff_base": fixture.tip,
        "upstream_floor": fixture.tip, "main": fixture.tip, "observed_main": fixture.tip,
        "mode": "current"
    });
    let native_seat = |basis: Value| {
        json!({
            "run_id": SEAT, "role": "review", "native_writer_run": WRITER, "head_sha": head,
            "review_base": basis, "status": "completed", "exit_code": 0, "host": "fixture",
            "served_family": "openai", "chosen_leg": {"id": "fixture-leg"},
            "rendered_review_answer": format!("FILES READ: src/batch.txt\nHEAD: {head}\nVERDICT: ACCEPT\n")
        })
    };

    for (field, value) in [
        ("diff_base", Value::Null),
        ("head", json!(fixture.tip)),
        ("base", json!(head)),
        ("diff_base", json!(head)),
    ] {
        let mut invalid = basis.clone();
        invalid[field] = value;
        change(vote_path.clone(), "basis", invalid.clone());
        save(&seat_path, native_seat(invalid));
        let tick = fixture.run(true).unwrap();
        assert_eq!(refusals(&tick, 1), ["handover"], "{field}: {tick}");
        assert!(fixture.asked().is_empty(), "{field}: {tick}");
    }

    change(vote_path, "basis", basis.clone());
    let mut stale = basis.clone();
    stale["head"] = json!(fixture.tip);
    save(&seat_path, native_seat(stale));
    let tick = fixture.run(true).unwrap();
    assert_eq!(refusals(&tick, 1), ["handover"], "{tick}");
    assert!(fixture.asked().is_empty(), "{tick}");

    save(&seat_path, native_seat(basis));
    let tick = fixture.run(true).unwrap();
    assert_eq!(fixture.asked(), [1], "{tick}");
    let receipts: Value =
        serde_json::from_slice(&fs::read(fixture.state("queued.json")).unwrap()).unwrap();
    assert_eq!(receipts[0]["pr"], 1);
    assert_eq!(receipts[0]["head"], head);
    assert_eq!(receipts[0]["state"], "sent");
}
