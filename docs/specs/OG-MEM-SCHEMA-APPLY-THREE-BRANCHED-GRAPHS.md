# OG-MEM-SCHEMA-APPLY-THREE-BRANCHED-GRAPHS

plan_source: Supplied keeper digest, D-6753, D-6754 and D-6755, and the read-back from OG-IMPORT-BRANCHES-MERGE-OR-ARCHIVE.
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: 9b3fb4011863c8947b9c8d7635de12f8a24ee701e4eb961f96f3b04d19319580
tree SHA-256: 1303c70a1aa403eb72bfea5d549df135951f9b23b06ff576953103308d5bb89a
evidence_after_deploy: Attach the backup and schema apply receipt for the exact targets, per-graph schema and data read-back, and the verified retirement of the staged schema copy.

## Objective

Apply and verify the approved memory schema on each of the three deferred graphs after its branch inventory shows only main.

## Decision sources

D-6753 lifted the earlier operator step. D-6754 approved the schema application on the graphs with only main and D-6755 deferred the three named in this item's digest. The prerequisite is the verified `OG-IMPORT-BRANCHES-MERGE-OR-ARCHIVE` keeper evidence. Download its `branch-resolution-v1.json` attachment to `OG_BRANCH_EVIDENCE` and use the digest separately recorded on that item's approval as `OG_BRANCH_EVIDENCE_SHA256`. The new schema evidence stores `branch_resolution_sha256` and binds the exact three graph IDs from that file. The deployment input is the staged `memory-v1.pg` set as `OG_SCHEMA_SOURCE`. Compute `sha256sum` over its exact bytes and compare to `OG_SCHEMA_APPROVED_SHA256`, the digest for the same input in the operator's D-6754 approved apply artifact. A recorded source digest conflict or missing approved input holds the apply. The checked-in schema fixture declares `MemoryRecord` and `MemorySavedState` (`rust/og-memory/tests/fixtures/memory-v1-approved.pg:96,110`). Compare the approved declarations, including keys, required fields, types and relationship definitions, to the actual deployed schema. Confirm the rest of the schema against its pre-apply state.

## State and ownership

The graph maintenance operator owns the approved schema copy and a per-graph apply/read-back record. Before each apply record graph identity, branch inventory, main head, schema and verified main export. Work in an approved maintenance window with branch creation paused for that graph. If a branch appears, hold that graph, leave the copy and refresh the prerequisite evidence. If apply succeeds but acknowledgement is lost, read the live schema and branch/commit state before any replay. Preserve each successful receipt while remaining graphs are pending. Drop the temporary file only when all three current per-graph results verify and the immutable approved schema and backups remain recoverable.

## Call paths

Bind the deployment version and each graph's storage or cluster identity from the D-6754 operator artifact before applying. For an Omnigraph 0.13 standalone graph, run `omnigraph schema plan --store "$OG_GRAPH_STORE" --schema "$OG_SCHEMA_SOURCE" --json`, then `omnigraph schema apply --store "$OG_GRAPH_STORE" --schema "$OG_SCHEMA_SOURCE" --json`. `OG_GRAPH_STORE` is the direct store URI for the exact graph row bound to the prerequisite evidence. For a graph managed by the 0.13 cluster ledger, direct apply refuses. Use the existing cluster source directory with only the three authorized schema references switched to the verified copy. Run `omnigraph cluster plan --server "$OG_SERVER_TARGET" --config "$OG_CLUSTER_CONFIG" --json`, verify that the preview changes only those three graph schema entries, then run `omnigraph cluster apply --server "$OG_SERVER_TARGET" --config "$OG_CLUSTER_CONFIG" --json`. Hold either path if the recorded CLI version, authority or destination differs. Use the apply path appropriate to the D-6754 deployment. The branch inventory check precedes apply on every target (`docs/omnigraph/runbook.md:165–169`). Read back each exact graph and its data counts after the write. The upstream CLI reference is `skills/omnigraph/SKILL.md` at tag `v0.13.0`. [Omnigraph source](https://github.com/ModernRelay/omnigraph)

Review r1 muse: rejected, the pinned runbook names the earlier external `scripts/apply-cluster.sh` at `docs/omnigraph/runbook.md:169`, and that script and its production invocation are absent from this checkout. The supported command forms are specified here. The implementer must supply the operator's D-6754 artifact to confirm the actual path, version and input digest before any live apply.

