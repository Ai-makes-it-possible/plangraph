//! The computed GO requires the keeper report parity job in every full tier.
use super::go_verify::verify;
use super::go_verify_tests::{green, pins};

#[test]
fn landing_requires_selected_postgres_job() {
    let pins = pins();
    let name = "Keeper report parity on PostgreSQL";
    for tier in ["self", "hosted"] {
        let mut evidence = green();
        evidence.ci.tier = tier.into();
        evidence.ci.jobs = pins.matrix.tiers[tier]
            .keys()
            .map(|job| super::go_verify::GoJob {
                name: job.clone(),
                conclusion: Some("success".into()),
                attempt: evidence.ci.attempt,
            })
            .collect();
        assert!(verify(&evidence, &pins).is_empty(), "{tier}");
        for red in ["failure", "skipped"] {
            let mut case = evidence.clone();
            case.ci
                .jobs
                .iter_mut()
                .find(|job| job.name == name)
                .unwrap_or_else(|| panic!("{name} is not in tier {tier}"))
                .conclusion = Some(red.into());
            let refusals = verify(&case, &pins);
            assert_eq!(
                (refusals[0].code, refusals[0].detail.as_str()),
                ("job_not_green", name)
            );
        }
        evidence.ci.jobs.retain(|job| job.name != name);
        let refusals = verify(&evidence, &pins);
        assert_eq!(
            (refusals[0].code, refusals[0].detail.as_str()),
            ("job_missing", name)
        );
    }
}
