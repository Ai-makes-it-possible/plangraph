use super::*;

const REPO: &str = "example/fixture";
const STAMP: &str = "2026-11-21T12:00:00Z";

/// Exercise the production Forge request and bind its branch to the exact landing receipt.
#[cfg(unix)]
#[test]
fn telemetry_queue_query_carries_branch_to_receipt() {
    use pg_worker_core::{
        executable_test_support::write_executable, resource_history::harness::branch_tag,
    };

    let root = tempfile::tempdir().unwrap();
    let gh = root.path().join("gh");
    let landed = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let head = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let first_attempt = "codex/batch-fixture-first";
    let landed_attempt = "codex/batch-fixture-second/fixture/private";
    let matching = json!({
        "number":17,"mergedAt":STAMP,"baseRefName":"main","baseRepository":{"nameWithOwner":REPO},
        "mergeCommit":{"oid":landed},"headRefOid":head,"headRefName":landed_attempt,
        "headRepository":{"nameWithOwner":"Example/Fixture"},"commits":{"totalCount":1}
    });
    let mut other = matching.clone();
    other["number"] = json!(16);
    other["headRefName"] = json!(first_attempt);
    other["headRefOid"] = json!("cccccccccccccccccccccccccccccccccccccccc");
    other["mergeCommit"]["oid"] = json!("dddddddddddddddddddddddddddddddddddddddd");
    let at = timestamp(STAMP).unwrap();
    let arrival = Arrival {
        sha: landed.into(),
        at,
        commits: 1,
        members: vec![(
            landed.into(),
            vec!["eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee".into()],
        )],
        items: vec!["example:ITEM".into()],
        parts: None,
        part_heads: None,
    };
    let lookup = |nodes: Vec<Value>| {
        let response = json!({"data":{"repository":{
            "nameWithOwner":REPO,"defaultBranchRef":{"name":"main"},
            "c0":{"oid":landed,"associatedPullRequests":{
                "totalCount":nodes.len(),"pageInfo":{"hasNextPage":false},"nodes":nodes
            }}
        }}});
        write_executable(
            &gh,
            &format!(
                "#!/bin/sh\n[ \"$*\" = 'api graphql --input -' ] || exit 1\nbody=$(cat)\ncase \"$body\" in\n  *'headRefName headRepository {{ nameWithOwner }}'*) ;;\n  *) exit 1 ;;\nesac\nprintf '%s\\n' '{response}'\n"
            ),
        );
        let (answers, failures) = telemetry_associations(
            &gh,
            REPO,
            &[landed],
            0,
            Instant::now() + Duration::from_secs(5),
        );
        let mut rows = observations(
            REPO,
            "example",
            std::slice::from_ref(&arrival),
            &[],
            &answers,
        );
        assert_eq!(rows.len(), 1);
        (rows.pop().unwrap().membership, failures)
    };
    let (receipt, failures) = lookup(vec![other.clone(), matching.clone()]);
    assert!(failures.is_empty(), "production branch query: {failures:?}");
    let mut receipt = receipt.unwrap();
    let part = &receipt["parts"][0];
    assert_eq!(part["pr"], 17);
    assert_eq!(part["head"], head);
    let branch = part["source_receipt"]["head_branch"].as_str().unwrap();
    assert_eq!(branch, landed_attempt);
    let landed_tag = branch_tag(branch).unwrap();
    let attempts = [
        branch_tag(first_attempt).unwrap(),
        branch_tag(landed_attempt).unwrap(),
    ];
    assert_eq!(attempts.iter().position(|tag| tag == &landed_tag), Some(1));
    branch::omit(&mut receipt);
    assert!(!canonical(&receipt).contains(landed_attempt));

    for (field, value) in [
        ("headRefName", Value::Null),
        ("headRefName", json!("codex/batch-fixture//invalid")),
        ("headRefName", json!("unrelated-branch")),
        ("headRepository", Value::Null),
        ("headRepository", json!({"nameWithOwner":"fork/fixture"})),
    ] {
        let mut optional = matching.clone();
        optional[field] = value;
        let (actual, failures) = lookup(vec![other.clone(), optional]);
        assert!(failures.is_empty(), "{field}: {failures:?}");
        assert_eq!(actual.unwrap(), receipt, "{field}");
    }

    other["mergeCommit"]["oid"] = json!(landed);
    let (actual, failures) = lookup(vec![other, matching]);
    assert_eq!(actual, Err("queue_association_unavailable"));
    assert_eq!(failures, BTreeSet::from(["bad_answer"]));
}

