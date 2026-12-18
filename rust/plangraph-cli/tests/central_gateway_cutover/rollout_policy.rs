use super::{eligible, skip, Edge, Host, CONSOLE_META, GO, META, POLICY};
use std::fs;

/// Keep the pre-cutover policy available in shallow checkouts and test archives.
const PRIOR_POLICY: &str = r#"{
  "_source": "OPERATOR D-6550 (review priority and Claude quota guard), D-3198, D-2744/D-3084 (kimi never a seat), D-7190 (muse-ember required review seat; agy implement/orchestrate/review enabled)",
  "banned_families": ["kimi"],
  "off_families": [],
  "review_allowed_families": [],
  "_review_seat_admission_reason": "LE-SEAT-BURST-DRAINS-SMART-REVIEW-LEG: 15 parallel seats drained the hydrogen leg; the native spawner runs at most legs[leg] seats on a leg, queues the rest and moves on after queue_wait_seconds.",
  "review_seat_admission": {
    "legs": {"agy-gemini-4-hydrogen-high": 3, "opencode-go-muse-ember": 4, "opencode-go-subq-savant": 4},
    "queue_wait_seconds": 900,
    "poll_seconds": 15
  },
  "paused_harnesses": {
    "qodercli": {"allowed_roles": []},
    "agy": {"allowed_roles": ["implement", "orchestrate", "review", "research"]}
  }
}
"#;

/// Read the same host's review route under the previous policy before installing the candidate.
pub(super) fn check_prior(host: &Host) {
    fs::write(&host.policy, PRIOR_POLICY).unwrap();
    let (route, unreachable) = host.route("review", None);
    assert!(!unreachable && eligible(&route, GO));
    for id in [CONSOLE_META, META] {
        let reason = skip(&route, id);
        assert!(eligible(&route, id) || reason != "no skip", "{id}");
        assert_ne!(reason, "opencode_tools_denied", "{id}");
    }
    fs::write(&host.policy, POLICY).unwrap();
}

/// Verify the candidate policy and endpoint on the host being cut over or restored.
pub(super) fn check_candidate(host: &Host, edge: &Edge) {
    let (route, unreachable) = host.route("review", None);
    assert!(!unreachable && eligible(&route, GO));
    for id in [CONSOLE_META, META] {
        assert_eq!(skip(&route, id), "opencode_tools_denied", "{id}");
        let refusal = host.launch(id);
        assert_eq!(refusal.status.code(), Some(2), "{id}");
        assert!(refusal.stdout.is_empty(), "{id}");
    }
    host.check_child(edge);
}
