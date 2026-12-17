# ROUTE-HOST-DEAD-LEG-SKIP-BEFORE-SPAWN

plan_source: PLAN-pipeline-2026-12-17.v1.1.md §3.3 A9, §3.5, §7 and MAP2-plan-to-keeper.md
base commit: main at 9b942c361cfe597f91bce5c4d73be8ab06c5d430
card SHA-256: a8d4d980c2862e7818777d55fe131303b0b7e40c70e08ae265867b8be6dff986
tree SHA-256: f39a0868609f5163949694df053a506d2472d1205e3ccb5da711856f94d5caef
evidence_after_deploy: 14-day baseline and 14-day treatment statistics with coverage, eligible work and keep/drop decision

## Objective

Reduce repeated split-seat availability refusals per eligible head, part and route with a two-week controlled trial.

## Decision sources

- Accepted plan §3.3 A9, §3.5 and §7. MAP2 §1 links the dead-leg key and `a43e06c83` from pushed alpha. M1 §1 and plan review r1 show why raw envelope rates are unusable. 1,513/2,019 is all controller refusals per envelope, while 26/522 is the project envelope subset. Neither supplies the experiment denominator.
- Start on main. Reuse the pre-existing review health demotion in `placement.rs::route` and cherry-pick the scoped implementation, mapped docs and tests from `a43e06c83` where absent, folding that commit's changelog entry into this item's fragment, preserving the existing silent-streak policy. A silent completed seat and a pre-launch availability refusal are distinct typed events.
- Use the Rust split executor's measured manifest and chosen route. The initial typed availability class is host-specific `not_served_on_host` from the existing `spawn.rs::review_host_refusal` recognition, promoted to a structured adapter outcome by the Rust producer. A local validation error, pin/family restriction, safety refusal, capacity queue, generic process failure, timeout or reviewer verdict is ineligible. The current Python ledger `leg_state.py::LegState.leg_status` remains the backing source for provider quota routing. Do not infer a provider refusal from a text envelope or import quota into this trial.

## State and ownership

Extend the existing locked split-state attempt journal, with backward-compatible default-off and no observations for older records. Key by project/repository identity, full reviewed head, manifest and patch digest, one-based part index, family-slot and effective route identity (host, leg, harness, model). A locked row owns exactly one first refusal and the skip count for one availability revision. The Rust placement adapter produces the revision from the current host capability discovery (effective host/leg, catalog revision and observation version). A fresh observation that changes eligibility, including a successful existing readiness probe or a route/capability revision change, invalidates the suppression. If the adapter cannot supply a revision or a verdict refresh, keep the old dispatch path. A stale snapshot after its original readiness validity ends is unknown. Refresh through the normal route probe and allow reevaluation. Do not add a competing probe loop or mutate policy.

Release the existing reservation on any prelaunch refusal; a suppressed retry never holds it or consumes a launch failure slot. Preserve other eligible legs and normal queue/backoff. A restart reloads the same observation under the split-state lock. A lost write loses only a deduplication opportunity. Dry runs report hypothetical decisions with zero writes. Default-off observes eligibility and results during the baseline without affecting dispatch. Turning the trial off restores previous admission immediately.

## Call paths

The existing admission route E09/E14/E15 supplies the scoped part and route, and E16 evaluates the new experiment at the one shared `review_part_launch::start` boundary for split starts, resumes and retries. Use the existing E10 structured host-refusal adapter if required to convey the exact class. Record the first refusal as today. For duplicates in the same revision, skip only the known unavailable route and continue existing permitted alternates; the requested role, writer exclusion, protected evidence, explicit pins and override authorization still come from existing admission. Observe E12 fallback results, without adding a separate policy at each fallback caller.

## Reuse

Use `review_part_state.rs::Saved` and its locking/atomic save, `review_part_attempt.rs::next_leg`, `review_part_executor.rs::run`, `placement.rs::route`, `spawn.rs::review_host_refusal`, and the covered silent-streak reporting. The Rust launch controller owns one decision and telemetry record per candidate attempt.

## Tests

- `availability_refusal_deduplicates_split_restart_until_revision_changes` drives the supervisor split spawn/restart through the route test harness. One refusal, two concurrent same-key retries, and another part precede a newly available snapshot. Verify exactly one real attempt before change for that key, no duplicate reservation or attempt debit, and immediate admission after evidence changes.
- `availability_refusal_keeps_other_routes_and_ignores_unknown_facts` drives the same entry point with an independent available alternate, unknown/expired snapshot, pin and typed non-availability refusals. Verify unchanged legitimate admissions and refusal reasons; dry run emits no state.
- `availability_refusal_observation_reports_delay_and_starvation` drives identical synthetic baseline and enabled cohorts through supervisor and decision telemetry, including a recovered route and one deliberately missed runnable part. The base lacks stable deduplication and paired observation.

## Experiment

Observe 14 complete UTC days before enabling and 14 complete UTC days with the flag enabled, using the same project/host cohort. The dispatcher produces one versioned JSON observation for each eligible part at first offer and each route attempt, including head, manifest/part, route revision, eligibility timestamp, actual start, real prelaunch refusal and suppression. An admitted item with no remaining family work is outside the cohort. Numerator is real typed availability refusals, denominator is unique eligible head/manifest/part, including those with zero refusals. Report paired per-project rates and matched route strata. Missing eligibility telemetry or zero baseline refusals prevents adoption.

Adopt only if refusals per eligible part fall by at least 20% relative to baseline, p95 eligibility-to-first-start does not rise, and there are zero starvation/delay cases attributable to suppression. Measure start latency from dispatcher offer to run-record start. A starvation event is an eligible part pending at 24 hours that the paired observe-only decision could launch earlier on the same recorded availability snapshots. Re-evaluate the ordinary route beside each post-change suppression without launching twice. Any eligible start suppressed or delayed, or refusal out of scope, means turn the experiment off immediately. Drop the change if the benefit or harm bound fails after the trial. Publication requires an external bundle of observation JSONL and a sanitized summary with coverage, counts and timings. No private records in Git.

## Non-goals

Changing quota reset policy, weakening reviewer selection, suppressing writer work or launching new seats for the control group are outside scope.

## Acceptance

Run the route tests, replay the authorized baseline bundle directory on the same decision code, then apply the experiment's adopt/drop rule. Functional readiness and the landing cut are independent of the observation windows.

## Write set

The card and tree name the complete implementation write set, including mapped documentation and tests. The card's check command is the local mechanical acceptance.

Ship with: none (independent observational window and rollback control)
