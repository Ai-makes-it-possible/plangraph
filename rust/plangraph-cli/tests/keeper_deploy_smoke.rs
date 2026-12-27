#![cfg(unix)]

use pg_worker_core::executable_test_support::write_executable;
use serde_json::json;
use std::{fs, path::Path, process::Command};
#[path = "keeper_deploy_smoke/fixture.rs"]
mod fixture;
#[cfg(target_os = "linux")]
#[path = "keeper_deploy_smoke/native.rs"]
mod native;
use fixture::{deploy, ResultMode};

/// Return only the invocation ID consumed by the train's first-run proof.
#[test]
fn successful_smoke_after_both_restarts_keeps_the_candidate_drop_in() {
    deploy(ResultMode::Success);
}

/// A startup record from the previous invocation cannot satisfy the rollout probe.
#[test]
fn keeper_deploy_requires_native_refresh_in_the_restarted_invocation() {
    deploy(ResultMode::MissingNativeRefresh);
}

/// Preserve the failing claim probe when the same invocation also has no startup record.
#[test]
fn keeper_deploy_reports_claim_failure_when_native_refresh_is_missing() {
    deploy(ResultMode::ClaimAndNativeRefreshFailure);
}

#[test]
fn keeper_that_refuses_claims_restores_the_previous_drop_in_and_restarts_it() {
    deploy(ResultMode::SmokeFailure);
}

#[test]
fn keeper_deploy_refuses_a_live_claim_before_restarting() {
    deploy(ResultMode::LiveClaim);
}

/// A changed registry setting still requires a same-schema deployment.
#[test]
fn keeper_deploy_refuses_a_schema_change_before_restarting() {
    deploy(ResultMode::SchemaChange);
}

/// A failed candidate must not prevent the previous checkout from restarting.
#[test]
fn keeper_deploy_restores_the_previous_checkout_when_candidate_is_down() {
    deploy(ResultMode::CandidateDown);
}

/// A smoke probe's unexpired lease must not block rollback either.
#[test]
fn keeper_deploy_restores_the_previous_checkout_when_probe_release_fails() {
    deploy(ResultMode::UnreleasedProbe);
}

/// A claim made while the unit is being reloaded prevents candidate restart.
#[test]
fn keeper_deploy_rechecks_claims_after_reload_before_restart() {
    deploy(ResultMode::ClaimDuringReload);
}

/// Deployment must be able to read the complete live plan at production size.
#[test]
fn keeper_deploy_accepts_a_large_idle_snapshot() {
    deploy(ResultMode::LargeSnapshot);
}
