use super::*;

const REPO: &str = "example/fixture";
const STAMP: &str = "2026-11-21T12:00:00Z";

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
    )
    .unwrap();

    for _ in 0..24 {
        let tick = Instant::now();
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
        )
        .unwrap();
        assert!(tick.elapsed() < Duration::from_secs(20));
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
