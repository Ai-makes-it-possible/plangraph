# OG-IMPORT-BRANCHES-MERGE-OR-ARCHIVE

plan_source: Supplied keeper digest, D-6753, D-6754 and D-6755. Resolve the three exact graph identities and the six branch identities from the decision-window export inventory.
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: b55d517c43f02baf4a10d484941e5ec2492dd6ec2a7c731d1a7127ce3a2b6cac
tree SHA-256: 1303c70a1aa403eb72bfea5d549df135951f9b23b06ff576953103308d5bb89a
evidence_after_deploy: Attach one export and decision receipt per branch and one main-only branch inventory per graph to the keeper item.

## Objective

Resolve every named Omnigraph import branch with an owner-approved merge or archive and verified recoverability before deletion.

## Decision sources

D-6754 and D-6755 deferred schema apply because three graphs still had import branches. The historical totals are from the supplied keeper digest's 2026-11-24 export comparison: 886 records across its first graph (317 nodes and 569 edges), 118 and 122 on the second graph's two branches, and 267 on each of the third graph's two branches. `docs/omnigraph/runbook.md:35–39,155–168` documents the read and branch commands, but stores no export inventory. Stage the actual D-6755 export comparison from the graph operator as the restricted keeper attachment `branch-inventory-d6755.json` under this item. Set `OG_BRANCH_INVENTORY` to the downloaded file and `OG_BRANCH_INVENTORY_SHA256` to the digest supplied separately in the operator's keeper evidence. The normalized file is `{version:1,graphs:[{graph,branches:[{branch,source_head}]}]}`. Its rows identify all six exact graph/branch/head tuples. Names and heads remain in the restricted attachment. If any current head differs, hold the operation and request a replacement inventory with the owner-approved state and a new pinned digest before export and disposition. Neither the historical counts nor the final branch-resolution document may supply its own independent inventory.

Review r1 muse: rejected, there is no checkout path for the D-6755 export comparison in the pinned repository. The prescribed keeper attachment is an external input. The implementer must obtain that operator attestation before a live operation or keeper closure. The import owner decides merge or archive separately for each exact source head and resolves merge conflicts. D-6753's schema operator-step change gives no branch-deletion authority.

## State and ownership

The import owner authorizes each disposition. The operator executing the graph change owns the evidence and verified backup. Record inventory in its original three-graph order. Store `inventory_sha256` at the top of the resulting evidence and record `graph` once per graph and `branch`, `source_head`, `export_head`, artifact reference, SHA-256 and source/export/isolated-restore node and edge counts per branch. The card compares each exact branch tuple against the separately pinned inventory. Keep the export in the protected backup store and check its parseability, identities, counts and digest on read-back. Re-export if a branch changed after the decision-window export. Disallow deletion unless export, owner decision and current exact source head match. Serialize branch writes in the approved maintenance window. If an acknowledgement is lost, reconcile heads, counts and content before retry.

## Call paths

1. Read schema, then obtain current branch and commit inventories from the existing Omnigraph tools (`docs/omnigraph/runbook.md:35–39`). Verify the decision-window exports against each branch and stage-restore into an isolated graph or approved offline fixture. Hold divergent branches for a new decision.
2. For a merge, use `branches_merge` into main and preserve the existing de-duplication behavior (`docs/omnigraph/runbook.md:155–168`). Compare resulting keyed nodes and canonical edge identities against pre-merge main plus owner-resolved changes. Verify counts and graph commit. An unresolved conflict or unexpected loss retains source branch and export.
3. For an archive, verify the export and secured restoration artifact without touching main. Re-read the branch head immediately before deletion. Use `branches_delete` only after the owner decision, matching head and verified recovery path. Read back each graph and require main as its sole branch. Record the disposition and result on this item.

## Reuse

Use the existing authenticated export, branch tools and commit verification in `docs/omnigraph/operations.md:69,122` and the decision-window inventory. The operations runbook's stable identities guide diffing and read-back. No implementation files are needed.

## Tests

Run the card's exact acceptance check on valid staged evidence. For each negative control use `jq` on a temporary copy of `OG_BRANCH_EVIDENCE` and rerun the exact same command with `OG_BRANCH_EVIDENCE` set to that copy. Change one field at a time using `.graphs[0].graph="wrong-graph"`, `.graphs[0].branches[0].branch="wrong-branch"`, both `.graphs[0].branches[0].source_head` and `.export_head` to the same wrong head, `.graphs[0].branches[0].export_counts.nodes += 1`, `.graphs[0].branches[0].owner_decision=""`, and `.graphs[0].remaining_refs += ["extra"]`. Each case exits nonzero, including coherent wrong-head evidence. Rerun with modified inventory bytes and the original expected digest and require refusal. These controls use only staged files. Live counts and recovery proof still come from the actual graph and export read-backs.

## Non-goals

Schema apply, automatic disposition decisions, raw overwrite import and graph-wide deletion.

## Acceptance

```sh
test -n "${OG_BRANCH_INVENTORY_SHA256:?approved inventory digest required}" &&
inventory_sha=$(sha256sum < "${OG_BRANCH_INVENTORY:?inventory file required}") &&
test "${inventory_sha%% *}" = "$OG_BRANCH_INVENTORY_SHA256" &&
jq -e --arg digest "$OG_BRANCH_INVENTORY_SHA256" --slurpfile inventory "$OG_BRANCH_INVENTORY" '
  def bindings: [.graphs[] | .graph as $g | .branches[] | {graph:$g, branch, source_head}] | sort_by(.graph,.branch);
  def counts: type == "object" and keys == ["edges","nodes"] and all(.[]; type == "number" and . >= 0 and floor == .);
  .version == 1 and .inventory_sha256 == $digest and
  ($inventory | length == 1 and .[0].version == 1) and
  (.graphs | length == 3 and (map(.graph) | unique | length == 3)) and
  ([.graphs[].branches | length] == [2,2,2]) and
  (bindings == ($inventory[0] | bindings)) and
  (bindings | unique_by([.graph,.branch]) | length == 6) and
  all(.graphs[]; .remaining_refs == ["main"] and (.inventory_evidence | length > 0)) and
  all(.graphs[].branches[];
    (.source_head | type == "string" and length > 0) and .export_head == .source_head and
    (.export_ref | length > 0) and (.export_digest | test("^[a-f0-9]{64}$")) and
    (.source_counts | counts) and .export_counts == .source_counts and
    .staged_restore_counts == .export_counts and (.owner_decision | length > 0) and
    .deleted == true and
    ((.disposition == "merge" and (.merge_receipt | length > 0) and .merge_readback_verified == true) or
     (.disposition == "archive" and .archive_readback_verified == true)))
' "$OG_BRANCH_EVIDENCE"
```

Each inventory, export count sample, explicit owner decision and read-back must be attachable and resolve to the exact graph and branch evidence. Use the branch-operation maintenance authority, with no live operation during design review.
