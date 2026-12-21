# LE-ACCEPTED-HEAD-DROPPED-FROM-TRAIN-ON-CHECKS-NO-WRITER-OR-SEAT-RAN

Require equivalent per-part checks before queue admission

- plan_source. Supplied plangraph item brief, sb14-1102, ordered 2026-12-21 at 12.33 UTC.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 627eddac737c1ae990aaba22da1f44b38c84ab4c21c5cb111739561edcb5ca85
- tree SHA-256. 60b41b3d5381004bd2b956f264a7c26151832e050d50bfb6c33a42b58ea3c9df
- evidence_after_deploy. Over seven days record each main-bound PR candidate's check labels and each queue refusal's check and writer coverage. Require zero late per-part failures attributable to unrun listed checks.

## Objective

Give writer checks, the push gate and current merge-candidate preflight one inventory for every applicable per-part landing check.

## Decision sources

`AGENTS.md` supersedes the historical train as the normal landing path. The PR #1478 incident adds merge-group-only Postgres shards to the contract. `docs/specs/CI-TRAIN-REDS-FOUND-BEFORE-CI.md` owns replay of prior known reds. This item owns parity with current applicable checks including those with no prior failure. `docs/specs/CI-RUNS-ONCE-PER-TREE.md` governs reuse of hosted suite proof. Host skips never yield green proof for a required suite.

## State and ownership

Use the shared Rust gate inventory to name check identity, applicability, environment prerequisite and candidate bound evidence. Bind the verdict to the exact repo, head, base and candidate tree through the existing receipt. Store one result for every selected check, including failure and named unavailability, with exit status and timestamps. A missing target environment leaves a required proof pending until approved evidence arrives for the same candidate. Reject stale/wrong-identity and duplicate rows. Record queue failure attribution with check and writer's prior CHECK state.

## Call paths

E1. Plan writer and merge-candidate checks in `rust/plangraph-cli/src/fast_check_lane_gate.rs::steps` and `rust/plangraph-cli/src/fast_check_lane_gate.rs::candidate_steps`. Verify the hosted selector's comparable suite inventory, with a guard for future drift. E2. Use the active Rust push door at `rust/pg-hook/src/pre_push.rs::run_with_prior_ci` to read required results. E3. Validate candidate admission through `rust/worker-core/src/fast_check_stamp/landing_gate/candidate.rs::require_green` and report queue failure attribution in the CI Watch path. Preserve the mandatory joined-candidate checks. Verify that the pre-push consumer uses the receipt for the candidate that was actually checked, and that multiple unrelated parts cannot reuse an unmatched proof.

- E1. Writer and candidate plans.
- E2. Installed push receipt.
- E3. Queue admission and attribution.

## Reuse

Use existing selector flags under `rust/plangraph-cli/src/ci_select`, the existing fixed regressions inventory at `rust/plangraph-cli/src/land/join_regressions.rs::run`, and current receipt identity. Keep the retained Python tools as read-only inputs. No new hosted workflow is needed for the verification-only default. Attribute failures with `rust/plangraph-cli/src/ci_watch/open_heads.rs::part_failure_owners` and verify writer evidence at the same PR head.

## Tests

- X1. E1, new. `rust/plangraph-cli/tests/fast_checks/merge_candidate.rs`, Cargo target `fast_checks_foreign_repo::merge_candidate::candidate_preflight_covers_seeded_per_part_failures`. Covers B1. Run the production route with stale example, bare Python subprocess and ungated Unix import fixtures and prove each is refused with exact check identity even on Linux.
- X2. E2, new. `rust/pg-hook/tests/per_part_check_inventory.rs`, Cargo target `per_part_check_inventory::push_refuses_missing_required_per_part_check`. Covers B2. Exercise a missing Postgres receipt, a named unsupported host result and a matching successful receipt through the installed push gate.
- X3. E3, new. `rust/plangraph-cli/tests/fast_checks/merge_candidate.rs`, Cargo target `fast_checks_foreign_repo::merge_candidate::queue_receipt_records_writer_coverage_for_each_check`. Covers B3. Prove missing or stale candidate proof is refused and the queue attribution includes the writer label and status for a seeded failure.

## Non-goals

Keep merge-group required checks and historical failure replay in their existing owners. A host with no suitable environment can consume independently verified receipts.

## Acceptance

Run the Rust card checks and confirm all incident classes are detected before ACCEPT counts toward admission. The seven-day production window must observe real candidates and zero drops on listed checks with qualifying writer and push proof.

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Writer preflight reports the three seeded failures with their check identities. | X1 |
| B2 | E2 | The push receipt refuses missing required coverage and accepts valid proof. | X2 |
| B3 | E3 | The exact candidate verifier records the writer's matching check when the queue refuses a part. | X3 |

## Questions

- How should queue-only suite proof be supplied before admission? Option A (default) would require a matching exact-candidate receipt from a capable build host, with unsupported local hosts reporting pending. Option B would approve extending the production PR workflow to run the applicable missing suites before admission.
