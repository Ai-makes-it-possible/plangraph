//! The spec claim gate's decisions over a real Git history; the Store wrappers are tested beside
//! their binding in `claim/spec_gate/tests.rs`.
#[path = "spec_gate_support/mod.rs"]
mod support;

use plangraph_cli::keeper_policy::project_spec_gate::store::{
    self, Claimed, Held, Judged, Lane, Ledger, MemLedger,
};
use plangraph_cli::keeper_policy::project_spec_gate::Tree;
use serde_json::json;
use support::Repo;

fn request<'a>(holder: &'a str, batch: &'a [String], lapsed: bool) -> store::Request<'a> {
    store::Request {
        holder,
        batch,
        lapsed,
        ran: false,
    }
}

#[test]
fn define_and_claim_use_protected_current_spec() {
    let repo = Repo::new();
    repo.spec("READY", &["src/ready.rs"]);
    // Working-tree text is not on main.
    repo.write("docs/specs/NEW.md", "# NEW\n");
    let tree = repo.tree();
    let ledger = MemLedger::default();
    let keys = ["plangraph:NEW".to_owned()];
    let claim = |key: &str| {
        store::claim(
            &ledger,
            Ok(&Judged::read(tree.clone(), key)),
            key,
            &request("lead", &keys, false),
            100.0,
        )
        .unwrap()
    };
    let refused = claim("plangraph:NEW");
    assert_eq!(refused.code, Some("needs_spec"));
    assert!(refused.detail.contains("docs/specs/NEW.md is not on main"));
    assert_eq!(ledger.list("due").unwrap()[0].0, "plangraph:NEW");
    assert_eq!(claim("plangraph:READY").code, None);

    // A claim to write the spec is its own lease and covers only the three spec files.
    store::reserve(&ledger, &keys, "run-1", "worker", 100.0).unwrap();
    assert_eq!(
        store::lease(&ledger, "plangraph:NEW", "worker", "run-1", 100.0).unwrap(),
        [
            "docs/specs/NEW.md",
            "docs/specs/NEW.card.yaml",
            "docs/specs/NEW.tree.tsv"
        ]
    );
    // Neither another run nor another principal naming the run gets the lease.
    assert!(store::lease(&ledger, "plangraph:NEW", "other", "run-2", 101.0).is_err());
    assert!(store::lease(&ledger, "plangraph:NEW", "other", "run-1", 101.0).is_err());
    let retry = store::reserve(&ledger, &keys, "run-2", "other", 101.0).unwrap();
    assert!(retry.owned.is_empty(), "a concurrent retry joins the run");
    assert_eq!(retry.joined["plangraph:NEW"], "run-1");

    assert!(store::enforced(&json!({}), "plangraph"));
    assert!(!store::enforced(&json!({}), "demo"));
    assert!(store::enforced(&json!({"demo":"enforce"}), "demo"));
    let unreadable = store::check(
        &ledger,
        Err("unreadable"),
        "plangraph:READY",
        100.0 + 90_000.0,
        false,
    );
    assert_eq!(unreadable.unwrap().code, Some("spec_gate_unavailable"));
}

