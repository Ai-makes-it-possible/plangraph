# Keeper delivery evidence

The [Keeper batch graph](keeper-operations.md#batch-graph-reads) validates
delivery changes against PostgreSQL rows before committing a batch.
Native daemon startup installs the graph hooks before the first HTTP request can arrive.
Decision-backed batch closes and merged closes check cited and discovered rows
against both views of the pinned decision document before using them as evidence.
A claimed Keeper close checks the historical decision token and records the
digest of the complete stored row. Premise reconfirmation checks its cited
row in the same pinned decision view.

For [question references](keeper/question-parts.md#batch-rehomes), Keeper
collects Git evidence for possible destination projects before the batch runs.
After a move, validation uses the project of the resolved question key. A
refused create can leave its proposed key available while Keeper validates a
later move. The refusal still rolls back the batch.

Keeper tracks descriptions and choices separately so a refused edit can
leave earlier references in place. Git lookups share eight seconds across
the possible projects. Retry a request that times out. If Keeper says it
reached the planning limit, split the batch into smaller requests.

## Merge hints

Keeper shows `trailer only SHA` when the item's `Plan-Item` commit has an empty
diff or changes only `docs/specs/`, `changelog.d/` or direct `.map` files in
`docs-map.d/`. A contributing commit with that trailer and a qualifying changed
path shows `already merged SHA`. Show and ready data include the displayed
commit's subject and changed paths. Verified delivery contributes to the ready
merged count. Open PRs and stale premises can still block a claim.

The closing pass reuses complete first-parent diffs by repository and full
landing commit ID. A failed or partial read is retried on a later pass.
The Git adapter keeps up to 256 entries and 16 MiB of accounted data across
repositories, evicting the least recently used entries first. Each pass checks
reachability, contributions and reverts against its pinned history and applies
the current plain-merge settings.

## Plain merges without a pull request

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
A preview of the named close leaves the audit table unchanged; the install proof is stored in the close's own write transaction, only when applied.
