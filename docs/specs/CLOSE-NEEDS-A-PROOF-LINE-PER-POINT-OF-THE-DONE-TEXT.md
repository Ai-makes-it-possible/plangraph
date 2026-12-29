# CLOSE-NEEDS-A-PROOF-LINE-PER-POINT-OF-THE-DONE-TEXT

- Dispatch blocked until `plangraph:MERGE-NAMES-THE-PROOF-OF-EVERY-DONE-POINT` lands its shared parser and Keeper close binding.
- plan_source. SHA-256 999ca3f5601a7907d70aacf5c725cbcade35faef816effd9568efda8702c23c9 of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. d94220df1a9eb25c6d831b312b6c004435b5c5e476fe9579cbbbd2392177ccb0
- tree SHA-256. 165401afc7e8b0bd1afb6f7b297209c388c367ce65233efe4759581ca1d0411c
- evidence_after_deploy. Read proof for a covered and an omitted Rust test after landing. Record run ID, attempt and test identity on success and the named refusal for the omitted test.

## Dispatch prerequisites

- Item plangraph:MERGE-NAMES-THE-PROOF-OF-EVERY-DONE-POINT
- Held at dispatch false

## Objective

Verify committed Rust test proof lines against exact-revision CI artifacts and report missing points.

## Decision sources

Source summary. Pipeline-plan-1307 D-7821, D-7823 and O15. All four paths need a proof per point.

A main push takes affected mode in ci_select/command.rs::selection_mode, and tests.yml::rust-test skips it. The predecessor owns the done.d parser and point binding.

## State and ownership

Read the Keeper item and landing through the existing read path. Read the proof lines from the landed object on the registered default branch. Resolve each Rust path::name to the package, target and full test name there. Use the newest completed successful tests.yml merge_group run by creation time and run ID whose head_sha equals the landed revision and whose run_attempt is 1 and whose unexpired rust-junit-shard-* artifacts are listed on that run. Artifact names in tests.yml omit the attempt, so leave all reruns unproved in this slice. Require a unique passing row. For an omitted package, use a fresh full scheduled main run only when it tested the same SHA and meets the same first-attempt artifact rule. ci_select/evidence.rs already distinguishes scheduled main runs. Cached schedules, wrong SHA, expired artifacts, an untraceable rerun and failed, skipped or ambiguous rows leave the point unproved. For an omitted test without either source, report that an attributable full CI run on the pinned revision is required. Bind positive evidence to repository, landing, definition revision, point index, workflow, run, attempt and test identity.

## Call paths

- E1. Add the read-only keeper-policy check-landing-test-proofs command with config and qualified item arguments. Use the predecessor parser, existing Keeper and Git readers and bounded CI artifact paths. Return a JSON row per Rust test proof point and a failing status when a test point is unproved. Identify other proof kinds as outside the command's coverage.

## Reuse

Use ci_watch/github.rs for CI reads and ci_watch/timing/junit.rs for the existing XML parser. Expose suite, test and outcome while preserving timing summaries. Map keeper_close_proofs.rs to docs/keeper/merged-close.md.

## Tests

- X1. E1, changed. cargo target plangraph-cli::keeper_close_proofs::test_proofs_require_a_passing_row_on_the_landed_sha. Asserts B1's result. Drive the command with fixture Git and CI. Cover affected push, queue run on another SHA, omitted package, exact-SHA scheduled fallback, idle schedule, nonpassing or ambiguous tests and mismatched artifact attempt.

## Non-goals

Close enforcement, other proof kinds, production of attributable exact-revision reruns when the existing runs omit a test, and priority-close audit follow the read-only verifier.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A passing row is tied to its exact landing and CI attempt, and an omitted test without exact-SHA evidence remains unproved. | X1 |
