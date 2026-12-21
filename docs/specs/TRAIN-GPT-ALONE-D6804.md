# Bind solo GPT acceptance to installed family resolution

plan_source: Supplied item `plangraph:TRAIN-GPT-ALONE-D6804`, sb4 order, 2026-12-21 10:33 UTC.
base commit: 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
card SHA-256: 7f6470891955fd4b5e2d0d54add43951c45859212479294d42bd00a232d2714a
tree SHA-256: a5b7f1b0e26c2334fc4fcb05af4b72100864a997fc40351f439788d5d6d7ec80
evidence_after_deploy: Record routing's current decision and deploy disposition for the landing binary in the implementation fragment.

## Objective

Count an eligible solo GPT review only through exact Launcher evidence and a trusted installed family resolver.

## Decision sources

Routing must confirm D-6804 is still in force and `plangraph:TRAIN-ACCEPT-GATE-RUN-OWNERSHIP` is satisfied. The base `src/plangraph/planner/route_policy.json:8` encodes GPT family, different writer family, high effort and D-6804. `rust/plangraph-cli/src/land/accept_policy.rs::Rule::qualifies` already verifies the completed exact run, leg, head and effort. `rust/worker-core/src/writer_families.rs::python_command` can inherit Python path state when no checkout is supplied. Strengthen the selection at this boundary.

## State and ownership

The run record owns its run ID, role, status, chosen leg, served family, exact head, effective effort, effort decision and writer-family list. Accept answers supply verdict and ownership evidence. Require a nonempty list whose every member resolves in the trusted table, including rejecting blank members of a mixed list. Refuse solo admission on resolver failure, unknown or same family, or unwitnessed reviewer family. No new persistent state.

## Call paths

Use `rust/plangraph-cli/src/land/accept.rs::require` and the rule conditions in `accept_policy.rs`. Invoke the shared resolver with an installed interpreter in isolated mode from the train path. Preserve diagnostic failure without selecting a checkout-supplied import. Keep other consumers of the shared resolver on their existing entry points unless covered by this narrow wrapper.

## Reuse

Use `pg_worker_core::writer_families::keeper_families`, the existing Rust helper's bounded subprocess protocol and the frozen installed resolver. Use `RunRecord::read` through the existing rule and retain the exact-run ownership checks.

## Tests

- `gpt_high_with_metadata_and_another_writer_family_counts_alone_through_accept_gate` feeds a real receipt and run record, then varies effort, decision, head and writer-family membership one at a time.
- `gpt_high_with_metadata_refuses_mixed_blank_unknown_and_same_family` covers empty and partially invalid arrays.
- `the_isolation_probe_fails_when_the_import_fails` and `resolver_is_the_installed_one_not_the_checkout` exercise the same resolver invocation with an unavailable installation and a competing checkout import. Tests live in the `writer_families` module.

| Test file | File change | Test IDs and status |
| --- | --- | --- |
| `rust/plangraph-cli/src/land/accept_tests.rs` | changed | new `gpt_high_with_metadata_and_another_writer_family_counts_alone_through_accept_gate`, `gpt_high_with_metadata_refuses_mixed_blank_unknown_and_same_family` |
| `rust/worker-core/src/writer_families_tests.rs` | changed | new `the_isolation_probe_fails_when_the_import_fails`, `resolver_is_the_installed_one_not_the_checkout` |

## Non-goals

No new Python source or embedded Python policy. Existing review-route permissions, pair admission and standalone writer effort policy stay intact.

## Acceptance

Run both commands in the card, one package at a time. The integration fixture uses an installed plangraph reachable by the verified interpreter. If routing withdraws D-6804, record the slice disposition instead of shipping the solo path.

## Open questions

- Is D-6804 still authorized? The options are proceed under routing's current confirmation, or withdraw the slice and its finding. The proposed default is hold until routing confirms.
