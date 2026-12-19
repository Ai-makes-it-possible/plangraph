//! Project fresh route rows and compare them with saved launch bindings.

use crate::{
    dispatch_transport,
    errors::{RefusalKind, ToolError},
    placement::Args,
};
use pg_worker_core::routing_policy::{
    project_candidates, CandidateSkip, LegTransportFacts, GATEWAY_TRANSPORT_DISABLED,
};
use serde_json::{json, Value};
use std::{collections::BTreeSet, path::Path};

/// A route that lost every candidate to the transport projection.
pub(crate) const NO_ELIGIBLE_LEG: &str = "no eligible routing leg";

/// Decode the execution identity and disable interval in one route row.
fn facts(row: &Value, role: &str) -> Option<LegTransportFacts> {
    let roles = row["roles"].as_array().map_or_else(
        || vec![role],
        |roles| roles.iter().filter_map(Value::as_str).collect(),
    );
    Some(
        LegTransportFacts::new(
            row["id"].as_str()?,
            row["harness"].as_str().unwrap_or_default(),
            row["executable"].as_str().unwrap_or_default(),
            row["provider_id"].as_str(),
            row["model"].as_str().unwrap_or_default(),
            &roles,
        )
        .with_disable(row["disabled"].as_str(), row["expires"].as_f64()),
    )
}

/// Read candidate bindings, including a separately supplied first row.
fn rows(plan: &Value) -> impl Iterator<Item = &Value> {
    let legs = plan["legs"].as_array().map_or(&[][..], Vec::as_slice);
    let first = plan
        .get("first_leg")
        .filter(|row| row.is_object() && !legs.contains(row));
    first.into_iter().chain(legs)
}

/// Store a reason once per leg, preferring current binding evidence.
fn add_skips(plan: &mut Value, denied: &[CandidateSkip]) {
    if denied.is_empty() {
        return;
    }
    if !plan["skipped"].is_array() {
        plan["skipped"] = json!([]);
    }
    let skipped = plan["skipped"].as_array_mut().unwrap();
    skipped.retain(|row| !denied.iter().any(|skip| row["leg"] == skip.leg));
    let mut emitted = BTreeSet::new();
    skipped.extend(
        denied
            .iter()
            .filter(|skip| emitted.insert(skip.leg.as_str()))
            .map(|skip| json!(skip)),
    );
}

fn skip_code(skip: &Value) -> &'static str {
    match skip["code"].as_str() {
        Some(GATEWAY_TRANSPORT_DISABLED) => GATEWAY_TRANSPORT_DISABLED,
        Some("role_ineligible") => "role_ineligible",
        Some("conflicting_binding") => "conflicting_binding",
        Some("leg_disabled") => "leg_disabled",
        _ if skip["evidence"]["kind"] == "leg_disabled" => "leg_disabled",
        _ => "leg_unavailable",
    }
}

fn skip_refusal(skip: &Value) -> ToolError {
    let code = skip_code(skip);
    let detail = pg_worker_core::redact::redact(
        skip["reason"]
            .as_str()
            .unwrap_or("leg left the current route"),
    );
    binding_refusal(code, format!("{code}: {detail}"))
}

fn binding_refusal(code: &'static str, message: String) -> ToolError {
    ToolError::Refused {
        kind: RefusalKind::LegBinding(code),
        message,
        legs: vec![],
    }
}

/// Preserve the reason when a fresh route already excluded a saved leg.
fn route_refusal(plan: &Value, missing: CandidateSkip) -> ToolError {
    if missing.code == Some("stale_binding") {
        if let Some(skip) = skips(plan).find(|row| row["leg"] == missing.leg) {
            return skip_refusal(skip);
        }
    }
    dispatch_transport::refusal(missing)
}

fn skips(plan: &Value) -> impl Iterator<Item = &Value> {
    plan["skipped"].as_array().into_iter().flatten()
}

/// Use the typed refusal when the projection leaves no launch candidate.
pub(crate) fn empty_plan_refusal(plan: &Value) -> Option<ToolError> {
    if plan["error"] != NO_ELIGIBLE_LEG {
        return None;
    }
    let skip = skips(plan)
        .find(|row| skip_code(row) == GATEWAY_TRANSPORT_DISABLED)
        .or_else(|| skips(plan).find(|row| skip_code(row) != "leg_unavailable"));
    Some(skip.map_or_else(
        || binding_refusal("leg_unavailable", NO_ELIGIBLE_LEG.into()),
        skip_refusal,
    ))
}

