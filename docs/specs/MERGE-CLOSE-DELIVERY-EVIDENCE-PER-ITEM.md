# MERGE-CLOSE-DELIVERY-EVIDENCE-PER-ITEM

- plan_source: Supplied Keeper brief for `plangraph:MERGE-CLOSE-DELIVERY-EVIDENCE-PER-ITEM` and decisions D-7320, D-7337 and D-7338.
- base commit: `20cecda0bf7ac62f33625362bef50fc3af294d11`
- card SHA-256: f93537751e87923794bc316bb86e634d5605ba11ba3a7ae3a209e2dbf5e01b7a
- tree SHA-256: 1338861da96345fc36ca719df933b783ebc91bf15c2d5e40d5edaf5be0a1fcd9
- evidence_after_deploy: Compare the Keeper preview for a mixed landing with its item trailers and per-commit paths. Record the closed keys and the keys listed with `spec_only_landing`.

## Objective

Attribute automatic Keeper close evidence to the item whose commits delivered it.

## Decision sources

- `context_sources.py::work_index` pins the default tip and identifies each introducing merge. For a merge, use the commits reachable from the landing after subtracting the first parent's ancestry. Inner merge commits supply no attribution or code changes, including when a branch merges main. Read the outer landing's own trailers for the set of named items. A non-merge landing represents its own diff.
- `context_sources.py::indexed_work` accepts the full key and legacy bare ID. Match either spelling. In a landing whose trailers all name exactly one item, untagged non-merge commits can deliver that item. In other landings a non-merge commit must carry the item's own trailer.
- `refresh_preview/python/delivery.rs::spec_path` defines spec paths as the specification tree, changelog fragments and direct `.map` children of the docs-map fragment directory. Empty diffs supply no evidence. Any eligible changed path outside those sets supplies delivery evidence, including a deletion.

## State and ownership

- `refresh_preview/observations.rs::warm_landings` computes observations before the close writer lock. Cache each classification by landing object ID in the existing frozen index. A missing object, incomplete graph or elapsed deadline leaves evidence unavailable.
- `refresh_preview/python/delivery.rs::delivery_proofs` looks up the item in each warmed classification. Keep the existing refusal when all proofs are spec-only and retain any independent code landing.

## Call paths

`store_waiver.py::_merged_auto_proofs` feeds scheduled and explicit automatic close through the native descriptor installed by `refresh_preview/python/delivery.rs::bind_delivery_gate`.

## Reuse

Use `deploy_snapshot/topology.rs::Topology` for the pinned ancestry range and `deploy_snapshot/objects.rs::Objects` for exact object diffs and trailer parsing. Keep one shared spec-path classifier.

## Tests

`refresh_preview/scope/tests.rs::scoped_preview_pages_only_current_eligible_keys_and_reuses_prefetch` drives `KeeperHandler._write` with the native scope. Extend its delivery fixture to cover six spec-only and seven code keys in one PR, a trailed merge of main whose changed code belongs to main, and a single-item code PR whose code commit is untagged. Keep the existing spec refusal, reopen and single-item mixed assertions.

## Non-goals

Keep the existing forge, deployment and seat proof requirements.

## Acceptance

```sh
cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --lib scoped_preview_pages_only_current_eligible_keys_and_reuses_prefetch
```
