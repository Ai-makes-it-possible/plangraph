# OG-MEM-SCHEMA-APPLY-THREE-BRANCHED-GRAPHS

plan_source: Supplied keeper digest, D-6753, D-6754 and D-6755, and the read-back from OG-IMPORT-BRANCHES-MERGE-OR-ARCHIVE.
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: a317e79adb7be24d40ed2eee97f5507edfdba0b277520a9ab628977e6fe2b95c
tree SHA-256: 1303c70a1aa403eb72bfea5d549df135951f9b23b06ff576953103308d5bb89a
evidence_after_deploy: Attach the backup and schema apply receipt for the exact targets, per-graph schema and data read-back, and the verified retirement of the staged schema copy.

## Objective

Apply and verify the approved memory schema on each of the three deferred graphs after its branch inventory shows only main.

## Decision sources

D-6753 lifted the earlier operator step. D-6754 approved the schema application on the graphs with only main and D-6755 deferred the three named in this item's digest. The explicit prerequisite is the same-graph evidence from `OG-IMPORT-BRANCHES-MERGE-OR-ARCHIVE`. Read the recorded exact graph IDs and branch inventories there. The named staged copy `memory-v1.pg` is the deployment input. Verify it is the approved revision used for the other eight graphs. The checked-in schema fixture declares `MemoryRecord` and `MemorySavedState` (`rust/og-memory/tests/fixtures/memory-v1-approved.pg:96,110`). Compare the approved declarations, including keys, required fields, types and relationship definitions, to the actual deployed schema. Confirm the rest of the schema against its pre-apply state.

## State and ownership

The graph maintenance operator owns the approved schema copy and a per-graph apply/read-back record. Before each apply record graph identity, branch inventory, main head, schema and verified main export. Work in an approved maintenance window with branch creation paused for that graph. If a branch appears, hold that graph, leave the copy and refresh the prerequisite evidence. If apply succeeds but acknowledgement is lost, read the live schema and branch/commit state before any replay. Preserve each successful receipt while remaining graphs are pending. Drop the temporary file only when all three current per-graph results verify and the immutable approved schema and backups remain recoverable.

## Call paths

Use the same graph-targeted schema apply command with the same approved input as D-6754. Establish its exact invocation and digest from that run receipt and record them in the execution brief. The pinned runbook says schema apply refuses any graph with a non-main branch (`docs/omnigraph/runbook.md:165–169`). Apply separately to each graph using the decision-window set, with before/after read-back via `schema_get` and graph export (`docs/omnigraph/operations.md:69,78–85`). Compare structural declarations plus unaffected data identity and per-type counts. If already at the approved schema, capture verification and avoid repeating the apply. A partial or unexpected schema is a named failure and keeps the copy and existing backups. Record the retirement of the staged copy and attach all three read-backs before closure.

## Reuse

Use the approved schema and the established maintenance commands. The immutable reference is the fixture paired with `rust/og-memory/src/approved_schema.rs::production_schema_capabilities_match_approved_fixture`. The prior applied context is described in `docs/og-memory-contract.md:112–116`. Use the same verified export format as the branch operation. No new repository code is needed.

## Tests

The approval witness applies to isolated main-only and branched fixtures using the existing schema tool. On the main-only fixture read both type definitions and replay with the same hash. With an extra branch the apply refuses and leaves the schema unchanged. On live acceptance require all three structural read-backs and unchanged per-type counts, and exercise the evidence check with a missing graph, stale digest and unexpected extra branch to verify that closure refuses.

## Non-goals

Resolving branch dispositions here, changing the schema, and reapplying it to the eight completed graphs.

## Acceptance

```sh
jq -e '
  .version == 1 and (.branch_resolution_ref | length > 0) and
  (.approved_schema_digest | test("^[a-f0-9]{64}$")) and
  .copy_removed_after_all_verified == true and
  (.graphs | length == 3 and (map(.graph) | unique | length == 3)) and
  (.approved_schema_digest as $digest | all(.graphs[];
    .refs_before == ["main"] and .refs_after == ["main"] and
    (.backup_ref | length > 0) and (.schema_readback_ref | length > 0) and
    .applied_digest == $digest and
    ((.types_verified | unique) == ["MemoryRecord","MemorySavedState"]) and
    .data_counts_before == .data_counts_after and .verified == true))
' "$OG_SCHEMA_EVIDENCE"
```

Require evidence for the three exact graph identities from the predecessor receipt. The verifier operates on the resulting evidence file and performs no graph mutation.