/// Remove denied IDs from candidate, seat and coverage references.
fn remove_denied(plan: &mut Value, denied: &[CandidateSkip]) {
    let ids: BTreeSet<_> = denied.iter().map(|skip| skip.leg.as_str()).collect();
    let allowed = |id: &Value| id.as_str().is_none_or(|id| !ids.contains(id));
    for (field, id) in [
        ("legs", Some("id")),
        ("review_seats", Some("id")),
        ("seat_coverage", Some("leg")),
        ("smart_review_candidates", None),
    ] {
        if let Some(rows) = plan.get_mut(field).and_then(Value::as_array_mut) {
            rows.retain(|row| allowed(id.map_or(row, |key| &row[key])));
        }
    }
    if !allowed(&plan["first_leg"]["id"]) {
        plan["first_leg"] = plan["legs"].get(0).cloned().unwrap_or(Value::Null);
    }
    if !denied.is_empty()
        && plan["first_leg"].is_null()
        && plan["legs"].as_array().is_none_or(Vec::is_empty)
        && plan["error"].is_null()
    {
        plan["error"] = json!(NO_ELIGIBLE_LEG);
    }
}

/// Apply eligibility without changing the order of admitted rows.
pub(crate) fn project(plan: &mut Value, role: &str, now: f64) {
    let current: Vec<_> = rows(plan).filter_map(|row| facts(row, role)).collect();
    let projection = project_candidates(&[], &current, &[], role, now);
    let denied: Vec<_> = current
        .iter()
        .filter_map(|row| projection.require_binding(row).err())
        .collect();
    remove_denied(plan, &denied);
    add_skips(plan, &denied);
}

/// The first admitted binding for each candidate observed while reviewing.
pub(crate) struct QueueBindings {
    seen: Vec<LegTransportFacts>,
    pin: Option<String>,
}

impl QueueBindings {
    /// Preserve the selected identity when a review requires a strict pin.
    pub(crate) fn new(plan: &Value, pinned: bool) -> Self {
        Self {
            seen: rows(plan).filter_map(|row| facts(row, "review")).collect(),
            pin: plan["first_leg"]["id"]
                .as_str()
                .filter(|_| pinned)
                .map(str::to_owned),
        }
    }

    /// Compare every reused ID with the original binding before the next reservation.
    pub(crate) fn refresh(&mut self, plan: &mut Value, now: f64) -> Result<(), ToolError> {
        let current: Vec<_> = rows(plan).filter_map(|row| facts(row, "review")).collect();
        let projection = project_candidates(&[], &current, &self.seen, "review", now);
        if let Some(saved) = self
            .pin
            .as_deref()
            .and_then(|pin| self.seen.iter().find(|row| row.id() == pin))
        {
            projection
                .require_binding(saved)
                .map_err(|skip| route_refusal(plan, skip))?;
        }
        let mut denied: Vec<_> = projection
            .skipped
            .iter()
            .filter(|skip| {
                current.iter().all(|row| row.id() != skip.leg)
                    && !skips(plan).any(|reported| reported["leg"] == skip.leg)
            })
            .cloned()
            .collect();
        let mut observed = Vec::new();
        for row in &current {
            let prior = self.seen.iter().find(|prior| prior.id() == row.id());
            match projection.require_binding(prior.unwrap_or(row)) {
                Err(skip) => denied.push(skip),
                Ok(_) if prior.is_none() => observed.push(row.clone()),
                Ok(_) => {}
            }
        }
        self.seen.extend(observed);
        remove_denied(plan, &denied);
        add_skips(plan, &denied);
        if let Some(pin) = &self.pin {
            let first = rows(plan)
                .find(|leg| leg["id"] == pin.as_str())
                .cloned()
                .unwrap_or(Value::Null);
            plan["first_leg"] = first;
        }
        Ok(())
    }
}

/// Refuse a row that is no longer eligible at the time of admission.
pub(crate) fn admit_row(row: &Value, role: &str, now: f64) -> Result<(), ToolError> {
    if let Some(facts) = facts(row, role) {
        project_candidates(&[], std::slice::from_ref(&facts), &[], role, now)
            .require_binding(&facts)
            .map_err(dispatch_transport::refusal)?;
        Ok(())
    } else {
        dispatch_transport::leg(row)
    }
}

