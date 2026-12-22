# PLACEMENT-R9-SESSION-LAUNCH

plan_source: Supplied item contract for plangraph:PLACEMENT-R9-SESSION-LAUNCH, batch sb11-1102
base commit: 38e38aaee
card SHA-256: 933a447cef39f863b2450d1ecaa298ebd04a8cf1b2f0064103a6b74cd6065584
tree SHA-256: 4d0181fa2ed41fdc4597fb6fce4a9ad42dbe7a335ad9adbe28e7892a4a150762
evidence_after_deploy: Attach the 57-row parity cross-reference, interruption fixture outputs and a shadow log with no unexplained diff. Attach one Q6 record each for the workstation, the Dell worker and the shared coding host, with one quiet swap at a time. Verify the rollback window, old session MCP tools disabled at the approved step and separate authorization per SHA.

## Objective

Finish audited launcher parity and the authorized host-by-host Rust session swap.

## Decision sources

Spawn plan v9 steps 3–4 and amendment 1 supersede rev 6.4 for R9. The Rust session verb, SSH transport and parity fixtures are present under `rust/pg-spawnd/src/session/` and `rust/pg-spawnd/tests/fleet_launch/`. D-6531, D-6548, D-6592 and D-6598 govern the swap. The final shared coding-host swap is the recorded open prerequisite in the supplied digest.

Q1. Are the annex A mapping, Q0 through Q6 procedure and host receipts available from the attended owner? Choose between use the approved procedure and verified existing receipts, or leave the rollout blocked until the owner supplies them. The proposed default is to verify and reuse the receipts that exist. The digest supplies neither the individual annex rows nor the Q0–Q6 actions.

## State and ownership

The launcher runs in the caller process and preserves the one existing counter file, role lock, pending record, parent/children and launch ledger layout. Watchdog-delegated launches preserve their lock exception. Preserve the historical SSH form, no host ranges and no L2 placement. Reuse the interrupted-launch proof and any proved target ownership. Keep the legacy launcher available beside the wrapper for seven days after each authorized swap.

## Call paths

E1. Verify `rust/pg-spawnd/src/session/mod.rs::run` with the existing golden suite. Map the fixture evidence to each of the 57 annex rows, including CLI argv, policy and role refusals, Claude args/env, counters, ledger, pending recovery, parent/children and remote launch. Compare real legacy launches to isolated Rust dry runs during shadow and retain the mismatch record. Add an explicit fixture assertion that failed-before-init and resumed launches preserve the same saved counter and pending record shapes on the local and forwarded paths. Publish the audited fixture and rollout evidence index in `docs/spawner-sessions.md`.

## Reuse

Use the landed Rust verb and fixtures. If a fixture or shadow mismatch reveals a code gap, record the owning path and exact discrepancy for a scoped parity fix before proceeding. Host switch actions are executed from the approved procedure by the attended owner.

## Tests

- **E1**, new test in a changed file, `rust/pg-spawnd/tests/fleet_launch_parity.rs`, `verify_interrupted_launch_fixture_projection` drives installed session verb, counter and interrupted SSH fixture coverage.

## Non-goals

No R7 quota dependency. Leave the watchdog operational throughout and keep daemon MCP cutover in R10. This card audits and records completion from the landed launcher.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test fleet_launch_parity` and the card smoke checks. Verify every listed E-row runs at its named target. Register the named fixture in the fleet-launch target's custom list/dispatch protocol. The smoke check requires both its exact listed name and the success line from its exact filtered run. Attach green CI and the item's required independent review.
