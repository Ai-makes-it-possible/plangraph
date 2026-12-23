# Keeper delivery evidence

## Merge hints

Keeper shows `trailer only SHA` when the item's `Plan-Item` commit has an empty
diff or changes only `docs/specs/`, `changelog.d/` or direct `.map` files in
`docs-map.d/`. A contributing commit with that trailer and a qualifying changed
path shows `already merged SHA`. Show and ready data include the displayed
commit's subject and changed paths. Verified delivery contributes to the ready
merged count. Open PRs and stale premises can still block a claim.

## Persisted notes

The full show response includes the persisted `note` field, including a recorded
`no deploy needed:` reason.

## Commit trailers

A commit that delivers an item uses `Plan-Item`. A preparatory contribution uses
`Plan-Item-Part`. Keeper records a landed part in the item note and preserves the
item's lifecycle state. When the merge holds the item's
[done-point proof file](ci-gate.md#done-point-proofs), the note also gets one line
`Missing after PR #<n>: <point>` for each point that the file marks `missing`, so
the open item names its rest.