If already at the approved schema, capture verification and skip the apply. A partial or unexpected schema is a named failure and keeps the copy and existing backups. Record the retirement of the staged copy and attach all three read-backs before closure.

## Reuse

Use the complete authoritative schema text emitted by `omnigraph schema show`, rather than the Rust capability projection. Produce `OG_SCHEMA_EXPECTED_VIEW` once using the same binary's `schema show --store "$OG_STAGING_STORE"` on an isolated store initialized from the verified full schema input. Record the expected view and its digest in the staged approval. Export each served result with `omnigraph schema show --server "$OG_SERVER_TARGET" --graph "$graph"` (for direct-only graph use the corresponding `--store` form), saving stdout as `OG_SCHEMA_READBACK_DIR/<graph>.pg`. Compare every complete canonical rendering byte-for-byte with `cmp`, keeping keys, optional markers, types, constraints, annotation arguments and relationship definitions in the comparison. Any difference fails and requires investigation. Compare the pre-apply live output to the same expected view to establish that the authorized change adds only the approved types and declarations. `Capabilities::from_schema` and its Rust test are validation references only. `docs/og-memory-contract.md:112–116` describes the prior application. Use the same verified export format as the branch operation. No new repository code is needed.

## Tests

The approval witness applies to isolated main-only and branched fixtures using the existing schema tool. On the main-only fixture read both type definitions and replay with the same hash. With an extra branch the apply refuses and leaves the schema unchanged. On live acceptance require all three structural read-backs and unchanged per-type counts. Run the exact card check against staged controls that replace a graph ID without changing row count, alter predecessor bytes while retaining its trusted digest, add an extra branch, and change a key or optional marker in a saved schema view. Every negative control must fail.

## Non-goals

Resolving branch dispositions here, changing the schema, and reapplying it to the eight completed graphs.

## Acceptance

```sh
test -n "${OG_BRANCH_EVIDENCE_SHA256:?verified predecessor digest required}" &&
test -n "${OG_SCHEMA_APPROVED_SHA256:?approved D-6754 schema digest required}" &&
branch_sha=$(sha256sum < "${OG_BRANCH_EVIDENCE:?predecessor file required}") &&
schema_sha=$(sha256sum < "${OG_SCHEMA_SOURCE:?approved schema file required}") &&
view_sha=$(sha256sum < "${OG_SCHEMA_EXPECTED_VIEW:?staged canonical schema view required}") &&
test "${branch_sha%% *}" = "$OG_BRANCH_EVIDENCE_SHA256" &&
test "${schema_sha%% *}" = "$OG_SCHEMA_APPROVED_SHA256" &&
jq -e --arg predecessor "$OG_BRANCH_EVIDENCE_SHA256" --arg source "$OG_SCHEMA_APPROVED_SHA256" \
  --arg view "${view_sha%% *}" --slurpfile branch "$OG_BRANCH_EVIDENCE" '
  .version == 1 and (.branch_resolution_ref | length > 0) and
  .branch_resolution_sha256 == $predecessor and .approved_schema_digest == $source and
  ($branch | length == 1 and .[0].version == 1) and
  ($branch[0].graphs | length == 3 and all(.[]; .remaining_refs == ["main"])) and
  .copy_removed_after_all_verified == true and
  (.graphs | length == 3 and (map(.graph) | unique | length == 3)) and
  (([.graphs[].graph] | sort) == ([$branch[0].graphs[].graph] | sort)) and
  all(.graphs[];
    .refs_before == ["main"] and .refs_after == ["main"] and
    (.backup_ref | length > 0) and (.schema_readback_ref | length > 0) and
    .applied_digest == $source and .schema_readback_sha256 == $view and
    ((.types_verified | unique) == ["MemoryRecord","MemorySavedState"]) and
    .data_counts_before == .data_counts_after and .verified == true)
' "$OG_SCHEMA_EVIDENCE" &&
graph_ids=$(jq -er '.graphs[].graph | select(test("^[a-zA-Z0-9][a-zA-Z0-9_-]*$"))' "$OG_SCHEMA_EVIDENCE") &&
test "$(printf '%s\n' "$graph_ids" | wc -l)" -eq 3 &&
for graph in $graph_ids; do
  cmp -s "$OG_SCHEMA_EXPECTED_VIEW" "${OG_SCHEMA_READBACK_DIR:?schema read-back directory required}/$graph.pg" || exit 1
done
```

Require evidence for the three exact graph identities from the predecessor receipt. The verifier operates on the resulting evidence file and performs no graph mutation.
