# LAND-FREEZE-ON-RED-MAIN

- plan_source. Keeper item `plangraph:LAND-FREEZE-ON-RED-MAIN`, supplied spa-1090 item digest.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `1a4f9032f3456abffbb00e54e858e7a42bf75abeadc404825f538425c1d2dc80`.
- tree SHA-256. `f1ccac34fcc7498e5dcbab5090e2ed34b17b2b91958fedac1da12b18257cef4a`.
- evidence_after_deploy. Record one authorized queue-candidate gate trace with non-green main, another with green main and the same bound base, and a non-main full runner-trial readback when trial variables next change. Use fixture evidence for states that are unsafe to induce on main.

## Objective

Refuse ordinary merge-queue landing while the shared state reader cannot prove the current main tip green, and enforce branch-only runner trials.

## Decision sources

- Router rule 3.42(b), D-5958 and D-6526, freezes on the shared state of main and keeps runner/environment trials off main. The accepted design's D2/D4/D5 contract and tests are recorded in the supplied digest and the reader slice spec under `docs/specs/`. Rule 3.124 (D-7133 and D-7149) retired the per-PR router GO and `merge-part`. D-7266/D-7267 and `AGENTS.md::Branches and landing` put current branches through GitHub's merge queue. Use the required queue gate as this item's live enforcement point. Keep the historical row parser and exception receipt work under LAND-RED-MAIN-EXCEPTION-RECEIPT-DESIGN. A normal queue candidate has no exception input or label. Any later recovery exception for the native queue requires the separate accepted authority and receipt design. Legacy state admission already allows its exact exception on red and gives no expansion to pending, unknown or unprotected state (`rust/plangraph-cli/src/land/main_state.rs::admit`).
- Read the live default branch tip using the protected repository's identity and D2's shared state function. Accept only `green` with `Answer.tip` equal to the merge group's comparison base. Refuse red, pending, unknown, unprotected ref, a wrong/missing base, and I/O or API failures. Use the event's merge-group base, not a field supplied by the PR. The queue gate already runs under `.github/workflows/tests.yml:1708–1758` and checks selection/rollup. Run this admission after all potentially slow candidate checks and before the required job can report green.
- Treat LFRM-S1-RUST-READER and LFRM-S2-WIRE-PATHS as the keeper dependencies in the digest. Base has a reader and partial wiring. In particular the train builder checks main, the Python legacy landing calls the Rust admission function and phase finish already calls `github.main_refusal()` before its merge (`rust/plangraph-cli/src/land/train.rs::require_open_main`, `tools/merge_batch_land.py:409–444`, `src/plangraph/planner/phase_finish.py:211–219`). Verify LFRM-S1's final bracket before implementation starts: the pinned function still lacks the opening ref read directly before the second listing and its signature flattens attemptless runs (`rust/plangraph-cli/src/land/main_state.rs::pass` and `::signature`). Resolve that through the dependency and keep a single reader. The digest calls S1 done, so the orchestrator must reconcile this base mismatch with its implementation evidence before release.
- For a runner-variable change, the proposed branch-only trial receives explicit candidate values as `workflow_dispatch` inputs and emits the effective hosted/self runner matrix and values for all four input names used by `.github/workflows/tests.yml:424–431`, `:991–996` and `:1379`. Before enabling values, the authorized operator verifies a same-repository, exact non-default-ref, full successful attempt, the observed runner jobs, effective trial parameters and proposed values. Use the protected workflow identity, required matrix and attempt verifier. Require D-row evidence for the repo, trial branch and commit, run/attempt and proposed values before any operator variable update (`skills/unattended-orchestration/SKILL.md:60`). Keep the verifier read-only. Gate changes need an applicable owner Gate-Edit covering the queue and trial workflow scope before implementation.

## State and ownership

The queue job owns its observation and JSON output. Its runner may be ephemeral. Use the existing observer with an attempt-local tip ledger for the queue path and treat missing first-observed history conservatively as pending. The shared durable ledger on the controller and CI watcher remains authoritative for stalled/no-run diagnosis. Do not derive a durable first-seen time from a candidate timestamp or publish the temporary ledger to main. A retry takes a new live observation. The forge assigns, replaces and ultimately merges queue candidates and enforces required checks. A moved tip invalidates the attempt and needs a new candidate gate. This covers the final observation before reporting success. The forge owns the interval between the required check succeeding and advancing its ref (`rust/plangraph-cli/src/land/main_gh.rs::answer_for`, `::repo_and_ledger`, `skills/attended-implementer/references/operating-model.md:173–176`).

The trial owns its attempt receipt. A failed, canceled, mismatched, or superseded attempt writes no authorization. The operator owns the external variable update after recording the D-row. Independent retries require the latest exact attempt and fresh verification.

## Call paths

Call `plangraph main-state --admit --expected-tip` from the required queue job with the comparison-base binary and the event base. Bind credentials to the current repo and read-only access to ref, protection and Actions observations. Missing API access fails closed. Retain base-policy compatibility during rollout: a base predating the command extension must refuse queue freeze activation through feature discovery rather than silently succeed. Deploy the Rust reader extension before enabling the tail in a reviewed workflow commit. Preserve current PR and push selection and the live legacy guards. Run `plangraph land-train verify-runner-trial` before a change to the four named variables. It takes repository, branch, head, run/attempt and expected input tuple and returns the evidence fields for the operator. Reject trial dispatch on main before any full suite uses trial runner settings.

## Reuse

Use `main_gh::answer_for`, `main_state::observe`, `::admit` and the suite matrix from the same protected revision. Use `rust/plangraph-cli/src/land/prior_ci.rs::attempt_jobs` and `rust/plangraph-cli/src/land/go_verify.rs::full_jobs` for the trial verifier, with trial workflow and runner tuple verification under the new command. Reuse the exact-run architecture of the existing protected verifier. Make workflow YAML call the Rust decisions.

## Tests

- `required_queue_gate_refuses_unproven_main` drives the required gate with green, red, pending, unknown, unprotected and moved-tip observations, and a missing candidate base and denied API reads. Only a green exact base passes. Assert the final observation happens after the required candidate checks and fail if the base workflow omits the invocation.
- `queue_candidate_cannot_supply_repair_authority` supplies a PR body, label and status with the legacy exception string. Red main still refuses.
- `runner_trial_requires_green_exact_non_main_attempt` invokes the Rust verifier with a successful branch run as control, then main, changed variables, wrong runner matrix, fewer required jobs, a newer failed attempt and untrusted workflow identity. Base has no command for this readback. Assert the workflow sends the same effective settings to the jobs and the receipt.

## Non-goals

Preserve the existing state classification, reader dependency, protected-base and branch protection settings. Leave historical phase-finish and legacy Python paths at their existing call sites. No new recovery exception and no live variable mutation is included.

## Acceptance

Run the card command and require the queue and runner fixtures plus the shared state tests. Run the orchestrator's approved gate change against fixture outcomes before an authorized live queue readback. Serialise the workflow change with CI-AND-REVIEW-BY-CHANGE-CLASS and the other batch items that name the workflow. A class-specific fast queue run still has to prove its live comparison base green.

Planning estimate. 39,000 routing tokens.
