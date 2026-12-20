# FEEDER-BRIEF-LANE-CHECK

plan_source: supplied keeper digest, pr5 replan slice, and D-7220
base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a
card SHA-256: 5e0842cdb977a8047ed7592de21c9e67266338d2d28a84871e60575c5d4b1d50
tree SHA-256: 9c2a566cea4eb53b5e911fd4c229d7fbaf18e80d31ca9cfd7529bdde47775727
evidence_after_deploy: Show a shadow tick and guard response for the same held seed and held batch member.

## Objective

Filter the feeder's would-start and live batches through the spawner lane guard before claiming any item and carry an explicit override through its card and typed brief.

## Decision sources

The pr5 replan under D-6826 fixes the seed/member behavior and requires the native lane-check dependency. The base still exposes `lane-admit` in `rust/pg-spawnd/src/lane_admit.rs::execute`. Wait for the protocol in `docs/specs/LANE-GUARD-SPAWNER-NATIVE-CLI.md` E1. Preserve D-7220's deployed dry-run-only feeder policy. The existing known-run and file-overlap filters remain in force. `rust/plangraph-cli/src/feeder/workflow.rs::tick` currently renders the dry brief before any query to the authoritative lane guard.

## State and ownership

The spawner owns live-lane facts and any actual reservation. The feeder calls its bounded read-only check and owns existing keeper claim/compensation after filtering. Check the entire candidate in selection order before the first claim. A held seed ends the tick and identifies the holder. A held non-seed is removed with `lane_held_by:<lane>`, and contributes no files or metadata to the final card. Treat a malformed response, timeout, missing binary or unrelated guard failure as infrastructure refusal for the tick. Never free an admitted run's claim on uncertain start. The spawner's reserving path still arbitrates a race after the check.

## Call paths

In `feeder/adapters.rs` implement `Launch::lane_holder` via the supported `pg-spawnd lane-check --no-reserve` protocol and existing deadline helpers, with a typed accepted, held, or unavailable result. Require the returned holder on a collision; exit 2 alone does not prove which lane holds the key. Call from `workflow.rs::tick` before either the dry or live arm, and from the older single-item `feeder::dispatch` / `spawn` path if retained. Runtime mode uses the real guard and fixtures inject typed results. Render from the filtered list, with cards, claims and typed items on the same key set. Update batch-reason metadata for a reduced batch. A one-item override uses the one-item typed rendering path so it reaches the input as well as the card.

Read and validate the optional single-line override from `Policy.lane_override` once. Put the same value in `card.lane_override_reason` and typed `run.lane_override` for both modes when applicable, as accepted by the preceding lane-check spec. Keep derived spawner admission fields owned by the spawner. Ordinary one-item brief behavior stays on its existing path when no override is present.

## Reuse

Use `feeder/workflow.rs::claim_batch`, `release_held`, the shared spawn-card builder and `rust/pg-spawnd/src/batch_writer_brief.rs::render_input`. The dropped historical `render_admitted` wrapper is absent on the base, and the production renderer keeps one call path.

## Tests

Drive the real `tick` and single-item entry through Rust tests for a held seed, dropped member, identical dry/live filtering, one- and multi-item override serialization, and disabled/blank override validation. Verify all guard calls precede the first claim, refused and dry paths never claim or create a status file, and the adapter refuses invalid exit, payload or timeout. A post-check spawner refusal must exercise the existing claim compensation, and an uncertain launch must preserve its claims.

## Non-goals

Changing the lane guard protocol, native reservation logic, claim ownership and the dry-only production rollout.

## Acceptance

Run the Rust feeder batch and adapter tests from the card. Deployed evidence is a shadow tick naming the same holder as the guard and omitting that member from the proposed launch.
