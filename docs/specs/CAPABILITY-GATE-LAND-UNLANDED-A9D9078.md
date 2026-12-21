# CAPABILITY-GATE-LAND-UNLANDED-A9D9078

- plan_source. Supplied keeper digest for `plangraph:CAPABILITY-GATE-LAND-UNLANDED-A9D9078` in batch sb19-1102. SHA-256 of the reviewed input dc4912d2bd561d88311a02138e2fa7ae8172d762d4b1bb23c56de72137803af4
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 8f3d447a6399e360ee14aa6ff4ceb7dfc0ac3733bee5d8e2a14f2f3a9fb0bc82
- tree SHA-256. 95f539bde977ac2bba6276f48c244a779d9ae43f79633836406aff7d3d9ac2cf
- evidence_after_deploy. Record a PR CI pass with two independent declarations and the pg-policy and pre-push refusals for a duplicate owner and duplicate key.

## Objective

Enforce unique capability ownership across committed source changes and per-item declarations in pg-policy, pre-push and PR CI.

## Decision sources

**Claim status: UNCLAIMABLE.** DUP-GATES and fragment migration amendments required. The card stays out of READY until the owner lands the prerequisites and the packet is amended.

DUP-GATES owns the port of the preserved Rust gate, protected artifact activation, the push hook and required CI wiring. CAPABILITIES-PER-CHANGE-FRAGMENTS currently specifies a plangraph-cli reader and base-map representation. **Prerequisites before claim**: land the shared DUP-GATES reader, approve and record a joint amendment of both incumbent specs to select pg-policy as the only reader, and bind the data migration to deliver real ownership declarations. Keep the gate dormant until the protected activation contract and real data are available. The data amendment names every migration file, verifies the baseline owners and designates a single owner for those writes.

## State and ownership

Enumerate regular direct-child TOML blobs from the exact checked Git tree in lexical order. Keep relative declaration provenance through the existing ownership rules. Two files with the same public key fail with both paths even if their values match. An invalid proposed fragment cannot erase a previously declared owner. A second implementation is rejected with the canonical owner. Require at least one real migrated owner and alternate to be validated at activation, using a pinned committed tree.

## Call paths

Extend the single committed-range reader and its blob enumeration after DUP-GATES lands. DUP-GATES owns unpackaged push invocation through `tools/hooks/pre-push::commit_gate` and CI activation. The owner amendment must bind explicit base and tested head for PR and joined merge-group events, including docs-only changes and two independently green PRs that conflict on their joined head. On the pinned base `rust/plangraph-cli/src/ci_select/gate.rs:14` declares static commands, `rust/plangraph-cli/src/ci_select/gate.rs:103` pins the list, and `.github/workflows/tests.yml:352` dispatches repository guards on PR events only. If the owner extends that driver, update its exact list and argument tests in the same owner change. A Gate-Edit D-id controls the protected hook and workflow edits in the owner lane.

- E1. Exercise `independent_fragments_pass` at its entry point described below.
- E2. Exercise `joined_duplicate_key_names_both_paths` at its entry point described below.
- E3. Exercise `fragment_owner_drives_second_implementation_refusal` at its entry point described below.

## Reuse

Use DUP-GATES's ownership scanner, protected artifact selection, push entry and CI activation. Extend its sole reader after the prerequisite amendment eliminates the competing plangraph-cli registry design.

## Tests

Every named test below is new. The renderer’s `changed` marker applies to every test added by this implementation. The per-test annotation gives the file status.

- X1. E1, changed. cargo target capabilities_fragments::independent_fragments_pass. Asserts B1's outcome. `rust/pg-policy/tests/capabilities_fragments.rs` (new test, new file).
- X2. E2, changed. cargo target capabilities_fragments::joined_duplicate_key_names_both_paths. Asserts B2's outcome. `rust/pg-policy/tests/capabilities_fragments.rs` (new test, new file).
- X3. E3, changed. cargo target capabilities_fragments::fragment_owner_drives_second_implementation_refusal. Asserts B3's outcome. `rust/pg-policy/tests/capabilities_fragments.rs` (new test, new file).

## Non-goals

Keep source discovery, trusted installation, hook edits and required CI wiring under DUP-GATES. Keep declaration file creation under the coordinated migration card.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Run the owner gate on committed real-root layout fixtures. Independent declarations pass and duplicate or empty ownership inputs refuse. | X1 |
| B2 | E2 | Evaluate a joined head made from two independently passing fragment changes. Assert both paths appear in the refusal. | X2 |
| B3 | E3 | Run the canonical checker across a new source implementation with an existing fragment owner and assert the owner diagnostic. | X3 |

Run the card check from the checkout root.

```sh
# X1 independent_fragments_pass
# X2 joined_duplicate_key_names_both_paths
# X3 fragment_owner_drives_second_implementation_refusal
if true; then printf '%s\n' 'UNCLAIMABLE - DUP-GATES and fragment migration amendments required' >&2; exit 1; fi
```

The activation check must run each named executable case with its exact target and test filter and require a passing result for each X row before release.
After both prerequisites land, activate this delta with cargo test --locked --manifest-path rust/Cargo.toml -p pg-policy --test capabilities_fragments. The owner integration checks must also prove protected pre-push and PR/merge-group parity on an actual migrated catalog.

The heldout check carries the same hold. At activation replace it with an independent regression for this card’s declared risks and require a named passing result.

## Open questions

- Q1. Which rollout order should the joint amendment record? Options are land the reader dormant and activate with the migrated declarations, or land reader, data and activation together under the authorized owner. Default is the dormant reader followed by a protected activation after data readback.
