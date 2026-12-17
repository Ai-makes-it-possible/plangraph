# CLAIM-IS-CONDITIONAL-ON-THE-APPROVED-SPEC-REVISION

- plan_source: Accepted pipeline plan v1.1, §5 F1, §§7 and 12; D-e, MAP2 F1, keeper done criteria, K2 and plan review r1–r4.
- base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430 (main after phase 1 readiness; stack on the M1 Keeper-credit Rust transport under D-7251 if that producer is unlanded).
- card SHA-256: 6a9f41346e3db146bfbbcc5e420fa62293042151156d55871ee23da304ccda65
- tree SHA-256: 56e7ee9b3d141cff878f67b1570f35db27cf2b7e4aaeabec4a7bf1d4e121e19d
- evidence_after_deploy: After owner restart approval and independent verification, attach the pilot feeder skip rows and event sequence plus exact export, restored snapshot and reader parity summaries.

## Objective

Pilot an immutable keeper goal document whose accepted revision controls the approved spec packet used by a fresh claim.

## Decision sources

D-e makes keeper the eventual authority. Until separate ledger cutover, the accepted plan at its pinned private data commit governs scope and owner decisions, while keeper governs live status, specs and priorities. The pilot goal record carries that pinned plan and reads exact source bytes from a private import bundle. K2 §§2–5 is confirmed by `src/plangraph/keeper/schema_pg_baseline.py`, `src/plangraph/keeper/schema_pg.py` and `rust/plangraph-cli/src/batch_size.rs::read_design`: current definition history is distinct from an immutable document, and a design reference has no approved packet pin.

Store version 1 records keyed by qualified goal and immutable revision, with parent, canonical Markdown bytes/digest, ordered member keys, manifest of named Markdown/card/tree digests or explicit no-spec eligibility, pinned decision IDs and publisher provenance. Use byte-length constraints and reject dangling or conflicting membership. Draft import never makes a revision effective. A unique authenticated operator acceptance decision row naming goal, revision and payload digest freezes it. Verify the decision's role and identity from the keeper principal, then record the acceptance and advance the goal's approved pointer in one transaction. Historical accepted bytes remain readable by revision. Reuse existing decision evidence resolution during the pilot; no decision ledger flip.

A claim request carries the ready view's expected goal revision and, when specified, approved spec digest. The canonical claim transaction compares both under the same lock as its ready-state transition. A testable item with no spec is claimable and is pinned as such. An item referencing an unapproved or broken packet is refused with a typed skip reason. The feeder only launches an unspecced pilot item when its typed ready metadata also supplies an independently approved allowlist and test command. A manually claimable item without those dispatch fields is skipped by the feeder. Preserve `only_an_item_with_a_spec_write_set_is_claimed_and_its_card_carries_files_and_a_lane` for legacy entries and extend it with the explicit pilot control. Existing claims retain their stored pin and launch from those exact bytes even after new approval. New claims with old pins refuse before writer or lease creation. This resolves the older keeper criterion that described skipping every unspecced item.

## State and ownership

Keeper owns staged revisions, approved pointer, revision/acceptance events, claim epoch and optional pin for each epoch. Store immutable bytes once under the goal revision. Existing transaction and event serialization determine lock order (goal current row, then item key order for batch, then claim event). Dry run only validates a bundle. Conflict rolls back acceptance or the whole batch claim. Commit-before-response retries reuse the existing authorized result; stale epoch, another claimant or absent proof refuses. Backup/restore checks use retained pins without replaying acceptance or creating new claims. Pre-pilot data and pre-existing in-flight claims have no pin and stay on their original compatibility path. A post-enrollment claim may not enter that path.

## Call paths

The Rust `keeper plan` ingress exposes stage, accept, show by revision, export and restore-check. The existing authenticated keeper gateway transports the same model for HTTP and MCP. Feeder, native batch, worker single/batch/schedule and manual claim clients share the same transaction hook for the pilot goal. F1 ports claim, claim_batch, worker claim and ready to the common Rust ingress using M1's authenticated transport in `keeper_policy/seat_ingress.rs`. F1 owns the new `keeper_policy/plan_ingress.rs` handler. Add an optional expected pin on requests and optional applied pin on existing claim envelopes. Use the existing claim event/lease/epoch semantics and preserve the old response for nonpilot items. Use its registered project ID and alias/auth resolver for each. Legacy claim routes must reach the hook or be refused by the keeper database transition guard for enrolled goals; the guard belongs to the same Rust schema module and only accepts a transaction whose verified expected pin agrees with approved state. It has no new claim implementation. An old consumer may still read immutable history and retry an already acquired epoch. The brief assembler reads packet bytes by claim pin, rehashes them before launch and leaves legacy unpinned items on their current criterion. Acceptance D25 is a recorded plan-revision decision with D23 readback, not a review vote or permission to close a code item. Both existing checks stay in their owners.

## Reuse

Reuse M1's authenticated Rust ingress, the keeper event chain, claim transitions and current transaction/retry helper. M1's keeper-credit spec defines `keeper_policy/seat_ingress.rs` for seat-specific operations. Reuse its authenticated transport, error envelope and transaction boundary. F1 supplies the claim-specific operation and the versioned export used by F3. The deployment authority installs the Rust claim route before pilot activation. Use `rust/plangraph-cli/src/batch_spec_facts.rs::render` for current packet verification and `rust/pg-keeper-backup/src/pg.rs` for verified restore. Use the existing snapshot authorization for export and public/private selection. Read K2 alongside current keeper sources for independent review. D-7250 permits only deletion or one Rust call line if a later authorized port must change Python. The present write set has no Python edits. Protected claim/approval guard changes require `Gate-Edit: D-7247`.

## Tests

- `keeper_plan_export_restore_and_reader_parity` drives Rust CLI and API/MCP through a transaction fixture, accepts only the owner row, imports/export/restores the same approved bytes and shows equality through plan, ready, claim and brief readers. Verify that a corrupted archive, wrong digest or unauthorized actor never changes the approved pointer.
- `keeper_plan_revision_fences_new_claims_only` drives real single, batch, worker and feeder claim/launch paths. Accept revision A and claim, accept B while A runs, confirm A continues from A's digests, reject a stale new claim with no event, and accept a fresh B claim. Race either update order, repeat a dropped acknowledgement and verify stable epoch. Cover direct legacy claim refusal after enrolling, plus the old compatibility control.
- `feeder_skips_broken_packet_and_claims_testable_unspecced_item` drives the feeder and actual enrollable ready view. Verify a planned skip, an intentionally unspecced but testable grant and a delivered pinned packet. Preserve unpinned non-pilot behavior. Main has no goal document, approved pin or claim compare hook.

## Non-goals

Ledger cutover, global enforcement, plan-page redesign, or schema deployment/restart before owner approval. Independent second-family verification is required before pilot adoption.

## Acceptance

Run the card check from the repository root. All named cases must run and pass.

`cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test keeper_plan && cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test feeder_specs && cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test keeper_events && cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test keeper_storage_schema`

The sibling card and tree name the complete write set and test targets. Use synthetic fixtures. A private evidence bundle stays outside the checkout and is supplied by argument. Attach a redacted summary with revisions, counts and outcomes.

The phase-1 capabilities manifest supplies the existing table (`b4857ed62` on alpha). Extend it once landed. This is the first P3 item.

Ship with: none (F1 is the phase's initial reviewed delivery and requires separate restart approval)
