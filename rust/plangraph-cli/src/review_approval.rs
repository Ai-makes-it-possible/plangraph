//! Render the text approval read by the landing gate.
use super::SeatOutcome;
use pg_worker_core::review_split::SeatVerdict;

/// Format a landing approval after the caller has accepted the review outcomes.
pub fn format_approval(
    base_sha: &str,
    head_sha: &str,
    item: Option<&str>,
    families: &[String],
    outcomes: &[SeatOutcome],
) -> String {
    let mut lines = vec![
        format!("ITEM: {}", item.unwrap_or("none")),
        format!("BASE: {base_sha}"),
        format!("WRITER_FAMILIES: {}", families.join(",")),
    ];
    for s in outcomes {
        let v_str = s.verdict.map(SeatVerdict::as_str).unwrap_or("MISSING");
        lines.push(format!(
            "SEAT {}/{} run={} status={} exit={} leg={} family={} verdict={} test_gaming={} harness={} files_read={:?} paths={}",
            s.index,
            s.total,
            s.run_id,
            s.status,
            s.exit_code,
            s.leg,
            s.family,
            v_str,
            s.test_gaming.as_str(),
            s.harness,
            s.files_read.as_deref().unwrap_or("none"),
            s.paths_summary
        ));
    }
    lines.push(format!("HEAD: {head_sha}"));
    lines.push("VERDICT: PASS".to_owned());
    lines.push(String::new());
    lines.join("\n")
}
