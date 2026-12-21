# AUTOOS-OUT-S5-NAMESPACE

- plan_source. Supplied item contract, 21 December at 12.33 UTC. SHA-256 of supplied title 787c33c4789e5daa5a74d1d8ecf44d251fe26d116bc482f9ca1e87f9c3d0ad5c
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 1c1beba4117651c5c31a666b086bd44bfbea5a2d72f8d299b5fb2538e1be7115
- tree SHA-256. 676cc4e1597cabdf2c82e268f6a529b14cc3c028cbd12f8fecaab7bb1111da99
- evidence_after_deploy. Attach dry-run inventory and fixture transcripts. Any real rollout requires a separate operator decision.

## Objective

Guard host namespace relocation with verified imports, operator-owned limit paths, and retryable transactions.

## Decision sources

Use the namespace source and manifest rows from closed PR #868 as the reference. D-7207 supersedes earlier Python edit permission. The S3 cost-gate spec assigns the active limits to the installed gate's account-private `daily-gate.toml` and makes imported status insufficient for admission. The archive's non-secret daily config row describes legacy inventory only. Resolve the current private path and marker from the landed S3 and S2 contracts before dispatch.

## State and ownership

The operator owns private config, container storage, broad legacy roots and limits. The command owns only manifest-classified state and non-secret paths, a bounded migration lock, and a transaction journal or equivalent recovery record. Use one lock domain with the S2 and S3 import writers for any state this command can rename. Refuse existing legacy state with incomplete import evidence. Refuse symlink or reparse-point substitution, destination collision, path traversal and unclassified root moves. Keep active state authoritative. Retain the previous source in its archived location when the active copy pre-exists and leave a deliberate compatibility link after success. Roll back only transaction-owned effects. A conflicting change remains visible for operator recovery. Preview performs no mutations.

## Call paths

Register `plangraph namespace inventory|check|apply`. Preview runs the checks without creating roots, markers, locks or links. Require consent on mutating apply. Read the manifest explicitly for inventory. `rust/plangraph-cli/src/setup.rs::run_selected` continues to handle setup entries without invoking a namespace move. Import commands remain owned by their slices and namespace reports the specific missing prerequisite.

- E1. Installed namespace CLI.
- E2. Import-to-namespace handoff.
- E3. Namespace transaction recovery.
- E4. Installed CLI invalid invocation.

## Reuse

Use `rust/plangraph-cli/src/port_commands.rs::dispatch`, `rust/plangraph-cli/src/paths.rs::state`, same-crate `rust/plangraph-cli/src/atomic.rs::write`, and the public `rust/worker-core/src/lockfile.rs::lock_for` where the agreed lock contract uses the worker-core lock.

## Tests

- X1. E1, changed. cargo target namespace::namespace_preview_and_apply_contract. Asserts B1's observable result. File rust/plangraph-cli/tests/namespace.rs — new.
- X2. E2, changed. cargo target namespace_order::namespace_requires_gate_visible_import_markers. Asserts B2's observable result. File rust/plangraph-cli/tests/namespace_order.rs — new.
- X3. E3, changed. cargo target plangraph_cli::namespace_tests::namespace_transaction_recovers_without_overwrite. Asserts B3's observable result. File rust/plangraph-cli/src/namespace_tests.rs — new.
- X4. E4, changed. cargo target cli::namespace_validates_invocation. Asserts B4's observable result. File rust/plangraph-cli/tests/cli.rs — changed.


## Non-goals

Live moves, private limit conversion, deployment of container links, and keeper operator-task creation stay with the operator. S2/S3 own changes to their import code and markers.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Drive inventory/check/apply and compare before/after trees for preview, unknown classifications, explicit consent and already-relocated paths. | X1 |
| B2 | E2 | Run import, check and apply over real temporary state. Refuse incomplete markers and wrong limit paths, then verify active gate inputs and imported active values remain readable after successful apply. | X2 |
| B3 | E3 | Inject failures between rename and compatibility link creation. Assert restart recovers or rollback preserves both conflicting paths without overwriting newer state. | X3 |
| B4 | E4 | Call the installed CLI with invalid namespace options and assert namespace usage and no state creation. Keep checks for unshipped commands in the same fixture. | X4 |

Cover Haiku 4 and MiMo Pro 3 using the original findings or approved evidence per Q1. Complete review and CI under one-seat readability and attach the corresponding GO evidence.

Run the card check. Test rows X1, X2, X3, X4 appear in the card command and tree.

The PR #868 slices share the CLI declaration, command dispatch, CLI tests and command catalog. Rebase each slice against the current contents and merge the additions by command, including any landed S3 registration. S2 and S5 also share the setup manifest.

The docs-map row denotes the content-derived mapping file. Resolve its canonical path from the new source rule and freeze the exact path in the dispatch card when the source grouping is settled.

## Questions

- Q1. Which findings export is authoritative? Default: attach the original Haiku 4 and MiMo Pro 3 bodies before final test mapping. Option B: obtain an owner-approved replacement for unavailable bodies.
- Q2. Which import handoff applies once S2 and S3 land? Default: consume each landed import's typed completion markers under the shared migration lock. Option B: amend S2 and S3 together first if either gate owns incompatible lock or marker placement. Rebase the spec against both imports before writer dispatch.
