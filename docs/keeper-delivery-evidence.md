# Keeper delivery evidence

## Merge hints

Keeper shows `trailer only SHA` when the item's `Plan-Item` commit has an empty
diff or changes only `docs/specs/`, `changelog.d/`, `.toml` files in `done.d/` or
direct `.map` files in `docs-map.d/`. A contributing commit with that trailer and a qualifying changed
path shows `already merged SHA`. Show and ready data include the displayed
commit's subject and changed paths. Verified delivery contributes to the ready
merged count. Open PRs and stale premises can still block a claim.

## Persisted notes

The full show response includes the persisted `note` field, including a recorded
`no deploy needed:` reason.

## Commit trailers

A commit that delivers an item uses `Plan-Item`. A preparatory contribution uses
`Plan-Item-Part`. Keeper records a landed part in the item note and preserves the
item's lifecycle state. In a repository that
holds `done.d/`, the note also gets one line `Missing after PR #<n>: <point>` for
each point of the done text that the merge holds no valid
[done-point proof](ci-gate.md#done-point-proofs) for, so the open item names its
rest. The points are written in the same transaction as the part. A part whose
proofs cannot be read, or whose item's done text changed during the write, is refused and
tried again by a later pass. After a refused close the parts are read from the repository that
a `Merge-Repo:` line names, as the close itself does.
