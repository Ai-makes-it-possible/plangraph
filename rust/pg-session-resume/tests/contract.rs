mod common;

use common::{rig, write, Fake, HEAD};
use pg_session_resume::engine::reap_idle;
use serde_json::json;

/// A malformed latest status HEAD cancels the earlier review authorization.
#[test]
fn malformed_latest_head_authorizes_nothing() {
    let r = rig("writer", json!({}));
    write(
        &r,
        "lane-a.status",
        &format!("HEAD: {HEAD}\nHEAD: invalid\n"),
    );
    write(&r, "lane-a.findings.0000000001.head", &format!("{HEAD}\n"));
    write(&r, "lane-a.findings.0000000001.txt", "Fix the bug");
    let mut host = Fake::new(3000);
    host.activity = Some(1000);
    assert_eq!(reap_idle(&mut host, &r.cfg), 0);
    assert!(host
        .lines
        .iter()
        .any(|line| line.contains("why=lane-head-invalid")));
    assert!(!host
        .lines
        .iter()
        .any(|line| line.contains("why=pending-findings")));
}
