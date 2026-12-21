# LE-20261215-PIPELINE-STALLED-FOR-A-DAY

Verify the December 15 pipeline lessons across one day of operations

- plan_source. Supplied sb14-1102 item brief and the sb14f-1102 review order. Reviewed item specification SHA-256 1f899a0d3c3c81f0e9a9c0acdc6e820f784d19aee55c73f61e3933dfe12303f1.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 915155307960317a22af39630a1ed4527e04ff8f6e251d0b67d273d82cb10aef
- tree SHA-256. 86b139d35c684fdb965cd499a819b95f57d64df6bdc9cb629398f763872e2e03
- spec format. typed-facts
- evidence_after_deploy. Attach the dependency-to-check matrix, the CI evidence for the worker e2e recurrence and the post-landing 24-hour digest.

## Objective

Close the incident umbrella after its dependency protections are deployed and a complete 24-hour oversight replay verifies them.

## Decision sources

D-7264 and the supplied dependency list own closure. Use the independent PR and merge-queue interpretation in `AGENTS.md` and `skills/attended-implementer/references/operating-model.md`. The old Windows train and alpha/beta failure modes remain in the historical replay ledger with their prevention or retirement evidence. The open dependencies own implementation and disposition.

## State and ownership

E1. The attended planning session owns one evidence page on the item. For each dependency from the brief record its keeper disposition, landing or superseding decision, deployed version, test/alarm evidence and the oversight signal it covers. Record a missing signal as an uncovered dependency. Start the 24-hour clock after the final applicable protection is deployed. Reset the window after any corrective rollout. Record missing cadence or undelivered signals as a failed window.

Record dispositions for the complete supplied dependency inventory. Keep the recorded state and the verification date distinct so a stale `done` row cannot stand in for live proof.

| Cause group | Dependency items |
| --- | --- |
| CI selection and red handling | CI-SELECT-PORTED-TO-RUST, CI-TRAIN-REDS-FOUND-BEFORE-CI, FULL-CI-ONLY-AFTER-EVERY-EARLIER-RED-PASSES-ON-THE-HEAD, LE-AFFECTED-TESTS-LEAVE-PG-AFFECTED-DIRS-IN-TMP, WINDOWS-NATIVE-SUPPORT-DISABLED-WSL-ONLY |
| Review and landing | LE-UNREVIEWED-WORK-REACHES-THE-TRAIN, REVIEW-ROUTE-FALLS-BACK-ACROSS-PROVIDERS-BY-OWNER-MAP, PUSH-GATE-LETS-ALPHA-CARRY-THE-OPEN-TRAIN-HEAD, LE-ALPHA-MISSES-MAIN-AFTER-A-HOTFIX-AND-EVERY-WRITER-IS-REFUSED |
| Placement, cleanup and writer failure | FEEDER-DRY-RUN-SHADOW-CHECKED-BY-OVERSIGHT, HOST-PROFILES-DRIVES-ORDER-AND-TRAITS-IN-CONFIGURATION, LE-WRITER-SPILLOVER-IDLES-A-HOST-WHILE-ANOTHER-HAS-FREE-PLACES, RUN-FAILURE-REASONS-WATCHED-AND-FIXED, WRITERS-NEVER-DIE-ON-A-WAIT |
| Session handoff and model conditions | HANDOFF-CHECK-INTO-PLANGRAPH, HARNESS-HEALTH-CHECKED-ON-EVERY-HOST, LE-CATALOG-LAGS-THE-LIVE-MODEL-LISTS, WRITER-EFFORT-CHOSEN-BY-ORCHESTRATOR-NOT-GATED |
| Delivered oversight | OVERSIGHT-CHECK-RUNS-FROM-MAIN-AND-ALARMS-THE-ATTENDED-SESSION |

## Call paths

Read the existing oversight output under `rust/plangraph-cli/src/oversight/checks.toml` and `rust/plangraph-cli/src/oversight/timers.toml`. Confirm the same CI environment exercises the worker e2e coverage cited in the last incident, or attach the responsible dependency's decision and equivalent CI proof. Attribute each old class to its dependency once and retain the new causes with the corresponding repair owner.

- E1. Attended closure evidence and oversight digest.

## Reuse

Use the established digest and the dedicated specs `docs/specs/CI-TRAIN-REDS-FOUND-BEFORE-CI.md` and `docs/specs/OVERSIGHT-ALARMS-FOR-LANDING-AND-WRITER-HEALTH.md` for their production evidence. Keep incident acceptance as an operational evidence item. The 24-hour evidence uses the deployed digest cadence. An ad hoc invocation only verifies the probe itself.

## Tests

Each dependency owns its executable coverage. Closure uses the judged operational evidence below.

## Non-goals

Each dependency owns its tests, source files and deploy changes. The aggregate produces a closure record.

## Acceptance

The attended owner verifies the complete dependency matrix against the item and reads the already-published oversight digest. Record the final applicable rollout time and the 24-hour digest IDs. Each dependency must have verified prevention evidence, every expected digest must arrive, and no listed failure class may recur. Attach the signed-off evidence to the Keeper item. Incomplete evidence leaves the item open. The sole documentary scope is `docs/operations/oversight-inbox.md` for a lasting clarification of the oversight handoff, under owner authority. The owner records operational evidence on the Keeper item. The current card denies automated writes and deliberately fails its implementation check. Before publishing this card to the feeder's checkout, the router must flag the item for operator handling and verify its absence in the agent-ready inventory. The feeder requests that inventory in `rust/plangraph-cli/src/feeder/form.rs::ready_for_project`, and `src/plangraph/views.py::ready` applies the operator exclusion. Running an oversight cycle on demand is outside this verification.

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Every dependency has a disposition and the 24-hour digest has complete coverage without recurrence. | judged E1: historical operational window / verify every dependency and all digest intervals with zero recurrences / Keeper evidence and published digest IDs |

## Questions

- How should cancelled or retired dependencies count? Option A (default) would accept only named replacement or retirement with equivalent prevention proof. Option B would reopen the affected dependency and require its original check.
