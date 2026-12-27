# Keeper delivery evidence

## Merge hints

Keeper shows `trailer only SHA` when the item's `Plan-Item` commit has an empty
diff or changes only `docs/specs/`, `changelog.d/` or direct `.map` files in
`docs-map.d/`. A contributing commit with that trailer and a qualifying changed
path shows `already merged SHA`. Show and ready data include the displayed
commit's subject and changed paths. Verified delivery contributes to the ready
merged count. Open PRs and stale premises can still block a claim.

The close proof gate checks each merged landing, including a direct commit
on the default branch carrying the item's trailer, its green merge run, its
reviewed range and the declared per-point checks. The newest landing determines
the installation and watch to prove. A missing proof can keep an already
merged item open. Its outstanding points appear in the existing pending reason
and in the writer run's `chain/outcome.json`.
When the install watch incident history cannot be read, Keeper records that
reason for the affected item and continues the scheduled pass.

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
