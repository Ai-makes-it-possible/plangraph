# LAND-SEAT-BOUND-TO-DIFF

- plan_source. Supplied item `plangraph:LAND-SEAT-BOUND-TO-DIFF`, owner words D-7358 and D-7360 (2026-12-21), relayed in the spec brief.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`.
- card SHA-256. `8a5a0ac2420c9fc01621993fb00a09bc08a76b5602aa5a6cb33f3b673780c558`.
- tree SHA-256. `db47df035de7d8b7b579c3c87cc2790790b07f66b0da1a2dd3c5b593048515a8`.
- evidence_after_deploy. Record one successful multi-part close and a refusal after a reviewed change is altered, with only public or redacted identifiers in the evidence.

## Objective

Count a stored review seat only when its reviewed diff matches the independently verified diff for the landed item or part.

## Decision sources

- D-7358 and D-7360 require a seat to count only for the exact reviewed diff. Spawner dispatch already binds a full review to a base, head and SHA-256 of canonical raw change records. The reader checks consistency between copies on the witness and can compare an expected binding when one is supplied. Merged close supplies cited heads and run IDs today. An expected binding must come from independently checked repository/range evidence, not from the witness claiming it (`rust/pg-spawnd/src/cli_review_binding.rs::Dispatch`, `rust/pg-spawnd/src/cli_review_binding.rs::binding`, `src/plangraph/keeper/evidence_spawner.py:172`, `src/plangraph/keeper/store_waiver.py:426`).
- Preserve item membership, exact recorded completion head, trusted source, family coverage and attributed part ranges. For a normal PR use the reviewed head and the verified landing lineage. For a batch use the introducing merge and the attributed part range for each cited head. Check that the actual landed contribution preserves all reviewed changes. A later merge that preserves the reviewed contribution and the existing head citation can retain the seat. A changed path, object or mode inside that contribution or ambiguous range requires new evidence (`docs/KEEPER.md:503`, `src/plangraph/keeper/store_runs.py::_merged_cited_parts`, `rust/plangraph-cli/src/land/merge_body.rs::check_body`, `rust/plangraph-cli/src/land/delta.rs`).
- **Q1. Which range evidence is authoritative when a queue merge, squash or rebase changes commit identities?** Options are to require reconstructable part attribution plus the original reviewed head, or authorize equivalent patch reuse across rewritten heads with separate trusted mapping. Default to the former. Refuse an ambiguous range and obtain a new seat for the new range.
- **Q2. How should historical records without a full binding count?** Options are a new review or independently documented reconstruction when retained evidence proves the exact originally reviewed input. Default to a new review. Advisory path selections cannot substitute for a counted full-diff seat.

## State and ownership

Spawner stamps and confirms the reviewed range. Keeper derives the expected range from verified git and landing evidence at preview and again before apply under existing close discipline. Store the verified witness with the existing close evidence, keeping the historical record immutable. A stale or unreadable binding yields the current missing or strict refusal result. A crash leaves either the original item state or a committed single close. Keep the existing train replay evidence contract for integration changes (`docs/KEEPER.md:404`, `src/plangraph/keeper/store_waiver.py::WaiverMixin._close_merged`, `rust/plangraph-cli/src/land/delta.rs`).

## Call paths

Use the same canonical identity calculation at dispatch and when checking each landed contribution. Wire land merge-body validation and keeper manual merged close plus automatic preview/apply to that shared rule. Resolve each `Review-Run` using trusted run custody and its cited part HEAD, then compare against the independently derived range for that part. Preserve the existing native keeper-policy delegation boundary and replace the legacy acceptance branch with the permitted Rust delegation. Keep an unaffected sibling independently eligible and require a witness for an uncovered item contribution (`rust/plangraph-cli/src/keeper_policy.rs::run`, `rust/plangraph-cli/src/land/merge_body.rs:168`, `src/plangraph/keeper/store_waiver.py:425`, `docs/KEEPER.md:503`).

## Reuse

Depends on LOCAL-SPAWNER-RECORDS-FORGEABLE-BEFORE-REQUIRE-SEATS for producer acceptance. Move the existing canonical raw-diff implementation into worker-core for both callers. Reuse introducing-merge reachability, Plan-Item attribution, trusted record resolution and per-part seat accounting.

## Tests

- `merged_close_requires_independent_diff_binding` drives manual and automatic close on the same real temporary Git history. A valid full binding counts. A missing binding or one for another base at the same head fails even when the record's two copies agree. This catches the baseline path accepting shape or self-consistency in place of an independent expected binding.
- `batch_review_survives_unchanged_merge_only` drives merge-body generation and keeper close across an unchanged merge, a modified integration contribution, and an uncovered sibling. Include binary and mode-only changes and verify per-item scoping.
- `stale_binding_between_preview_and_apply_refuses` drives the preview/apply entry points with a changed verified landing input and checks that no close or counted witness is written on refusal.

## Non-goals

New review transport, changes to required family counts, historical record writeback, and a replacement for the train replay artifact.

## Acceptance

Run the card check. An exact passing seat clears the missing flag for its covered part only. Changed, missing, ambiguous and stale coverage yields the existing optional flag or strict refusal and a specific diagnostic.