#[test]
fn moved_and_missing_files_are_named_and_a_confirmation_outlives_other_code_movement() {
    let repo = Repo::new();
    repo.spec("MOVE", &["src/kept.rs", "src/gone.rs", "src/later.rs"]);
    let ledger = MemLedger::default();
    let key = "plangraph:MOVE";
    let check = |tree: &Tree, now: f64| {
        let judged = Judged::read(tree.clone(), key);
        store::check(&ledger, Ok(&judged), key, now, true).unwrap()
    };
    assert_eq!(check(&repo.tree(), 0.0).code, None);
    repo.write("src/kept.rs", "changed");
    repo.commit("move code");
    let tree = repo.tree();
    assert_eq!(check(&tree, 3600.0).detail, "confirmed");
    let expired = check(&tree, 86_401.0);
    assert_eq!(expired.code, Some("spec_stale"));
    assert_eq!(expired.detail, "spec_moved; changed: src/kept.rs");

    // Within a new window a changed spec blob or a vanished declared path invalidates at once.
    repo.spec("MOVE", &["src/kept.rs", "src/gone.rs"]);
    assert_eq!(check(&repo.tree(), 90_000.0).code, None);
    repo.git(&["mv", "src/gone.rs", "src/renamed.rs"]);
    repo.commit("rename");
    let gone = check(&repo.tree(), 90_001.0);
    assert_eq!(gone.code, Some("spec_stale"));
    assert!(
        gone.detail
            .contains("missing: src/gone.rs -> src/renamed.rs"),
        "{gone:?}"
    );

    repo.spec("MOVE", &["src/kept.rs"]);
    assert_eq!(check(&repo.tree(), 90_002.0).code, None);
    repo.write("docs/specs/MOVE.tree.tsv", "old form\n");
    repo.commit("old tree");
    assert!(check(&repo.tree(), 90_003.0)
        .detail
        .starts_with("spec_tree_incomplete"));

    // A new blob in any of the three slots ends a live confirmation at once.
    for (round, slot) in ["md", "card.yaml", "tree.tsv"].into_iter().enumerate() {
        let start = 100_000.0 + round as f64 * 10_000.0;
        repo.spec("MOVE", &["src/kept.rs"]);
        assert_eq!(check(&repo.tree(), start).code, None);
        repo.write("src/kept.rs", slot);
        repo.commit("move code again");
        assert_eq!(check(&repo.tree(), start + 1.0).detail, "confirmed");
        let path = format!("docs/specs/MOVE.{slot}");
        let text = repo.tree().text(&path).unwrap().unwrap();
        repo.write(&path, &format!("{text}\n"));
        repo.commit("new blob");
        assert_eq!(check(&repo.tree(), start + 2.0).code, Some("spec_stale"));
    }
}

#[test]
fn shared_files_stay_current_and_an_unknown_base_is_named() {
    let repo = Repo::new();
    repo.spec("SHARED", &["src/a.rs", "docs/a.md", "src/lib.rs"]);
    repo.write("docs/a.md", "changed");
    repo.write("src/lib.rs", "changed");
    repo.commit("touch shared files");
    let ledger = MemLedger::default();
    let check = || {
        let key = "plangraph:SHARED";
        let judged = Judged::read(repo.tree(), key);
        store::check(&ledger, Ok(&judged), key, 0.0, false).unwrap()
    };
    assert_eq!(check().code, None);
    let spec = repo.tree().text("docs/specs/SHARED.md").unwrap().unwrap();
    let base = spec
        .lines()
        .find(|line| line.starts_with("- base commit. "))
        .unwrap();
    repo.write(
        "docs/specs/SHARED.md",
        &spec.replace(base, &format!("- base commit. {}", "f".repeat(40))),
    );
    repo.commit("unknown base");
    let found = check();
    assert_eq!(found.code, Some("spec_stale"));
    assert_eq!(found.detail, "spec_base_unavailable");
}

