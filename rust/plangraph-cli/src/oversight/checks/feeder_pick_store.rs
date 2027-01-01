//! Report scheduled pick-store coverage alongside the ordinary feeder shadow.
use super::{feeder_shadow, Context, Observation};
use crate::{
    feeder::{host_id, shadow::WINDOW_SECONDS, KnownNames},
    oversight::finding::{Severity, Signal},
};
use serde_json::{json, Value};

const PICK_STORE: &str = "pick-store";

/// Keep placement coverage and pick-store coverage independent, including simultaneous failures.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let mut observed = feeder_shadow::evaluate(ctx)?;
    let window = ctx.now.saturating_sub(WINDOW_SECONDS)..=ctx.now;
    let known = ctx.known_names().unwrap_or_else(|_| KnownNames::new());
    if let Ok(Some(samples)) = feeder_shadow::read(ctx.probe, ctx.home) {
        let mut recent = samples
            .iter()
            .filter(|row| window.contains(&row.at))
            .peekable();
        if recent.peek().is_some() {
            let faults: Vec<_> = recent
                .filter_map(|row| {
                    row.pick_state_error.as_ref().map(|reason|
                    json!({"host":host_id(&row.host, &known),"at":row.at,"reason":reason}))
                })
                .collect();
            if !faults.is_empty() {
                observed.signals.push(Signal::new(
                    PICK_STORE,
                    Severity::Warn,
                    "feeder pick store failed",
                ));
            }
            observed.data["pick_store_faults"] = json!(faults);
        }
    }
    observed.complete &= observed.data["pick_store_faults"].is_array();
    for signal in &mut observed.signals {
        signal.evidence = observed.data.clone();
    }
    Ok(observed)
}

/// Clear the pick-store finding only when recent samples show no pick-store faults.
pub(super) fn known_absences(data: &Value) -> Vec<&'static str> {
    let mut absent = feeder_shadow::known_absences(data);
    if data["pick_store_faults"]
        .as_array()
        .is_some_and(Vec::is_empty)
    {
        absent.push(PICK_STORE);
    }
    absent
}

/// A pick fault raises its own finding with or without ordinary source coverage.
#[cfg(test)]
#[test]
fn feeder_pick_fault_preserves_ordinary_placement_coverage() {
    use crate::oversight::{
        config::{Config, BUILTIN},
        probe_fake::FakeProbe,
    };
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    std::fs::create_dir(home.join("runs")).unwrap();
    let config = Config::parse(BUILTIN).unwrap();
    let check = config
        .check
        .iter()
        .find(|row| row.id == feeder_shadow::ID)
        .unwrap();
    let env = [("PLANGRAPH_SPAWN_STATE".into(), home.display().to_string())].into();
    for (outcome, compared) in [("proposed", true), ("unavailable", false)] {
        let rows = json!([{"host":"fixture","at":1000,"batches":[["demo:A"]],"idle_slots":0,
            "reason":"eligible","reason_code":"fixture","refusals":[],"outcome":outcome,
            "pick_state_error":"pick_store_invalid"}]);
        let mut probe = FakeProbe::default();
        probe.file(
            home.join(".local/state/plangraph/feeder/shadow.json"),
            7,
            1000,
            rows.to_string(),
        );
        let observed = super::evaluate(&Context {
            check,
            config: &config,
            probe: &probe,
            home,
            host: "fixture",
            env: &env,
            roles: &Default::default(),
            now: 1000,
            prior: Value::Null,
            heartbeat_age: None,
        })
        .unwrap();
        let has = |subject| {
            observed
                .signals
                .iter()
                .any(|signal| signal.subject == subject)
        };
        assert_eq!(
            observed.data["comparison_complete"], compared,
            "{:?}",
            observed.data
        );
        assert_eq!(has("coverage"), !compared);
        assert_eq!(has("disagreement"), compared);
        assert!(has(PICK_STORE));
        assert_eq!(
            observed.data["pick_store_faults"][0]["reason"],
            "pick_store_invalid"
        );
    }
}
