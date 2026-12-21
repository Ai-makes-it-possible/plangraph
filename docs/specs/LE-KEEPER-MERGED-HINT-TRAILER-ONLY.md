# LE-KEEPER-MERGED-HINT-TRAILER-ONLY

- plan_source: Keeper claim gate item and the PR 1560 fix brief.
- base commit: 6e886ac6e3
- card SHA-256: cbaba2bc1f32b3f351efb2b6ee273866e03514b793c82d48cfa4f38bb53a7dd1
- tree SHA-256: 2f170e3f7a7073c0e6f136f4677308725dc16f72e7872908c7bb3642d8f56ba9
- evidence_after_deploy: Check ready, show and claim on an open item after its specification lands. Check that a mixed landing still requires reconciliation.

## Objective

Allow an item to be claimed after its specification lands.

## Decision sources

- `context_sources.py::work_index` and `context_sources.py::plan_item_commits` supply uncancelled default-branch candidates. Preserve their trailer, revert and origin checks.
- The predicate in `delivery/classify.rs::spec_path` on the base accepts `docs/specs/`, `changelog.d/` and direct `.map` fragments under `docs-map.d/`. The shared Rust predicate uses these same paths. Require at least one changed path relative to the first parent. An empty, unreadable or mixed diff remains a delivery candidate for claim.
- `context_sources.py::_split` validates item keys before hint lookup. `context_sources.py::indexed_work` defines repository-local order. Apply it across full and bare item spellings. Compare eligible hints from different repositories by commit time.

## State and ownership

Retain the original index for evidence. The native context caches a projection only after every candidate object has been classified. A deadline or object read failure leaves the same index eligible for retry. Direct and indexed lookups share successful classifications by repository and object ID when the Git adapter supports caching. Concurrent reads merge their observations after reacquiring the interpreter lock. The classification writes no Keeper state.

The write set covers the PR and its review corrections, including paths restored to their main-branch versions and paths removed from the reviewed revision.

## Call paths

The installed daemon in `refresh_preview/daemon.rs::serve` binds the native policy to the Keeper context. `store_context.py::_claim_guard` and `_ready_items` consume the projected candidates through `_indexed_delivery`. `_work` supplies the direct show and brief context. `_stale_reason` retains real delivery and premise reasons and displays the spec SHA for active items with a spec-only landing.

## Reuse

Classify spec and code paths through the tree walk in `deploy_snapshot/objects.rs::Objects::first_parent_has_path`. Share the predicate with merge-close, which reads full diffs through `Objects::first_parent_diff`. The direct context reuses the existing trailer and revert reader and resolves the introducing merge only for the first displayed delivery.

## Tests

- `spec_paths_are_partitioned_from_mixed_and_code_landings` checks path boundaries, deletions, empty commits and reuse under an elapsed deadline.
- `keeper_allows_spec_only_claims_and_surfaces_the_landing_sha` checks the native Keeper binding with Git fixtures for both claim guard modes, bare and full trailer ordering, and older code below many specs. The database portion drives public claim, ready and show.
- The native fixture also retries an incomplete index, overlaps classifications from repository aliases, reuses the result on show, and covers malformed keys and adapters without an instance dictionary.

## Non-goals

Done-check path matching remains open. `store_context.py::_premise_context` consumes the item's prose done criteria. Preserve the existing open PR, decision and evidence gates.

## Acceptance

```sh
cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --lib keeper_policy::refresh_preview::python::claim::tests
```
