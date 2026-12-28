# Keeper delivery evidence

The [Keeper batch graph](keeper-operations.md#batch-graph-reads) validates
delivery changes against PostgreSQL rows before committing a batch.
Native daemon startup installs the graph hooks before the first HTTP request can arrive.

## Merge hints

Keeper shows `trailer only SHA` when the item's `Plan-Item` commit has an empty
diff or changes only `docs/specs/`, `changelog.d/` or direct `.map` files in
`docs-map.d/`. A contributing commit with that trailer and a qualifying changed
path shows `already merged SHA`. Show and ready data include the displayed
commit's subject and changed paths. Verified delivery contributes to the ready
merged count. Open PRs and stale premises can still block a claim.

Automatic closes and manual closes that check all work or use a seat waiver use
lane evidence. A merge-close refresh of `origin` fetches all branch heads and
prunes stale origin tracking branches. Each lane check lists local and
remote-tracking branches afresh. Native automatic close repeats the local
listing in the write transaction and defers the close if any ref differs from
the listing used to prepare its proof. A malformed or failed listing, a Git
diagnostic about the listing, or an unmerged matching branch outside Keeper's
accepted ref syntax leaves lane evidence unknown.

## Plain merges without a pull request

An automatic close that relies on a decision cited by a PR-less merge reads
that decision from origin for the close attempt, before the write transaction.
An unreadable origin document leaves the merge unproved.

A peer project can let its plain merges land items. See
[Plain merge evidence](site-config.md#plain-merge-evidence) for the switch, the
fixed commit and what such a commit must change.

## Persisted notes

The full show response includes the persisted `note` field, including a recorded
`no deploy needed:` reason.

## Commit trailers

A commit that delivers an item uses `Plan-Item`. A preparatory contribution uses
`Plan-Item-Part`. Keeper records a landed part in the item note and preserves the
item's lifecycle state.

### Named merge-only close

The authorized named pass records verified delivery as done and captures
attributable install duties from the pinned delivery tree. Deployment evidence
settles those duties independently. A path attribution or host inventory
failure produces an unknown disposition.