/// Give the retry queue one permanent failure alongside 400 recoverable associations.
#[test]
fn telemetry_backlog_drains_in_a_day_with_one_permanent_failure() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE landing(repo,landed_sha,parts,PRIMARY KEY(repo,landed_sha))")
        .unwrap();
    let at = timestamp(STAMP).unwrap();
    let arrivals: Vec<_> = (0..=400)
        .map(|index| Arrival {
            sha: format!("{index:040x}"),
            at,
            commits: 1,
            members: Vec::new(),
            items: Vec::new(),
            parts: None,
            part_heads: None,
        })
        .collect();
    let bad = &arrivals[0].sha;
    let empty = BTreeMap::new();
    store(
        &db,
        REPO,
        &observations(REPO, "example", &arrivals, &[], &empty),
        &[],
    )
    .unwrap();

    for _ in 0..24 {
        let selected = pending(&db, REPO).unwrap();
        if selected.as_slice() == std::slice::from_ref(bad) {
            break;
        }
        assert!(selected.len() <= 100);
        let retries: Vec<_> = arrivals
            .iter()
            .filter(|arrival| selected.contains(&arrival.sha))
            .map(|arrival| Arrival {
                sha: arrival.sha.clone(),
                at,
                commits: 1,
                members: Vec::new(),
                items: Vec::new(),
                parts: None,
                part_heads: None,
            })
            .collect();
        let answers = selected
            .iter()
            .filter(|sha| *sha != bad)
            .map(|sha| {
                let number = u64::from_str_radix(sha, 16).unwrap();
                (
                    sha.clone(),
                    json!({"number":number, "merged_at":STAMP,
                "opened_at":STAMP, "ready_at":STAMP,"head":{"sha":sha}}),
                )
            })
            .collect();
        store(
            &db,
            REPO,
            &observations(REPO, "example", &[], &retries, &answers),
            &selected,
        )
        .unwrap();
    }
    assert_eq!(
        pending(&db, REPO).unwrap().as_slice(),
        std::slice::from_ref(bad)
    );
    let count: usize = db
        .query_row("SELECT count(*) FROM throughput_pr_time", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(count, 400);
}

/// A rollback can keep inserting gap rows with the previous four-value statement.
#[test]
fn telemetry_gap_schema_accepts_previous_release_insert() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE landing(repo,landed_sha,parts,PRIMARY KEY(repo,landed_sha))")
        .unwrap();
    db.execute_batch(
        "CREATE TABLE throughput_landing_membership_gap(
             repo,landed_sha,observed_at,reason,attempted,PRIMARY KEY(repo,landed_sha));
         INSERT INTO throughput_landing_membership_gap VALUES(
             'Example/Fixture','staged-sha',0,'queue_association_unavailable',42);",
    )
    .unwrap();
    store(&db, REPO, &[], &[]).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT attempted FROM throughput_landing_lookup_attempt",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        42
    );
    db.execute(
        "INSERT INTO throughput_landing_membership_gap VALUES(?1,?2,?3,?4)",
        params![REPO, "old-sha", 1, "queue_association_unavailable"],
    )
    .unwrap();
    assert_eq!(pending(&db, REPO).unwrap(), ["old-sha", "staged-sha"]);
}

/// A mixed-case recorded train must never acquire a single-part forge envelope.
#[test]
fn telemetry_mixed_case_train_retains_multi_part_membership() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE landing(repo,landed_sha,parts,PRIMARY KEY(repo,landed_sha));
         INSERT INTO landing VALUES('Former/Repo','train','[{},{}]');",
    )
    .unwrap();
    store(
        &db,
        "former/repo",
        &[Observation {
            sha: "train".into(),
            at: 1,
            membership: Ok(json!({"landed_at":1,"part_count":1})),
            times: None,
        }],
        &[],
    )
    .unwrap();
    let reason: String = db
        .query_row(
            "SELECT reason FROM throughput_landing_membership_gap",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(reason, "membership_unknown");
}

/// Selected missing objects rotate out, even when no forge observation could be made.
#[test]
fn telemetry_retry_order_rotates_missing_objects() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE landing(repo,landed_sha,parts,PRIMARY KEY(repo,landed_sha))")
        .unwrap();
    store(&db, REPO, &[], &[]).unwrap();
    for index in 0..=100 {
        db.execute(
            "INSERT INTO throughput_landing_membership_gap VALUES(?1,?2,?3,'queue_association_unavailable')",
            params![REPO, format!("{index:040x}"), index],
        ).unwrap();
    }
    let first = pending(&db, REPO).unwrap();
    assert_eq!(first[0], format!("{:040x}", 0));
    assert!(!first.contains(&format!("{:040x}", 100)));
    store(&db, REPO, &[], &first).unwrap();
    let second = pending(&db, REPO).unwrap();
    assert_eq!(second[0], format!("{:040x}", 100));
}

/// Branch enrichment on a verified replay preserves the legacy receipt and its digest.
#[test]
fn telemetry_enriches_an_equivalent_landing_without_rewriting_its_receipt() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE landing(repo,landed_sha,parts,PRIMARY KEY(repo,landed_sha))")
        .unwrap();
    let receipt = json!({
        "source":"protected_queue","landed_at":100,"repo":REPO,
        "parts":[{"pr":17,"head":"1111111111111111111111111111111111111111",
                  "source_receipt":{"number":17,"commit_count":1}}]
    });
    let observation = |membership| Observation {
        sha: "landed".into(),
        at: 100,
        membership: Ok(membership),
        times: None,
    };
    store(&db, REPO, &[observation(receipt.clone())], &[]).unwrap();
    let stored = || {
        db.query_row(
            "SELECT envelope,digest FROM throughput_landing_membership",
            [],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .unwrap()
    };
    let before = stored();
    let mut replay = receipt;
    replay["parts"][0]["source_receipt"]["head_branch"] = json!("fixture-branch");
    store(&db, REPO, &[observation(replay)], &[]).unwrap();
    assert_eq!(stored(), before);
    let gaps: u64 = db
        .query_row(
            "SELECT count(*) FROM throughput_landing_membership_gap",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(gaps, 0);
    let branch: String = db
        .query_row(
            "SELECT branch FROM throughput_landing_branch WHERE pr=17",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(branch, "fixture-branch");
}
