# LAND-SEAT-BOUND-TO-DIFF

- plan_source. Supplied item `plangraph:LAND-SEAT-BOUND-TO-DIFF`, owner words D-7358 and D-7360 (2026-12-21), relayed in the spec brief.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`.
- card SHA-256. `c223f2992c3c6e4ac1e6fa8d78db2fde9353b19ef447c9ea96da80d6d772924f`.
- tree SHA-256. `57a958a9e8c4da0ca041e3dff9ccb80d5ad33dfb8470bb3118c1cfe9a727e115`.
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

- E1. Land merge-body and keeper manual or automatic merged close.

Use the same canonical identity at dispatch and for each verified landed contribution. Wire land merge-body and keeper manual merged close plus automatic preview/apply to that rule. Install a Rust wrapper at `WaiverMixin._merged_backfill` using the class-binding pattern in `bind_delivery_gate`. Invoke the original once to retain introducing-part attribution, transcript proof, refusal mapping and per-head family accounting. The existing spawner lookup is the statement at lines 459 through 461. Before returning its result to either caller, recheck each accepted spawner seat through the existing trusted-reader predicate, supplying the independently derived expected binding for its run and cited part. Require the same serving identity and coverage. Leave validated transcript seats on their existing proof path. Classify witness sources from verified provenance and refuse ambiguity. Fail closed on missing, changed or unreadable binding. Keep Python source frozen (`src/plangraph/keeper/store_waiver.py:417`, `src/plangraph/keeper/store_waiver.py:459`, `src/plangraph/keeper/store_waiver.py:461`, `src/plangraph/keeper/store_waiver.py:462`, `src/plangraph/keeper/evidence_spawner.py::review_seats`, `rust/pg-seat-evidence/src/main.rs:178`, `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/delivery.rs::bind_delivery_gate`, `rust/plangraph-cli/src/land/merge_body.rs:168`).


## Reuse

Depends on LOCAL-SPAWNER-RECORDS-FORGEABLE-BEFORE-REQUIRE-SEATS for producer acceptance. Move the existing canonical raw-diff implementation into worker-core for both callers. Reuse introducing-merge reachability, Plan-Item attribution, trusted record resolution and per-part seat accounting.

RIN-LEDGER-ARCHIVE-FLIP owns the generated docs-map fragments for this batch and the shared edits to `docs/keeper-operations.md`. Include the mapped documentation and the implementation changes it covers in the same checked landing range. See the scope table in the archive spec.

## Tests

- X1. E1, changed. cargo target land_seat_diff::merged_close_requires_independent_diff_binding. Asserts B1's expected result. Fixture `rust/plangraph-cli/tests/land_seat_diff.rs` (new). Drives manual and automatic close on the same real temporary Git history. A valid full binding counts. A missing binding or one for another base at the same head fails even when the record's two copies agree. This catches the baseline path accepting shape or self-consistency in place of an independent expected binding.
- X2. E1, changed. cargo target land_seat_diff::batch_review_survives_unchanged_merge_only. Asserts B1's expected result. Fixture `rust/plangraph-cli/tests/land_seat_diff.rs` (new). Drives merge-body generation and keeper close across an unchanged merge, a modified integration contribution, and an uncovered sibling. Include binary and mode-only changes and verify per-item scoping.
- X3. E1, changed. cargo target land_seat_diff::stale_binding_between_preview_and_apply_refuses. Asserts B1's expected result. Fixture `rust/plangraph-cli/tests/land_seat_diff.rs` (new). Drives the preview/apply entry points with a changed verified landing input and checks that no close or counted witness is written on refusal.


## Non-goals

New review transport, changes to required family counts, historical record writeback, and a replacement for the train replay artifact.

## Acceptance

| ID | Entry point | Observable result | Checks |
| --- | --- | --- | --- |
| B1 | E1 | The exact reviewed contribution keeps its valid seat. Stale, missing, or altered evidence refuses. | X1 X2 X3 |

Run the card check. An exact passing seat clears the missing flag for its covered part only. Changed, missing, ambiguous and stale coverage yields the existing optional flag or strict refusal and a specific diagnostic.
