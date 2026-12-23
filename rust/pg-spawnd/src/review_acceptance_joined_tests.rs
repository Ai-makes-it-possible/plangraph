use super::*;
use pg_worker_core::review_split::{ReviewManifest, ReviewPart};

/// The receipt lists an attempt that gave no vote. The accepted runs are the two that voted.
#[test]
fn a_joined_receipt_with_a_voteless_attempt_still_accepts_the_head() {
    let head = "a".repeat(40);
    let manifest = ReviewManifest {
        criteria_digest: String::new(),
        base: "b".repeat(40),
        head: head.clone(),
        parts: [None, Some("integration".to_owned())]
            .into_iter()
            .map(|name| ReviewPart {
                name,
                dependency_digest: String::new(),
                paths: vec![],
                hunks: vec![],
                changed_lines: 1,
                file_count: 1,
                digest: "patch".into(),
            })
            .collect(),
    };
    let ids: Vec<_> = (1..4).map(|n| format!("run-{n:032x}")).collect();
    let seat = |id: &str, index: usize, status: &str| {
        json!({"run_id":id,"role":"review","status":status,"exit_code":i32::from(status != "completed"),
            "head_sha":head,"served_family":"muse","served_model":"fixture",
            "witness_kind":"response-side-gateway-call-log",
            "chosen_leg":{"id":"opencode-go-muse-ember","family":"muse"},
            "review_group":{"index":index,"head":head,"manifest_digest":manifest.digest(),
                "patch_digest":"patch"},
            "stdout_tail":format!("HEAD: {head}\nFILES READ: a.rs\nTEST-GAMING: no\nVERDICT: PASS\n")})
    };
    let proof = json!({"manifest":manifest,"manifest_digest":manifest.digest(),
        "seats":[seat(&ids[0], 1, "completed"), seat(&ids[1], 2, "completed"),
            seat(&ids[2], 1, "failed")]});
    let terminal = |id: &str| {
        json!({"run_id":id,"role":"review","status":"completed","started":100,"ended":3000,
            "review_activity":true,
            "review_terminal":{"head":head,"leg":"opencode-go-muse-ember"}})
    };
    let fleet = json!({"coverage":{"scope":"fleet","complete":true},
    "keeper_seats":[], "head_acceptances":[], "runs":[
        terminal(&ids[0]), terminal(&ids[1]),
        {"run_id":"run-active","role":"review","status":"running","started":7000,
         "review_activity":true},
        {"run_id":"run-writer","role":"implement","native_review_rounds":[
            {"head":head,"verdict":"ACCEPT","review_parts_receipt":proof,
             "head_acceptance":{"head":head,"accepted_at":4000,"seat_runs":[ids[0], ids[1]]}}
        ]}
    ]});
    assert_eq!(fleet_report(&[], &fleet, 0, 10_000)["alerts"], json!([]));
}
