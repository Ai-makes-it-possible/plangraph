use super::quota::{project, Sample};
use crate::oversight::finding::Severity;

#[test]
fn runway_below_reset_fires() {
    let first = Sample {
        at: 10_000,
        used: 20.0,
        reset: 31_600,
        cohort: vec!["a".into()],
    };
    let latest = Sample {
        at: 20_800,
        used: 80.0,
        ..first.clone()
    };
    let finding = project("codex", "5h", &[first, latest], 20_800).unwrap();
    assert_eq!(finding.severity, Severity::Urgent);
    assert_eq!(finding.evidence["runway_hours"], 1.0);
}
