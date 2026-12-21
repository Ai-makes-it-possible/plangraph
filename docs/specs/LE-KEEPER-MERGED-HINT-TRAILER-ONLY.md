# LE-KEEPER-MERGED-HINT-TRAILER-ONLY

- plan_source: Supplied Keeper brief for `plangraph:LE-KEEPER-MERGED-HINT-TRAILER-ONLY` and D-7358 §16b.
- base commit: `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`
- card SHA-256: 7fc793b25ceffbe29ca15d4f8c14c7b325020b2f69779c82256ec3cb3a895e7d
- tree SHA-256: 74bd9aae12a6bdc912504805be5845c9af4fa0fe9958838a78aa9d48274f5631
- evidence_after_deploy: Record the ready hint and claim result for an open item whose default-branch trailer landed only the specification, then verify a mixed landing still requires reconciliation.

## Objective

Allow an item to be claimed after its specification lands.

## Decision sources

- `context_sources.py::work_index` and `context_sources.py::plan_item_commits` supply uncancelled default-branch candidates. Preserve full and bare key matching and the original commit order.
- `delivery/classify.rs::spec_path` supplies the existing merge-close path rule. Share its implementation and recognize paths under `docs/specs/`, `changelog.d/` and `docs-map.d/`, plus the exact path `.docs-map`. Compare each candidate to its first parent. Require at least one changed path and keep a candidate eligible as delivery if the diff is unavailable or includes a path outside those sets.

## State and ownership

Keep the original repository index available to existing evidence callers. Cache the claim projection with its default tip in `context_sources.py::work_index`. Recompute the projection if the tip changes or a classification is incomplete, reusing classifications for immutable commit IDs. The check writes no Keeper state.

## Call paths

- `store_context.py::_claim_guard` and `store_context.py::_ready_items` consume the filtered trailer candidates through `_indexed_delivery`. Preserve open PR and decision-only guards. A spec-only landing can appear in the ready and show context as `spec landed SHORT_SHA`.
- `store_context.py::_work` projects show and brief candidates before applying the display limit. `_stale_reason` prefers any remaining delivery to the spec notice.
- `keeper_policy.rs::run` accepts `plangraph keeper-policy claim-landings` with JSON repository and ordered commit groups on stdin. It returns a filtered index and spec hints. A request with a key returns the work and hint for that key.

## Reuse

Extend the tree walk in `deploy_snapshot/objects.rs::Objects::first_parent_diff` so claim checks can stop at the first changed path outside the spec set. Merge-close reads the full diff and uses the same path predicate.

## Tests

- `spec_paths_are_partitioned_from_mixed_and_code_landings` drives the native policy with immutable fixture commits.
- `keeper_allows_spec_only_claims_and_surfaces_the_landing_sha` drives the Keeper bridge and, with a disposable PostgreSQL fixture, the public claim, ready and show entry points. It checks that recent specs cannot hide an older delivery.

## Non-goals

Done-check path matching remains open. The Keeper stores `done_criteria` as prose in `store_context.py::_premise_context`; this change uses the commit diff and existing delivery signals.

## Acceptance

```sh
cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test keeper_claim_landings
```