/// Refresh the role's route and return the saved leg only if its binding remains eligible.
pub(crate) fn current_row(
    state: &Path,
    args: &Args,
    saved: &Value,
    role: &str,
) -> Result<Value, ToolError> {
    let stale = || ToolError::Refused {
        kind: RefusalKind::LegBinding("stale_binding"),
        message: "stale_binding: no current launch binding".into(),
        legs: vec![],
    };
    let requested = facts(saved, role).ok_or_else(stale)?;
    let mut args = args.clone();
    args.insert("role".into(), json!(role));
    let text = crate::placement::revalidate_route(state, &args)?;
    let plan = serde_json::from_str(&text)
        .map_err(|_| ToolError::Internal("invalid launch route".into()))?;
    let current: Vec<_> = rows(&plan).filter_map(|row| facts(row, role)).collect();
    let projection = project_candidates(
        &[],
        &current,
        std::slice::from_ref(&requested),
        role,
        pg_worker_core::run::finalize::now(),
    );
    projection
        .require_binding(&requested)
        .map_err(|skip| route_refusal(&plan, skip))?;
    let selected = rows(&plan)
        .find(|row| row["id"] == requested.id())
        .ok_or_else(stale)?;
    if ["family", "tool_mode"].iter().any(|key| {
        saved
            .get(key)
            .is_some_and(|prior| !prior.is_null() && selected[*key] != *prior)
    }) {
        return Err(binding_refusal(
            "conflicting_binding",
            "conflicting_binding: current family or tools differ from the prepared seat".into(),
        ));
    }
    Ok(selected.clone())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::leg_ref::{admit, AdapterCatalog};
    use pg_worker_core::executable_test_support::write_executable;
    use std::{fs, process::Command};

    #[test]
    fn restored_queue_bindings_produce_named_skips_without_restoring_eligibility() {
        let stale = json!({"id":"retained","model":"opencode-go/previous","roles":["review"]});
        let limited = json!({"id":"limited","model":"opencode-go/limited","roles":["review"]});
        let next = json!({"id":"next","model":"opencode-go/current","roles":["review"]});
        let prior = json!({"first_leg":stale,"legs":[stale,limited]});
        let mut bindings = QueueBindings::new(&prior, false);
        let mut fresh = json!({"first_leg":next,"legs":[next],
            "skipped":[{"leg":"limited","reason":"limited","evidence":{"kind":"quota"}}]});
        bindings
            .refresh(&mut fresh, 100.0)
            .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        assert_eq!(fresh["legs"], json!([next]));
        assert_eq!(fresh["first_leg"], next);
        assert_eq!(fresh["skipped"][0]["reason"], "limited");
        assert_eq!(fresh["skipped"][1]["leg"], "retained");
        assert_eq!(fresh["skipped"][1]["code"], "stale_binding");
    }

    #[test]
    fn projected_empty_routes_keep_the_specific_refusal() {
        for (details, expected) in [
            (
                json!({"model":"meta/fixture"}),
                "gateway_transport_disabled",
            ),
            (json!({"roles":["implement"]}), "role_ineligible"),
            (
                json!({"disabled":"under maintenance","expires":80}),
                "leg_disabled",
            ),
        ] {
            let mut leg = json!({"id":"candidate","harness":"opencode","model":"opencode-go/fixture",
                "roles":["review"]});
            leg.as_object_mut()
                .unwrap()
                .extend(details.as_object().unwrap().clone());
            let mut plan = json!({"first_leg":leg,"legs":[leg]});
            project(&mut plan, "review", 60.0);
            let error = empty_plan_refusal(&plan).unwrap().into_error_data();
            assert_eq!(error.data.unwrap()["reason"], expected);
            assert!(error.message.contains(expected));
        }
    }

    #[test]
    fn split_launch_revalidation_routes_the_exact_large_card() {
        const FIXTURE: &str = "PG_DISPATCH_SPLIT_CARD";
        let leg = json!({"id":"fixture","harness":"opencode","model":"opencode-go/fixture",
            "roles":["review"],"family":"muse","tool_mode":"tools"});
        if let Some(state) = std::env::var_os(FIXTURE) {
            let state = Path::new(&state);
            let paths = (0..1000)
                .map(|i| format!("src/fixture_review_module_{i}.rs"))
                .collect::<Vec<_>>();
            let args =
                json!({"role":"review","card":{"estimate_tokens":1000,"diff_ref":{"paths":paths}}});
            let args = args.as_object().unwrap();
            assert!(crate::placement::route_args(args).is_err());
            let current = current_row(state, args, &leg, "review")
                .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
            assert_eq!(current, leg);
            for (key, value) in [("family", "deepseek"), ("tool_mode", "inline-only")] {
                let mut saved = leg.clone();
                saved[key] = json!(value);
                let error = current_row(state, args, &saved, "review")
                    .unwrap_err()
                    .into_error_data();
                assert_eq!(
                    error.data.unwrap()["reason"],
                    "conflicting_binding",
                    "{key}"
                );
            }
            return;
        }
        let state = tempfile::tempdir().unwrap();
        let adapter = state.path().join("adapter");
        let plan = json!({"first_leg":leg,"legs":[leg]});
        write_executable(&adapter, format!(
            "#!/bin/sh\ncase $5 in @*) grep -q fixture_review_module_999 \"${{5#@}}\" || exit 1;; *) exit 1;; esac\nprintf '%s' '{plan}'\n"
        ));
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap()])
            .env(FIXTURE, state.path())
            .env("PG_SPAWND_ADAPTER", &adapter)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}"
        );
    }

    #[test]
    fn compatibility_placement_refuses_retired_ids_with_reference_mode_off() {
        const FIXTURE: &str = "PG_DISPATCH_FIXTURE_PINS";
        if let Some(state) = std::env::var_os(FIXTURE) {
            let state = Path::new(&state);
            for id in ["opencode-meta-muse-ember", "installed-alias"] {
                let args = json!({"role":"implement","card":{"estimate_tokens":1000},"prompt":"fixture","leg":id});
                let check = |error: ToolError| {
                    let error = error.into_error_data();
                    assert_eq!(
                        error.data.unwrap()["reason"],
                        "gateway_transport_disabled",
                        "{id}"
                    );
                };
                check(
                    crate::placement::checkout_spawn(state, args.as_object().unwrap()).unwrap_err(),
                );
                let args = json!({"leg":["opencode-go-muse-ember",id]});
                check(crate::placement::probe(state, args.as_object().unwrap()).unwrap_err());
            }
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let adapter = dir.path().join("adapter");
        write_executable(&adapter, "#!/bin/sh\nif [ \"$3\" = catalog ]; then\n  printf '%s' '[{\"id\":\"installed-alias\",\"model\":\"meta/model\",\"roles\":[]}]'\nelse\n  touch \"$PG_DISPATCH_FIXTURE_PINS/launched\"\n  printf '%s' '{\"run_id\":\"fixture\"}'\nfi\n");
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap()])
            .env(FIXTURE, dir.path())
            .env("PG_SPAWND_ADAPTER", &adapter)
            .env("PLANGRAPH_RELIABILITY_LEG_REF", "off")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        assert!(!dir.path().join("launched").exists());
    }

    /// The catalog binding for an exact alias is read again on the next request.
    #[test]
    fn alias_refusal_uses_the_current_catalog_model() {
        const FIXTURE: &str = "PG_DISPATCH_FIXTURE_CATALOG";
        let Some(state) = std::env::var_os(FIXTURE) else {
            let dir = tempfile::tempdir().unwrap();
            let adapter = dir.path().join("adapter");
            write_executable(
                &adapter,
                "#!/bin/sh\ncat \"$PG_DISPATCH_FIXTURE_CATALOG/rows.json\"\n",
            );
            let output = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", std::thread::current().name().unwrap()])
                .env(FIXTURE, dir.path())
                .env("PG_SPAWND_ADAPTER", &adapter)
                .env("PLANGRAPH_RELIABILITY_LEG_REF", "on")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stdout)
            );
            assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
            return;
        };
        let state = Path::new(&state);
        let write = |model| {
            fs::write(
                state.join("rows.json"),
                json!([{"id":"registered","model":model,"roles":["review"]}]).to_string(),
            )
            .unwrap()
        };
        let catalog = AdapterCatalog::new(state);
        let args = json!({"role":"review","leg":"registered"})
            .as_object()
            .unwrap()
            .clone();
        write("opencode-go/muse-ember");
        assert!(admit(&catalog, &args).is_ok());
        write("meta/muse-ember");
        let error = admit(&catalog, &args).unwrap_err().into_error_data();
        assert_eq!(error.data.unwrap()["reason"], "gateway_transport_disabled");
    }
}
