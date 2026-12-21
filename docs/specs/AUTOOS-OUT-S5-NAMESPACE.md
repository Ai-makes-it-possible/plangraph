# AUTOOS-OUT-S5-NAMESPACE

- plan_source. Supplied item contract, 21 December at 12.33 UTC. SHA-256 of supplied title 787c33c4789e5daa5a74d1d8ecf44d251fe26d116bc482f9ca1e87f9c3d0ad5c
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 3208ee76008b401a0279715cd9a6961d32a8d9f9bda3222fb300e6b3da0a5893
- tree SHA-256. d813913455fb92816a7106075d41d2e29c5c82418ba2e707219c9a0710e5667d
- evidence_after_deploy. Attach dry-run inventory and fixture transcripts. Any real rollout requires a separate operator decision.

## Objective

Guard host namespace relocation with verified imports, operator-owned limit paths, and retryable transactions.

## Decision sources

Use the namespace source and manifest rows from closed PR #868 as the reference. D-7207 supersedes earlier Python edit permission. The S3 cost-gate spec assigns the active limits to the installed gate's account-private `daily-gate.toml` and makes imported status insufficient for admission. The archive's non-secret daily config row describes legacy inventory only. Resolve the current private path and marker from the landed S3 and S2 contracts before dispatch.

## State and ownership

The operator owns private config, container storage, broad legacy roots and limits. The command owns only manifest-classified state and non-secret paths, a bounded migration lock, and a transaction journal or equivalent recovery record. Use one lock domain with the S2 and S3 import writers for any state this command can rename. Refuse existing legacy state with incomplete import evidence. Refuse symlink or reparse-point substitution, destination collision, path traversal and unclassified root moves. Keep active state authoritative. Retain the previous source in its archived location when the active copy pre-exists and leave a deliberate compatibility link after success. Roll back only transaction-owned effects. A conflicting change remains visible for operator recovery. Preview performs no mutations.

## Call paths

Preserve the reference CLI from PR #868. `plangraph namespace inventory` prints the static inventory, and `plangraph namespace check` reports drift without writes. `plangraph namespace apply` and `plangraph namespace apply --dry-run` preview without creating roots, markers, locks or links. Only `plangraph namespace apply --yes` can mutate. Return usage and exit 2 for unknown options, conflicting flags or flags on other subcommands. Read the manifest explicitly for inventory. `rust/plangraph-cli/src/setup.rs::run_selected` continues to handle setup entries without invoking a namespace move. Import commands remain owned by their slices and namespace reports the specific missing prerequisite.

- E1. Installed namespace CLI.
- E2. Import-to-namespace handoff.
- E3. Namespace transaction recovery.
- E4. Installed CLI invalid invocation.
- E5. Existing setup apply with the embedded manifest.

## Reuse

Use `rust/plangraph-cli/src/port_commands.rs::dispatch`, `rust/plangraph-cli/src/paths.rs::state`, same-crate `rust/plangraph-cli/src/atomic.rs::write`, and the public `rust/worker-core/src/lockfile.rs::lock_for` where the agreed lock contract uses the worker-core lock.

## Tests

- X1. E1, changed. cargo target namespace::namespace_preview_and_apply_contract. Asserts B1's observable result. File rust/plangraph-cli/tests/namespace.rs — new.
- X2. E2, changed. cargo target namespace_order::namespace_requires_gate_visible_import_markers. Asserts B2's observable result. File rust/plangraph-cli/tests/namespace_order.rs — new.
- X3. E3, changed. cargo target plangraph_cli::namespace_tests::namespace_transaction_recovers_without_overwrite. Asserts B3's observable result. File rust/plangraph-cli/src/namespace_tests.rs — new.
- X4. E4, changed. cargo target cli::namespace_validates_invocation. Asserts B4's observable result. File rust/plangraph-cli/tests/cli.rs — changed.


- X5. E5, preserved. cargo target setup_contract::embedded_manifest_and_partial_failure. Asserts B5's observable result. File rust/plangraph-cli/tests/setup_contract.rs — preserved.

## Non-goals

Live moves, private limit conversion, deployment of container links, and keeper operator-task creation stay with the operator. S2/S3 own changes to their import code and markers.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Compare before and after trees for inventory, check and both preview spellings. Require --yes for mutation. Cover unknown classifications and already-relocated paths. | X1 |
| B2 | E2 | Run import, check and apply over real temporary state. Refuse incomplete markers and wrong limit paths, then verify active gate inputs and imported active values remain readable after successful apply. | X2 |
| B3 | E3 | Inject failures between rename and compatibility link creation. Assert restart recovers or rollback preserves both conflicting paths without overwriting newer state. | X3 |
| B4 | E4 | Call the installed CLI with unknown and conflicting flags, including --dry-run with --yes. Assert usage, exit 2 and no state creation. Keep checks for unshipped commands in the same fixture. | X4 |
| B5 | E5 | Apply the embedded setup manifest including namespace metadata and preserve the existing setup output and partial-failure assertions. | X5 |

Cover Haiku 4 and MiMo Pro 3 using the original findings or approved evidence per Q1. Complete review and CI under one-seat readability and attach the corresponding GO evidence.

Run the card check. Test rows X1, X2, X3, X4, X5 appear in the card command and tree.

The PR #868 slices share the CLI declaration, command dispatch, CLI tests and command catalog. Rebase each slice against the current contents and merge the additions by command, including any landed S3 registration. S2 and S5 also share the setup manifest.

The docs-map row denotes the content-derived mapping file. Resolve its canonical path from the new source rule and freeze the exact path in the dispatch card when the source grouping is settled.

## Questions

- Q1. Which findings export is authoritative? Default: attach the original Haiku 4 and MiMo Pro 3 bodies before final test mapping. Option B: obtain an owner-approved replacement for unavailable bodies.
- Q2. Which import handoff applies once S2 and S3 land? Default: consume each landed import's typed completion markers under the shared migration lock. Option B: amend S2 and S3 together first if either gate owns incompatible lock or marker placement. Rebase the spec against both imports before writer dispatch.
