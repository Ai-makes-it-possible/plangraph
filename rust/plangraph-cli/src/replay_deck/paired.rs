//! The paired comparison of two arms.
use super::{passed, Arm, Receipt, Resolved};
use serde_json::{json, Value};

/// The two-sided exact McNemar probability of the discordant counts.
fn mcnemar(first: u32, second: u32) -> f64 {
    let n = first + second;
    let mut term = 0.5_f64.powi(n as i32);
    let mut tail = 0.0;
    for k in 0..=first.min(second) {
        tail += term;
        term *= f64::from(n - k) / f64::from(k + 1);
    }
    (2.0 * tail).min(1.0)
}

/// Paired counts for two arms, landed and held-out rows apart, and whether the run is acceptable.
pub fn report(
    rows: &[Resolved],
    arms: &[Arm],
    receipts: &[Receipt],
    missed_canaries: &[String],
    bound: f64,
) -> Value {
    let find = |row: &str, arm: &str| {
        receipts
            .iter()
            .find(|r| r.row == row && r.arm == arm && r.published)
    };
    let mut incomplete = Vec::new();
    // Per cohort: both pass, neither, only the first, only the second.
    let mut counts = [[0_u32; 4]; 2];
    for row in rows {
        let pair = match arms {
            [first, second] => find(&row.row.id, &first.name).zip(find(&row.row.id, &second.name)),
            _ => None,
        };
        let Some((first, second)) = pair else {
            incomplete.push(row.row.id.clone());
            continue;
        };
        let cell = match (passed(first), passed(second)) {
            (true, true) => 0,
            (false, false) => 1,
            (true, false) => 2,
            (false, true) => 3,
        };
        counts[usize::from(row.row.holdout)][cell] += 1;
    }
    let table = |[both, neither, first, second]: [u32; 4]| {
        json!({
            "pairs": both + neither + first + second, "both_pass": both, "both_fail": neither,
            "only_first": first, "only_second": second, "mcnemar_p": mcnemar(first, second),
        })
    };
    let identical = matches!(arms, [a, b] if a.inputs() == b.inputs());
    let discordant = counts.iter().map(|c| c[2] + c[3]).sum::<u32>();
    let pairs = counts.iter().flatten().sum::<u32>();
    let noisy = identical && f64::from(discordant) > bound * f64::from(pairs);
    json!({
        "arms": arms.iter().map(|arm| &arm.name).collect::<Vec<_>>(),
        "landed": table(counts[0]), "holdout": table(counts[1]),
        "identical_arms": identical, "incomplete": incomplete,
        "missed_canaries": missed_canaries,
        "accepted": arms.len() == 2 && incomplete.is_empty() && missed_canaries.is_empty() && !noisy,
    })
}
