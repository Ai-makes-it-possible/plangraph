# LE-CI-TRAIN-CACHE-PARTITION-ARTIFACT

- plan_source. Keeper item `plangraph:LE-CI-TRAIN-CACHE-PARTITION-ARTIFACT`, supplied spa-1090 item digest.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `dc325afd28bea8347a666815e52a2939823c86c9beb8df599912294ab83289d1`.
- tree SHA-256. `f8db490007b2f78750083c10b39636c7a47c603b3c8dd9084cfcfc8c853d9cfc`.
- evidence_after_deploy. Record source run/attempt/head, two pin digests, per-shard counts and wall times, producer count and queue critical path for comparable old and new runs. Show a later full run loading both dynamic maps and the fallback control loading both committed pins.

## Objective

Supply both Python matrices with one verified attempt-bound timing snapshot and durable fallback pins on the existing shared Rust build path.

## Decision sources

- D-6751 permits scoped work on the Tests workflow while preserving full blocking coverage. D-7266/D-7267 move new work to GitHub's merge queue. D-7289 explicitly retains the current dynamic weights plus checked-in `deploy/ci-watch` fallback pins for LE-CI-DURATIONS-PIN-AND-EVIDENCE. That item owns the initial reviewed fallback map update and readback. Coordinate the initial pair through that lane if it is active and carry its results unchanged into this card. Record the resulting dependency before dispatch. D-7272 scopes CI cache settings to a different change. No new cache or partition design is needed: `.github/workflows/tests.yml:380–414` already provides one full-run CLI producer, `:991–1138` and `:1271–1335` build and consume the Linux archive, and `:1486–1578` partitions standalone worker. The fixture must catch reintroducing duplicate builds or losing a required partition.
- `.github/workflows/tests.yml:145–197` already chooses dynamic maps once, but takes success-only run listings, derives counts from file totals and combines temporary maps via shell. `:565` and `:953` name fallbacks that are absent at this base. Implement the existing D-7289 selection/fallback in one Rust decision. Select the latest eligible full Tests attempt with successful required `ci-gate`, verify repository, workflow, exact attempt and that its head is reachable from the protected default branch. Read latest attempt status again after the downloads. Do not accept a superseded attempt of the same run. Derive each matrix count from its verified successful job inventory, including the four-shard general full-run variant. Require exact shard ordinals and matching artifact suite/count/attempt names, nonempty JSON objects with unique normalized test IDs and finite nonnegative times. Reject duplicates within or across shards of a suite. Treat the same test ID in another suite as independent. Use `tests/_split_ci_environment.py::_weighted_shard` and the workflow's existing duration env format as consumers.
- Bound lookup to the existing workflow budget. Skip an ineligible candidate and try older eligible runs within it. Fallback atomically to the checked-in pair when no valid dynamic pair is available. If the fallback files are invalid or absent in an older checkout, use the existing deterministic hash distribution for both and identify the reason. No shard resolves a source independently (`.github/workflows/tests.yml:525–576`, `:925–964`).

## State and ownership

One selection job owns a job-private source directory, validates the complete pair before publishing one artifact and records source run, attempt, head, count and per-suite digest in provenance. Producer crash, timeout or a bad shard yields no partial publication. On retry resolve the current eligible attempt again. Both consumers use the same attempt-specific transport and verify both files and provenance before loading. If the promised transport fails, rerun selection or fail the affected job instead of running one consumer with different weights. Committed fallback maps are reviewed together with the verified source in the implementation record. No workflow writes a shared branch.

## Call paths

Use `plangraph ci pytest-timing-pins` for the full-run selection step and pair validation in both consumer setup steps. Keep the existing duration upload steps and package/cache paths. The command takes the protected repository, default-branch tip, and staging directory. Allow fixture forge responses only through the Rust test seam. Reuse the orchestrator's D-7289 source for both initial checked-in maps. Do not fabricate duration data if there is no eligible run.

## Reuse

Use existing bounded forge/Git execution, attempt validation and archive path/size checks patterned on `rust/plangraph-cli/src/ci_select/dispatch.rs::verify_jobs` and `rust/plangraph-cli/src/ci_watch/timing/mod.rs::archive`. Keep timing advisory distinct from test results. The existing pytest consumer reads JSON unchanged, so this slice has no Python edit.

## Tests

- `complete_green_attempt_publishes_one_pair_for_both_suites` verifies three/four general shards and the observed Postgres matrix, stable order/bytes and both consumers selecting one source.
- `failed_or_incomplete_attempt_never_replaces_fallback_pair` exercises a wrong head, red or restarted attempt, missing/duplicate artifact, duplicate IDs, malformed numeric input and older checkout. The base lacks durable fallbacks and allows verification without attempt-specific gate and matrix checks.
- `full_workflow_keeps_one_helper_and_all_rust_partitions_required` checks the workflow wiring and required gate with a producer failure and a missing Rust partition alongside the timing CLI. Keep it as an integration control.

## Non-goals

Extending the Rust shard split, cache key tuning, changing test selection and duplicating LE-CI-DURATIONS-PIN-AND-EVIDENCE's initial pin work are outside this slice. The existing Rust duration advisory uses a different schema and stays independent.

## Acceptance

Run the card command. Require the valid dynamic pair and both fallback paths, including proof of one shared build and every required shard. Compare the per-suite shard durations before and after on comparable green candidates and report any unavailable measurements. Phase the workflow edit after the change-class wiring and native main-freeze gate, with pins coordinated through the D-7289 lane.

Planning estimate. 27,000 routing tokens.
