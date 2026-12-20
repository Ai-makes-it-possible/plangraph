# LE-CI-TRAIN-CACHE-PARTITION-ARTIFACT

- plan_source. Keeper item `plangraph:LE-CI-TRAIN-CACHE-PARTITION-ARTIFACT`, supplied spa-1090 item digest.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `8ea46e813383de0550eb1fc6a194f2160b0d9c4e361c68b40bc3f8aa14b6a79a`.
- tree SHA-256. `18ad954f57a3f13d1c001209509b878bc13f379d18e738d5363d020c28409097`.
- evidence_after_deploy. Record source run/attempt/head, two pin digests, per-shard counts and wall times, producer count and queue critical path for comparable old and new runs. Show a later full run loading both dynamic maps and the fallback control loading both committed pins.

## Objective

Supply both Python matrices with one verified attempt-bound timing snapshot and durable fallback pins on the existing shared Rust build path.

## Decision sources

- D-6751 preserves full blocking coverage. D-7266/D-7267 move new work to GitHub's merge queue. D-7289 retains dynamic weights plus checked-in fallback pins. It supersedes the combined artifact, `.github/` pin locations and pg-spawnd helper described in `docs/specs/LE-CI-DURATIONS-PIN-AND-EVIDENCE.md`. The active workflow reads `deploy/ci-watch/pytest-durations-general.json` and `deploy/ci-watch/pytest-durations-postgres.json` and combines per-shard uploads (`.github/workflows/tests.yml:145–197`, `:565`, `:953`). LE-CI-DURATIONS-PIN-AND-EVIDENCE is the sole owner of creating and reviewing those two files. Its writer can use the existing per-shard uploads and full-run evidence at this base. The orchestrator must record the prerequisite edge from LE-CI-DURATIONS-PIN-AND-EVIDENCE to this item and read back both nonempty pins on main before dispatching this item. This slice owns the Rust dynamic selector and consumers. D-7272 scopes CI cache settings to a different change. The existing full-run CLI producer, Linux archive and standalone worker partitions are at `.github/workflows/tests.yml:380–414`, `:991–1138`, `:1271–1335` and `:1486–1578`. The fixture must catch reintroducing duplicate builds or losing a required partition.
- `.github/workflows/tests.yml:145–197` already chooses dynamic maps once, but takes success-only run listings, derives counts from file totals and combines temporary maps via shell. `:565` and `:953` name fallbacks that are absent at this base. Implement the existing D-7289 selection/fallback in one Rust decision. Select the latest eligible full Tests attempt with successful required `ci-gate`, verify repository, workflow, exact attempt and that its head is reachable from the protected default branch. Read latest attempt status again after the downloads. Do not accept a superseded attempt of the same run. Derive each matrix count from its verified successful job inventory, including the four-shard general full-run variant. Require exact shard ordinals and matching artifact suite/count/attempt names, nonempty JSON objects with unique normalized test IDs and finite nonnegative times. Reject duplicates within or across shards of a suite. Treat the same test ID in another suite as independent. Use `tests/_split_ci_environment.py::_weighted_shard` and the workflow's existing duration env format as consumers.
- Bound lookup to the existing workflow budget. Skip an ineligible candidate and try older eligible runs within it. Fallback atomically to the checked-in pair when no valid dynamic pair is available. If the fallback files are invalid or absent in an older checkout, use the existing deterministic hash distribution for both and identify the reason. No shard resolves a source independently (`.github/workflows/tests.yml:525–576`, `:925–964`).

## State and ownership

One selection job owns a job-private source directory, validates the complete pair before publishing one artifact and records source run, attempt, head, count and per-suite digest in provenance. Producer crash, timeout or a bad shard yields no partial publication. On retry resolve the current eligible attempt again. Both consumers use the same attempt-specific transport and verify both files and provenance before loading. A successful selection with an empty `pytest-durations` output is the only path to the checked-in pair or its older-checkout hash fallback. A nonempty output promises the pair: any download error, absent map, provenance mismatch or failed validation fails the affected job before pytest. A failed or canceled select job cannot select either source. The pin-owner lane reviews both committed maps together with their source. No workflow writes a shared branch.

## Call paths

Use `plangraph ci pytest-timing-pins` for the full-run selection step and pair validation in both consumer setup steps. Keep the existing duration upload steps and package/cache paths. The command takes the protected repository, default-branch tip and staging directory. Allow fixture forge responses only through the Rust test seam. Test pin files can be generated in a temporary fixture directory. The live readers consume the reviewed pair supplied by the pin-owner lane.

## Reuse

Use existing bounded forge/Git execution, attempt validation and archive path/size checks patterned on `rust/plangraph-cli/src/ci_select/dispatch.rs::verify_jobs` and `rust/plangraph-cli/src/ci_watch/timing/mod.rs::archive`. Keep timing advisory distinct from test results. The existing pytest consumer reads JSON unchanged, so this slice has no Python edit.

## Tests

- `complete_green_attempt_publishes_one_pair_for_both_suites` verifies three/four general shards and the observed Postgres matrix, stable order/bytes and both consumers selecting one source.
- `failed_or_incomplete_attempt_never_replaces_fallback_pair` exercises a wrong head, red or restarted attempt, missing/duplicate artifact, duplicate IDs, malformed numeric input and older checkout. The base lacks durable fallbacks and allows verification without attempt-specific gate and matrix checks.
- `promised_timing_pair_failure_fails_the_consumer` covers missing download, missing file, provenance mismatch and a failed select job with valid fallback files on disk. Each leaves pytest unstarted. A successful select with no pair uses both fallbacks.
- `full_workflow_keeps_one_helper_and_all_rust_partitions_required` checks the workflow wiring and required gate with a producer failure and a missing Rust partition alongside the timing CLI. Keep it as an integration control.

## Non-goals

Extending the Rust shard split, cache key tuning, changing test selection and duplicating LE-CI-DURATIONS-PIN-AND-EVIDENCE's initial pin work are outside this slice. The existing Rust duration advisory uses a different schema and stays independent.

## Acceptance

Run the card command after recording the pin-owner main revision. Require the valid dynamic pair, both fallback controls and the consumer failure test, including proof of one shared build and every required shard. Compare per-suite shard durations before and after on comparable green candidates and report any unavailable measurements. Phase the workflow edit after the change-class wiring and native main-freeze gate.

Planning estimate. 27,000 routing tokens.
