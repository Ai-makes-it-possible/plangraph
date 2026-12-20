# OG-IMPORT-BRANCHES-MERGE-OR-ARCHIVE

plan_source: Supplied keeper digest, D-6753, D-6754 and D-6755. Resolve the three exact graph identities and the six branch identities from the decision-window export inventory.
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: dc9c650b65166a1f7a5423eb46f4d771f82459af6cd56513c0bbba2930b98f58
tree SHA-256: 1303c70a1aa403eb72bfea5d549df135951f9b23b06ff576953103308d5bb89a
evidence_after_deploy: Attach one export and decision receipt per branch and one main-only branch inventory per graph to the keeper item.

## Objective

Resolve every named Omnigraph import branch with an owner-approved merge or archive and verified recoverability before deletion.

## Decision sources

D-6754 and D-6755 deferred schema apply because three graphs still had import branches. The decision-window inventory identifies the affected graphs and branches. Keep these values in operational evidence. Historical totals are 886 records across the first graph (317 nodes and 569 edges), 118 and 122 on the second graph's two branches, and 267 on each of the third graph's two branches. Use current heads and exact per-branch export counts for authorization. A discrepancy from the historic inventory may reflect new work and requires owner reconciliation. The import owner decides merge or archive separately for each exact source head and resolves merge conflicts. D-6753's schema operator-step change gives no branch-deletion authority.

## State and ownership

The import owner authorizes each disposition. The operator executing the graph change owns the evidence and verified backup. Record inventory in its original three-graph order. For each branch record graph, branch, source head, export head, artifact reference, SHA-256 and source/export/isolated-restore node and edge counts. Keep the export in the protected backup store and check its parseability, identities, counts and digest on read-back. Re-export if a branch changed after the decision-window export. Disallow deletion unless export, owner decision and current exact source head match. Serialize branch writes in the approved maintenance window. If an acknowledgement is lost, reconcile heads, counts and content before retry.

## Call paths

1. Read schema, then obtain current branch and commit inventories from the existing Omnigraph tools (`docs/omnigraph/runbook.md:35–39`). Verify the decision-window exports against each branch and stage-restore into an isolated graph or approved offline fixture. Hold divergent branches for a new decision.
2. For a merge, use `branches_merge` into main and preserve the existing de-duplication behavior (`docs/omnigraph/runbook.md:155–168`). Compare resulting keyed nodes and canonical edge identities against pre-merge main plus owner-resolved changes. Verify counts and graph commit. An unresolved conflict or unexpected loss retains source branch and export.
3. For an archive, verify the export and secured restoration artifact without touching main. Re-read the branch head immediately before deletion. Use `branches_delete` only after the owner decision, matching head and verified recovery path. Read back each graph and require main as its sole branch. Record the disposition and result on this item.

## Reuse

Use the existing authenticated export, branch tools and commit verification in `docs/omnigraph/operations.md:69,122` and the decision-window inventory. The operations runbook's stable identities guide diffing and read-back. No implementation files are needed.

## Tests

Run the evidence check against the completed read-back document. Stage controls for wrong-head export, count mismatch, unknown decision, unresolved conflict and an extra surviving branch. Every control produces a refused operation or a failing evidence check. Read back identities and actual counts as specified above before setting each verification field.

## Non-goals

Schema apply, automatic disposition decisions, raw overwrite import and graph-wide deletion.

## Acceptance

```sh
jq -e '
  .version == 1 and (.graphs | length == 3 and (map(.graph) | unique | length == 3)) and
  ([.graphs[].branches | length] == [2,2,2]) and
  all(.graphs[]; .remaining_refs == ["main"] and (.inventory_evidence | length > 0)) and
  all(.graphs[].branches[];
    (.source_head | length > 0) and .export_head == .source_head and
    (.export_ref | length > 0) and (.export_digest | test("^[a-f0-9]{64}$")) and
    .export_counts == .source_counts and .staged_restore_counts == .export_counts and
    (.owner_decision | length > 0) and .deleted == true and
    ((.disposition == "merge" and (.merge_receipt | length > 0) and .merge_readback_verified == true) or
     (.disposition == "archive" and .archive_readback_verified == true)))
' "$OG_BRANCH_EVIDENCE"
```

Each inventory, export count sample, explicit owner decision and read-back must be attachable and resolve to the exact graph and branch evidence. Use the branch-operation maintenance authority, with no live operation during design review.
