# LE-20261215-PIPELINE-STALLED-FOR-A-DAY

Verify the December 15 pipeline lessons across one day of operations

- plan_source. Supplied plangraph item brief, sb14-1102, ordered 2026-12-21 at 12.33 UTC.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 0b559746e3af70dce801417030bacad57dc4c7803dfe871c3ab64254158ee134
- tree SHA-256. 38108b90effbc619d459abb4fd197089c4f68eab221840a2ffa001c69fa47f61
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

For every supplied dependency require a verified disposition and passing test or alarm/equivalent retirement evidence. For one complete day verify every scheduled digest arrived and showed zero relevant review gaps, stale-base writer failures, idle capacity, premature full CI starts, broken cleanup and undelivered alarms. Missing coverage or partial data keeps the item open. The command verifies the evidence artifact exists and exercises the current oversight path. The attended owner judges historical completeness using the recorded matrix and the observation window.

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Every dependency has a disposition and the 24-hour digest has complete coverage without a recurrence. | Judged E1. Verified matrix, all required digests and final incident closure. |

## Questions

- How should cancelled or retired dependencies count? Option A (default) would accept only named replacement or retirement with equivalent prevention proof. Option B would reopen the affected dependency and require its original check.