#[test]
fn ready_and_counts_report_spec_findings_without_revoking_leases() {
    let repo = Repo::new();
    for id in ["A", "B", "STALE", "LOST", "LIVE"] {
        repo.spec(id, &[&format!("src/{id}.rs")]);
    }
    repo.write("src/STALE.rs", "changed");
    repo.git(&["rm", "-q", "src/LOST.rs"]);
    repo.commit("move and remove");
    let ledger = MemLedger::default();
    let started = Claimed {
        holder: "lead".into(),
        epoch: 4,
        batch: vec!["plangraph:LIVE".into()],
        started: true,
    };
    let live = [("plangraph:LIVE".to_owned(), started)];
    assert!(store::cutover(&ledger, &live).unwrap());
    assert!(!store::cutover(&ledger, &[]).unwrap());

    let tree = repo.tree();
    let judged = |key: &str| Judged::read(tree.clone(), key);
    let lane = |key: &'static str, live| Lane {
        key,
        project: "plangraph",
        live,
        judged: Ok(judged(key)),
        refreshable: key == "plangraph:STALE",
    };
    let lanes = [
        lane("plangraph:A", false),
        lane("plangraph:B", false),
        lane("plangraph:STALE", false),
        lane("plangraph:LOST", false),
        lane("plangraph:NONE", false),
        lane("plangraph:LIVE", true),
    ];
    // Only the run's own principal releases it, and Keeper times the receipted five-key run.
    let five = ["A", "B", "C", "D", "E"].map(|id| format!("plangraph:{id}"));
    store::reserve(&ledger, &five, "five", "lead", 0.0).unwrap();
    ledger
        .put("receipt", "plangraph:A", &json!({"run":"five"}))
        .unwrap();
    store::release(&ledger, "five", "other", 1.0).unwrap();
    assert_eq!(ledger.list("refresh").unwrap().len(), 5);
    store::release(&ledger, "five", "lead", 1.234).unwrap();
    assert!(ledger.list("refresh").unwrap().is_empty());
    let report = |lanes: &[Lane]| store::counts(&ledger, lanes, 10.0).unwrap();
    let counts = &report(&lanes)["plangraph"];
    assert_eq!(
        (
            counts.claimable_before,
            counts.claimable_after,
            counts.refreshable_stale
        ),
        (5, 2, 1)
    );
    assert_eq!((counts.needs_spec, counts.spec_stale), (1, 2));
    // Two of five cannot be solved by the automation: strictly above one third.
    assert_eq!((counts.loss, counts.stop), (2, true));
    // Exactly one third does not stop.
    let third = [
        lane("plangraph:A", false),
        lane("plangraph:B", false),
        lane("plangraph:NONE", false),
    ];
    assert!(!report(&third)["plangraph"].stop);
    assert!(ledger.list("confirmation").unwrap().is_empty());
    assert_eq!(
        ledger.get("timing", "five_key_refresh").unwrap(),
        Some(json!({"elapsed_ms":1234}))
    );

    // A started claim keeps launching, for its holder or the holder's delegate only.
    let launch = |asker| {
        let held = Held {
            epoch: 4,
            holder: "lead",
            delegate: Some("spawner"),
            asker,
        };
        let key = "plangraph:LIVE";
        store::launch(&ledger, Ok(&judged(key)), key, Some(&held), false, 10.0e6)
            .unwrap()
            .detail
    };
    assert_eq!(launch("lead"), "started");
    assert_eq!(launch("spawner"), "started");
    assert_ne!(launch("other"), "started");

    // The same holder recovers only a lapsed lease of the same batch.
    let batch = ["plangraph:LIVE".to_owned()];
    let continues = |holder, lapsed| {
        store::continues(&ledger, "plangraph:LIVE", &request(holder, &batch, lapsed)).unwrap()
    };
    assert!(continues("lead", true));
    assert!(!continues("lead", false));
    assert!(!continues("other", true));
    let own = ["plangraph:A".to_owned()];
    store::record_claim(
        &ledger,
        "plangraph:A",
        &request("lead", &own, false),
        1,
        false,
    )
    .unwrap();
    assert!(
        !store::continues(&ledger, "plangraph:A", &request("lead", &own, true)).unwrap(),
        "a claim that never started does not continue"
    );
    let ran = |batch| store::Request {
        ran: true,
        ..request("lead", batch, true)
    };
    assert!(
        store::continues(&ledger, "plangraph:A", &ran(&own)).unwrap(),
        "run evidence marks the claim started"
    );
    let wider = ["plangraph:A".to_owned(), "plangraph:B".to_owned()];
    assert!(!store::continues(&ledger, "plangraph:A", &ran(&wider)).unwrap());
}
