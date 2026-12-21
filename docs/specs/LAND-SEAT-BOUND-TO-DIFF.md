# LAND-SEAT-BOUND-TO-DIFF

- plan_source. Supplied item `plangraph:LAND-SEAT-BOUND-TO-DIFF`, owner words D-7358 and D-7360 (2026-12-21), relayed in the spec brief.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`.
- card SHA-256. `78af11d6709091475b358ebd323198df0d679a497a3513482018b93d1918bf2f`.
- tree SHA-256. `d940826369209f131abd2c81c2434a6ffe621d51dcc67ced1649042f1e9ae027`.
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

Use the same canonical identity at dispatch and for each verified landed contribution. Wire land merge-body and keeper manual merged close plus automatic preview/apply to that rule. In `WaiverMixin._merged_backfill`, retain the Git/head and introducing-part attribution, the decision row text, transcript verification and the per-head family accounting. Replace only the three-line `witnessed.extend(...review_seats(...))` statement with one call into the registered Rust landed-seat method. That method receives the scoped item, original landing/part heads and citations, legacy decision text and permission flags. It derives the expected diff independently, then invokes the existing trusted-record predicate for each expected binding through the existing store adapter, and returns only verified spawner seats. Keep the current refusal mapping and transcript checks. No Python implementation of the comparison (`src/plangraph/keeper/store_waiver.py:417`, `src/plangraph/keeper/store_waiver.py:457`, `src/plangraph/keeper/evidence_spawner.py::review_seats`, `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/delivery.rs::bind_delivery_gate`, `rust/plangraph-cli/src/land/merge_body.rs:168`).

D-7207 and the D-7358 valve permit the narrow deletion and one-line Rust call only when necessary to unblock a merge. The four-line budget counts the deleted lines and the replacement together against the cap of ten changed Python lines per PR. The installed Rust keeper service binds the callable before enabling the path. Use the existing merged-close fixture to verify the binding and failure path; `src/plangraph/keeper/store_close.py:504` shows the existing one-line keeper policy boundary.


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
