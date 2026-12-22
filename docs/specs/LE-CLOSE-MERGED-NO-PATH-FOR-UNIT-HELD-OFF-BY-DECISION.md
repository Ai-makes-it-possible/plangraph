# LE-CLOSE-MERGED-NO-PATH-FOR-UNIT-HELD-OFF-BY-DECISION

- plan_source. pipeline-plan-1112 supplied item contract and D-7457. Source identity SHA-256 f3a93fe6630c35260539df5aaedcf144b0dee9ae44b4a543e01bf47defb14696.
- base commit. b1c4eeed2d161168bef9beb39fb09daee0485c49
- card SHA-256. 3cbfbb726f4d6b088d74ad4c8d8e778637ac1e944bdd87d786343db56406c62f
- tree SHA-256. 4baa0e419a5b339268c28398381f52ec38c451324428af964ed7558bd457bab1
- evidence_after_deploy. Record the verified current decision and exact pair, or the observed protected lifted or retired disposition.

## Objective

Deliver a verified protected hold reader and record type for one exact deployment host and unit pair.

## Decision sources

The historical hold used D-6958, D-7010 and D-7014. D-7457 makes holds irrelevant to merge-to-done and moves their enforcement to deployment settlement. Land this independent reader before KEEPER-STATE-DEPLOYED-SETTLEMENT. PR 2 wires it into deployment observations and owns settlement, display and audit events. Main's `52455d0cf` and `911d97469` supply unit activation and local hold projection. `rust/plangraph-cli/src/merge_close/deploy_scan.rs:152` tests a local owner-hold display and is not a protected decision verifier. Reuse the protected decision adapter at `src/plangraph/keeper/evidence_decisions.py:410`. The earlier reviewed spec at `ac3f68330` scoped the receipt to exact pairs. Carry that requirement forward.

## State and ownership

A structured active operator decision at the pinned protected revision must name a canonical normalized unit, enrolled host or configured alias and the hold disposition. A verified hold record carries canonical host and unit, decision ID and source revision, and expiry if specified. The reader accepts only exact active scope and distinguishes a complete decision snapshot with a missing, expired, superseded or withdrawn hold from an unavailable or invalid snapshot. Local owner-hold flags, broad prose, mismatched pairs, ambiguous aliases and unverifiable decisions supply no authority. Report a retired unit as having no applicable verified hold. The reader returns observations without fetching deployments or writing state. PR 2 binds the returned record to the item, epoch, landing set and verified duties before applying settlement rules.

## Call paths

- E1. Add an independent Rust reader and public verified record in `rust/plangraph-cli/src/keeper_policy/deploy_hold.rs`, registered by `rust/plangraph-cli/src/keeper_policy.rs`. Take an already authenticated, pinned decision snapshot and canonical inventory facts as inputs. Use the existing protected source boundary at `src/plangraph/keeper/store_context.py:753` and verification seams at `src/plangraph/keeper/evidence_decisions.py:410` when the consumer obtains that snapshot. Verify the explicit normalized pair and decision activity without a database writer or the settlement module.
- E2. Expose the reader's typed result for exact pair lookup and classification. Consumers can distinguish verified held, no applicable current hold from a complete snapshot, and unavailable decision coverage. A local `owner_hold` is separate input and cannot supply protected hold authority. PR 2 handles production evaluation and can report the historical ROUTE-ORDER-D6804 decision only while D-7010 still applies.

## Reuse

Reuse the protected decision book and supersession rules at `src/plangraph/keeper/evidence_decisions.py:89` and `src/plangraph/keeper/evidence_decisions.py:528` and the canonical host roles and retirement facts in the manifest. Keep policy evaluation read-only. No Python code or change to the operator decisions repository in this implementation.

## Tests

- X1. E1, changed. cargo target keeper_deploy_hold::decision_hold_binds_exact_pair_and_never_proves_live. Asserts B1's active, absent, mismatched, superseded and withdrawn cases using the independent reader against pinned decision fixtures.
- X2. E2, changed. cargo target keeper_deploy_hold::decision_hold_and_local_owner_hold_have_distinct_readback. Asserts B2's distinction among a verified hold, a local owner hold, a retired unit and unavailable decision coverage using the record interface.

| Check | Test file | Marker |
| --- | --- | --- |
| X1 | `rust/plangraph-cli/tests/keeper_deploy_hold.rs` | changed check, new Rust test |
| X2 | `rust/plangraph-cli/tests/keeper_deploy_hold.rs` | changed check, new Rust test |

## Non-goals

The reader owns neither settlement wiring nor events. PR 2 rechecks provenance at apply, writes deployment audit events, applies withdrawal and live-proof rules, and renders the production list.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The reader returns a verified record only for the exact active protected pair. | X1 |
| B2 | E2 | The reader distinguishes absent or withdrawn authority and retired duties from an unavailable source or local owner hold. | X2 |
| I1 | E2 | A protected read-only decision snapshot yields an exact applicable pair or a verified non-hold disposition. | judged: decision authority is external to the fixture / run the reader with a protected snapshot and confirm revision and pair / sanitized reader result |

## Questions

- Q1. How should the protected decision row express a typed hold? Default is a named field `Deploy-Hold` with explicit host, unit and optional expiry, validated using the existing decision book. Alternatively extend the typed protected decisions index with the same fields. Legacy prose gains effect only after an authorized structured amendment.
