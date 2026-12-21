# LE-CLOSES-TOKEN-LEAVES-TIER-NONE-ITEMS-IN-REVIEW-AND-CLOSE-NEEDS-THREE-STEPS

- plan_source. Supplied keeper digest for `plangraph:LE-CLOSES-TOKEN-LEAVES-TIER-NONE-ITEMS-IN-REVIEW-AND-CLOSE-NEEDS-THREE-STEPS`.
- base commit. `38e38aaee`.
- card SHA-256. 04466bd80255cf535780fdf48b2b1964d76bebd32d61e21d464d513f908a2e22
- tree SHA-256. 44a8105c27f9acb55c2f02ab03f8b0770737c786eae62bc41b08a7be2ed35f9c
- evidence_after_deploy. Record a synchronized decision-only canary with one applied decision, one close transition and the pass output. Include a blocked example with its explicit refusal code.

## Objective

Apply a merged Closes token to an eligible tier-none item in one sync pass or report the exact blocker.

## Decision sources

D-6997, D-7000 and D-7003 are the historical closure sequence. The sync distinguishes bare Closes tokens from keyed commit evidence (`tools/md_sync_dclose.py:24`, `tools/md_sync.py:8`). A bare token supplies intent for an eligible tier-none item from a merged decision. Preserve the stricter keyed-commit route and seat/deploy enforcement. Pair with LE-DECISION-ONLY-ITEM-CLOSE-PATH for shared close authority, with merge sync providing orchestration only.

### Open questions

- Q1. Which protected token proves bare-token authority? Default: require both Closes and exact CLOSE until a ruling explicitly gives bare Closes equivalent authority for declared decision-only items. Alternative: approve bare Closes for the md-sync path only. Under the default, log the missing CLOSE token in the same pass.
- Q2. Where does the native sync join production? Default: port the current md-sync decision-close step and bind the Keeper transaction before dispatch. Alternative: move the step to the protected merge-close consumer with cursor and replay parity. Confirm the deployment caller and add its write paths.

The defaults below the choices are proposals for the driver. Confirm them before dispatch and update affected paths if the selected option changes the interface.

## State and ownership

Process each item independently under the same pinned merged row and current item epoch. Persist evidence and close atomically, or return an explicit per-key refusal without an orphan proof. A replay returns the existing close receipt for the same row and item. Any required seat, deploy obligation, live evidence or exact decision proof that is missing is logged with its exact code. Keep a still-blocked item visible in review when that is its valid state. Read no-deploy status from an explicit structured field on the row or an authoritative existing no-deploy disposition.

## Call paths

The production md-sync decision step consumes the pinned rows and calls one apply operation carrying the decision and scoped item key. Use the native policy dispatch once the launcher and authoritative Keeper endpoint are wired under Q2. The old legacy state projection must not be the terminal result of processing an eligible row.

## Reuse

Reuse the protected row parser semantics in `src/plangraph/keeper/evidence_decisions.py::parse_rows` and the verified close transaction contract in `src/plangraph/keeper/store_decision_close.py::close_decision` through its supported service boundary or its native port. Keep row parsing shared with the direct close path.

## Tests

- E1 · new · `rust/plangraph-cli/tests/keeper_decision_sync.rs` · `merged_closes_token_finishes_in_one_sync_pass`. Run a real merge-pin fixture through the sync step twice. Assert one done transition, evidence bound to the row and valid no-deploy reason.
- B1 · new · `rust/plangraph-cli/tests/keeper_decision_sync.rs` · `merged_closes_token_logs_precise_missing_proof`. Drive missing decision or live evidence, missing seat and deploy-required fixtures, plus an unmerged row. Check stable blocker reasons and no improper done events.

## Non-goals

Preserve review tiers, explicit commit-token closes and the protected decision source.

## Acceptance

Run the card’s `check_cmd` and require each named case to run and pass. Record the live evidence listed above.

Schedule the underlying decision-close authority before sync orchestration unless the two items share one reviewed writer scope.

Update the mapped reference docs and the capability entry, and add the item changelog fragment. Map new source in `docs-map.d/<fragment>.map`.
