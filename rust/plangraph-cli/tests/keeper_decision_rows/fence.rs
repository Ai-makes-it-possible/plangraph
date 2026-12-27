//! Race a claimed close against a replacement import with the same ledger sequence.
use super::*;
use std::time::{Duration, Instant};

/// Publish a replacement receipt between the close's proof read and its commit attempt.
pub(super) fn receipt_moves_without_a_row() {
    let log = format!("{HEADER}| D-1700 | demo | CLOSE demo:A | router | fixture |\n");
    let (root, head) = log_repo(log.as_bytes());
    let bin = root.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let hold = root.path().join("hold");
    let held = root.path().join("held");
    let git =
        pg_worker_core::env_check::find_cli("git", std::env::var_os("PATH").as_deref()).unwrap();
    pg_worker_core::executable_test_support::write_private_executable(
        bin.join("git"),
        format!("#!/bin/sh\ncase \" $* \" in\n*' log '*) if mv '{hold}' '{held}' 2>/dev/null; then\n  i=0\n  while [ -e '{held}' ] && [ \"$i\" -lt 250 ]; do sleep .02; i=$((i+1)); done\nfi;;\nesac\nexec '{git}' \"$@\"\n",
            hold = hold.display(), held = held.display(), git = git.display()),
    );
    let Some(result) = prepared_ledger(
        root.path(),
        "keeper",
        Some((&head, &log)),
        Some(bin),
        |_| {},
    ) else {
        return;
    };
    let mut keeper = result.unwrap();
    claim_with_decision(&keeper, "A", "D-1700");
    let before = keeper.json("decision_document?head=1", None);
    assert_eq!(before["seq"], 0);
    let protected = protect(root.path(), HEADER);
    let post = keeper.poster();
    fs::write(hold, "").unwrap();
    let request = std::thread::spawn(move || {
        post(
            "close_on_decision",
            json!({"key":"demo:A","decision_ref":"D-1700"}),
        )
    });
    let deadline = Instant::now() + Duration::from_secs(4);
    while !held.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        held.exists(),
        "close never reached the Git floor after reading its proof"
    );

    // Install the replacement seen by a separate writer while the close has no write transaction.
    // The protected Git fixture contains these exact bytes and the ledger sequence stays at zero.
    let mut transaction = keeper.admin.transaction().unwrap();
    let id: i64 = transaction
        .query_one(
            "INSERT INTO decision_imports
        (commit_sha,blob_sha256,line_count,next_id,imported_by,highest_seq)
        VALUES ($1,$2,2,9001,'fixture-router',0) RETURNING id",
            &[&protected, &hash(HEADER)],
        )
        .unwrap()
        .get(0);
    for (no, line) in (1i64..).zip(HEADER.split_inclusive('\n')) {
        transaction
            .execute(
                "INSERT INTO decision_import_lines VALUES ($1,$2,$3)",
                &[&id, &no, &line],
            )
            .unwrap();
    }
    transaction.commit().unwrap();
    fs::remove_file(held).unwrap();
    let (code, reply) = request.join().unwrap();
    assert!((400..500).contains(&code), "{reply}");
    assert!(
        reply["msg"]
            .as_str()
            .unwrap()
            .contains("decision row missing"),
        "{reply}"
    );
    let after = keeper.json("decision_document?head=1", None);
    assert_eq!(after["seq"], before["seq"]);
    assert_eq!(after["import_id"], id);
    assert_eq!(
        keeper
            .admin
            .query_one(
                "SELECT count(*) FROM events WHERE type='closed_on_decision'",
                &[]
            )
            .unwrap()
            .get::<_, i64>(0),
        0
    );
    assert_eq!(
        keeper
            .admin
            .query_one("SELECT state FROM items WHERE key='demo:A'", &[])
            .unwrap()
            .get::<_, String>(0),
        "claimed"
    );
}
