# MERGE-COMMIT-EVIDENCE-FOR-FLAGGED-PROJECTS

- plan_source: Supplied Keeper brief for `plangraph:MERGE-COMMIT-EVIDENCE-FOR-FLAGGED-PROJECTS` and D-7324.
- base commit: `20cecda0bf7ac62f33625362bef50fc3af294d11`
- card SHA-256: bbd8877576a44c2aef81f59b6746d1a93393cb2baae48db084aad63048cd41aa
- tree SHA-256: e12558e83198d226f3388c2f94df6a03a0df3bc8e81a0a6359a5b3d61b8f96f7
- evidence_after_deploy: Compare flagged and unflagged Keeper previews using a two-parent merge of a branch into main that carries the item's own Plan-Item trailer.

## Objective

Allow opted-in peer projects to use their trailed plain first-parent main merges as automatic close landing evidence.

## Decision sources

Use boolean true at `repos.<project>.allow_plain_merge_landing` in the Keeper site JSON read by `refresh_preview/daemon.rs`. Missing or false disables the flag. Exclude both the plangraph repository and its items. Only a two-parent merge on the pinned first-parent main graph is eligible, with the item's own trailer on the merge commit. Qualify the landing using the immutable warmed index and record its second parent and recorded merge date. Preserve any existing hosted PR association and decision proof.

## State and ownership

Warming owns the pinned facts. The close transaction consumes the same proof on both reads and keeps the existing per-item path, deployment and seat gates.

## Call paths

`refresh_preview/python/daemon.rs::ready` and `refresh_preview.rs::Session` bind site flags for automatic close and preview. Extend the existing `delivery_proofs` gate with pinned plain-merge observations. Use the established proof function for all other commits.

## Reuse

Reuse the pinned topology and per-item trailer/path classifier, the existing open-lane guard and proof builder, and the existing deployment and seat checks.

## Tests

Exercise the authenticated frozen automatic close fixture with the same trailed plain merge in a flagged peer, an unflagged peer, and plangraph with the flag present. Only the flagged peer closes.

## Non-goals

Keep forge checks, normal PR proof, direct lane decisions and other projects under the existing policy.

## Acceptance

```sh
cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --lib scoped_preview_pages_only_current_eligible_keys_and_reuses_prefetch
```
