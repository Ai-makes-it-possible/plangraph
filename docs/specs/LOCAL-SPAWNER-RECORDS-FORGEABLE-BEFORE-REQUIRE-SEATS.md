# LOCAL-SPAWNER-RECORDS-FORGEABLE-BEFORE-REQUIRE-SEATS

- plan_source. Supplied item `plangraph:LOCAL-SPAWNER-RECORDS-FORGEABLE-BEFORE-REQUIRE-SEATS`, owner words D-7358 and D-7360 (2026-12-21), relayed in the spec brief.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`.
- card SHA-256. `343ef572f287ff2cc220643af28e27e9415a44208a11d279d77a80c68848a789`.
- tree SHA-256. `ba47985dfa6d80db5cb88064195bf663af85b3945b4bbc3a67bd3e52b967a964`.
- evidence_after_deploy. Replay the supplied 16-key would-close cohort and report the baseline 14 seats_missing rows, the new result for each key with a valid witness, and reason counts for remaining refusals. Use anonymized aggregate counts in public evidence.

## Objective

Give keeper a trusted terminal Rust spawner witness for each eligible passing repository review seat.

## Decision sources

- D-7358 and D-7360 as relayed require a Rust-produced stored witness usable by keeper for merged close. The 14 of 16 count is the supplied observation. Keeper already reports missing witnesses in optional mode and can enforce the seat requirement, including batch roster membership (`docs/KEEPER.md:404`, `docs/keeper/keeper-decision-close.md:154`).
- Use the actual terminal attempt, observed served model/family, passing review, clean completion, and independently established checkout binding. The current CLI finish path separates a Claude CLI model report from the request and can emit an unwitnessed result. Retry and finalization have their own paths. Preserve the provenance distinction between CLI reports and authenticated provider evidence and the keeper card risk rules (`rust/pg-spawnd/src/cli_review.rs:231`, `rust/pg-spawnd/src/cli_review.rs:349`, `rust/pg-spawnd/src/review_retry.rs::witness`, `rust/pg-spawnd/src/gateway_witness.rs::record`, `src/plangraph/keeper/store_waiver.py:460`).
- **Q1. Which eligible harnesses have a keeper-approved served-model source?** Options are to use each established source where its evidence class is already accepted, or obtain explicit approval for an additional harness evidence class. Default to the established sources, keep an unavailable source unwitnessed, and call out any route leg that cannot meet production acceptance. A requested model, a verdict alone, and caller-supplied model metadata carry no serving authority.
- **Q2. How should existing unwitnessed closes be addressed?** Options are an eligible rerun on the original diff or replay of an independently retained authoritative terminal record through the same checks. Default to rerun where allowed. Report unavailable historical evidence separately.

## State and ownership

The Rust spawner owns the terminal run record and its attempt lineage. Keeper retains custody through its trusted record directory/mirror and resolves each cited run to one authoritative host. Preserve identity, item/roster, role, terminal status and exit, observed model/family, finish, verdict, test-gaming and dispatch/completion binding. Persist once through ordinary finalization, with the same run and attempt identity on retry of delivery. A skipped attempt, receipt, dry run, pin/override, failed or interrupted completion cannot publish a counted witness. If there is no complete trusted readback, retain the existing missing/refusal outcome. The mirror is a custody boundary, so deployment must demonstrate that worktree/agent writers lack write access to the authoritative record and the delivery path (`rust/pg-spawnd/src/records.rs::annotate_item`, `rust/pg-spawnd/src/runs.rs:665`, `src/plangraph/keeper/evidence_spawner.py::SpawnerRecordAdapter`).

## Call paths

- E1. The repository or writer-run review and keeper merged close.

Drive `plangraph review --repo CHECKOUT --head SHA --seats` with the immutable range resolved by the CLI. `--run WRITER_RUN --seats` is the equivalent writer-run entry point (`rust/plangraph-cli/src/review_args.rs:78`, `rust/plangraph-cli/src/review_args.rs:86`, `rust/plangraph-cli/src/review_git.rs::writer_run_range`). Cover the ordinary native terminal attempt and any accepted fallback that completes the slot. Publish the record to the established keeper lookup, then use genuine keeper citations through merged-close preview and apply. Preserve per-family and per-landed-part policy. This item supplies the record shape and custody. LAND-SEAT-BOUND-TO-DIFF consumes that shape and owns independent landed-diff comparison (`rust/plangraph-cli/src/review_dispatch.rs::spawn_one_seat`, `rust/pg-spawnd/src/cli_review_binding.rs::completed`, `src/plangraph/keeper/store_waiver.py:455`, `docs/KEEPER.md:503`).

## Reuse

Use the current finalizer, provider call-log witness, serving-attempt check, run record mirror and keeper merged-seat accounting. The existing historical CLI test demonstrates the consumer contract. Keep its policy checks intact (`rust/pg-spawnd/src/cli_review_tests.rs::keeper_keeps_strict_binding_for_a_historical_cli_reported_record`, `src/plangraph/keeper/evidence_spawner.py::review_seats`).

RIN-LEDGER-ARCHIVE-FLIP owns the generated docs-map fragments for this batch and the shared edits to `docs/keeper-operations.md`. Include the mapped documentation and the implementation changes it covers in the same checked landing range. See the scope table in the archive spec.

## Tests

- X1. E1, changed. cargo target stored_review_witness::native_seat_closes_through_keeper_with_a_stored_witness. Asserts B1's expected result. Fixture `rust/pg-spawnd/tests/stored_review_witness.rs` (new). Drives the native repository review and both keeper merged-close paths with accepted harness fixtures. Preview has no seats_missing, apply records the witness, and strict mode accepts the eligible family set. The baseline producer does not deliver the required native evidence end to end.
- X2. E1, changed. cargo target stored_review_witness::stored_seat_requires_authoritative_terminal_evidence. Asserts B1's expected result. Fixture `rust/pg-spawnd/tests/stored_review_witness.rs` (new). Uses the same entry points and varies trusted delivery, provider observation, failed or interrupted attempts, and fallback. Only the final valid attempt is counted. Cover duplicate readback and record-mirror delay without a second close.


## Non-goals

Global require_seats activation, reducing family or risk requirements, upgrading historical evidence based on its request fields, and changing route order.

## Acceptance

| ID | Entry point | Observable result | Checks |
| --- | --- | --- | --- |
| B1 | E1 | An eligible completed seat is witnessed on the landed diff, and refused evidence cannot count. | X1 X2 |

Run the card check. Show sanitized keeper output for preview and apply on a landed fixture with the expected seat coverage, and record the post-deploy cohort comparison.
