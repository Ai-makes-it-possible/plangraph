# CATEGORY-TELEMETRY

- plan_source. Supplied sb7 order of 2026-12-21, `plangraph:CATEGORY-TELEMETRY`.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`
- card SHA-256. `8f8bc7093516c1ecc13d4eda5e604e8464d263acb2aadd2e23b9e03deaf9b072`
- tree SHA-256. `7b64911e47e085bb603674dc78207c09b856ca41566c8d17a769415149209d49`
- evidence_after_deploy. On the deployed Keeper, replay a read-only comparison against the ready list and one UTC day of merge evidence. The changelog names the Keeper rollout step or records no deploy needed with its reason (rule 9.23).

## Objective

Record daily merged, currently ready, starved, and uncategorised counts from the Keeper’s authoritative category and readiness state.

## Decision sources

Rule 3.35 and D-6826 preserve the slice-8 boundary. Require CATEGORY-RANK-CORE and SUPERSEDES-LINK-CLAIM-GATE before implementation. The supplied pr1 replan references the historical category hook and metric names. On this base, `src/plangraph/keeper/store_reap.py::_reap` has no category hook, and `src/plangraph/keeper/store_metrics.py::_put_metric` already upserts by day and metric. `src/plangraph/keeper/store_context.py::_ready_items` owns presentation status, including outstanding scope claims, reconfirmation, inventory freshness and in-progress delivery. Include only rows with `ready_status == "ready"` from an untruncated classification in the applicable project.

## State and ownership

The authenticated Keeper owns category and merge facts and its existing daily metrics table. Capture post-reap inputs from one consistent revision after the reap write lock has been released. Compute and upsert the complete day batch through the existing metrics writer. Refuse partial or stale snapshots, and fence overlapping reaps so an older observation cannot replace a newer one. Repeated runs update the same UTC day and metric. Count unique merged item keys by their proved merge timestamp. A category can alert only while it has at least one ready item and its starvation clock has reached 48 hours.

## Call paths

Use the installed Keeper native adapter registration in `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/daemon.rs::ready` to call an additive Rust post-success adapter around the existing reap entry point. Call `_ready_items` with `n=None`. Scheduled and manual reaps must reach it once. Preserve reap response, scope and permissions. The adapter reuses the unchanged stock ready method and existing metrics verb. Handle an interrupted metrics pass by retrying the next reap against current facts.

## Reuse

Use `store_metrics.py::_set_metrics` for existing metric validation and batch upserts and `store_context.py::_ready_items` for statuses. Recover historical metric names from the referenced slice before changing implementation. `tests/test_keeper_metrics.py::test_set_metrics_upsert_is_idempotent_per_day_metric` is the storage compatibility anchor.

## Tests

Drive the installed reap adapter in Rust. `category_reap_uses_keeper_ready_status` excludes a scope-stale item and includes its reconfirmed successor. `category_reap_alerts_at_48_hours_with_ready_work` exercises 47h59m, 48h and zero ready rows. `category_reap_upserts_daily_metrics` checks two same-day reaps, a later UTC day, deduplicated merges, prior metrics, and an uncategorised item. Category rows and alerts are absent at base.

## Non-goals

Category ranking, claim gates and existing daily metric consumers stay with their owning slices. The historical Python tests are a behavioral reference. All added behavior and fixtures are Rust.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test keeper_category_metrics`. Verify that all named fixtures are selected and compare the recorded live evidence to the pinned inputs where required. Resolve the open questions that affect implementation or live acceptance before enabling the corresponding behavior.

## Open questions

- Which clock applies before a category’s first proved merge? Use the first observed continuously ready time, or require a proved prior merge. Default proposed for owner confirmation is the first observed ready time, with gaps recorded as unknown.
- Does the historical uncategorised metric cover all active items or only classified ready items? Preserve the historical metric if recoverable. Default proposed if the source is unavailable is all active items, with a distinct ready count.
