# CATEGORY-TELEMETRY

- plan_source. Supplied sb7 order of 2026-12-21, `plangraph:CATEGORY-TELEMETRY`.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`
- card SHA-256. `95cbcdad323b35de0262839fe3c4bfd86b688a7907319afdd18aeae42613c695`
- tree SHA-256. `98b30e617797cf7f00dd81ece1aa7c44086c8bd2d55e1e0545ae127415712ff4`
- evidence_after_deploy. On the deployed Keeper, replay a read-only comparison against the ready list and one UTC day of merge evidence. The changelog names the Keeper rollout step or records no deploy needed with its reason (rule 9.23).

## Objective

Record daily merged, currently ready, starved, and uncategorised counts from the Keeper’s authoritative category and readiness state.

## Decision sources

Rule 3.35 and D-6826 preserve the slice-8 boundary. Land CATEGORY-RANK-CORE, SUPERSEDES-LINK-CLAIM-GATE and the experiment owner in ITEM-CATEGORY-RANKED before this integration. `docs/specs/ITEM-CATEGORY-RANKED.tree.tsv:8` assigns `rust/plangraph-cli/src/keeper_policy/category/experiment.rs` to the predecessor. This item extends that projection in place. Keep the existing ready classifier from `src/plangraph/keeper/store_context.py::_ready_items`. Select only its untruncated `ready_status == "ready"` rows for the ready and starvation inputs. For merges, independently read the proved landed item key, UTC timestamp and category-at-merge from the category experiment's landing receipt reader. Use the `throughput_item_landing` table in `rust/plangraph-cli/src/throughput/database.rs` as the receipt linkage reference. `rust/plangraph-cli/src/throughput/items_landed.rs::items_landed` projects keys only. The category reader retains the proved timestamps it needs. The predecessor's reader must retain exact timestamps and coverage for the selected UTC days, including the starvation lookback. Missing joined evidence is a gap. A merged item can be `needs_reconcile` in `_ready_items` and still count in the landed stream.

## State and ownership

The category experiment remains the sole owner of aggregation, category-at-merge attribution and starvation state. Keeper owns the existing metrics table, with primary key `(day, metric)` in `src/plangraph/keeper/schema_pg.py:140`. Reserve `cat.` for these rows. Encode the project and category as a canonical JSON tuple with null as its own tag, use unpadded lowercase base32 of its SHA-256, and append a fixed metric suffix (`.merged`, `.ready`, `.starve` or `.uncat`). This fits the 64-character metric alphabet and distinguishes equal slugs in different projects. Expose one key encoder to the publisher and the report lookup. Use null category for the project uncategorised count. Capture post-reap inputs from a consistent, versioned snapshot after the reap’s own write transaction releases. Serialize and fence publication by snapshot revision. Emit a starvation alert only for a category with ready work when the elapsed clock reaches 48 hours, once until recovery. Deduplicate on project, item and UTC day, validate a project’s full day batch, and use one existing Keeper write transaction and `_put_metric` upserts. A failed publish leaves the previous batch intact and is retried from current facts on the next reap.

## Call paths

In the installed `plangraph keeper-policy serve-merge-refresh` path (`deploy/systemd/plangraph-keeper.service:12`), have `rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon.rs::serve` install a scoped Rust replacement for `src/plangraph/keeper/daemon.py::_make_store` before invoking the stock daemon. The factory calls the original, then wraps that instance’s bound `Store.reap` once and returns it. Refuse startup if the binding cannot be installed. Call original `reap(principal, now)` exactly once with unchanged authentication and results. On success use `_ready_items(n=None)` and the independent landed stream, then publish. Leave the late `python/daemon.rs::ready` merge-refresh callback alone. Both `snapshot_writer.py:178` and `api.py:597` call the bound method on the already wrapped store. Preserve existing outer request-lock and snapshot publication behavior. Refusals from the original reap publish nothing. Recoverable metrics failures record a gap without changing the successful reap result.

Publish the category rollout and metric contract in `docs/keeper-operations.md`. The first landing of either category source named in the tree includes its canonical `docs-map.d/<fragment>.map` rule targeting Keeper operations. Hand these two rules back to ITEM-CATEGORY-RANKED before its first source landing and verify coverage before running this follow-up. Carry either missing rule in this change if both scopes land together. Keep any already-landed canonical rule. The category files stay out of the unmapped inventory.

## Reuse

Use the predecessor's `category/experiment.rs` aggregation and alert lifecycle for both report and daily publication. Keep `category_metrics.rs` as an adapter only. Reuse the Keeper metric field validation and `_put_metric` in `src/plangraph/keeper/store_metrics.py`. The adapter uses the system-authenticated path and the existing transaction and upsert, so a project with more than 50 metric rows does not require multiple visible batches. The existing read-only reference `tests/test_keeper_metrics.py` anchors storage compatibility.

## Tests

| Test ID | File | File status |
| --- | --- | --- |
| `category_reap_binding_precedes_reaper_and_http` | `rust/plangraph-cli/tests/keeper_category_metrics.rs` | new |
| `category_reap_uses_keeper_ready_status` | `rust/plangraph-cli/tests/keeper_category_metrics.rs` | new |
| `category_reap_counts_merged_items_outside_ready_groups` | `rust/plangraph-cli/tests/keeper_category_metrics.rs` | new |
| `category_reap_upserts_project_scoped_daily_metrics` | `rust/plangraph-cli/tests/keeper_category_metrics.rs` | new |
| `category_reap_alerts_at_48_hours_with_ready_work` | `rust/plangraph-cli/tests/keeper_category_metrics.rs` | new |

Drive the installed daemon in Rust. `category_reap_binding_precedes_reaper_and_http` forces both entry points to run before the late ready callback and checks one binding per call. `category_reap_uses_keeper_ready_status` covers scope-stale and reconfirmed items. `category_reap_counts_merged_items_outside_ready_groups` proves duplicate receipts are deduplicated and merged rows classified `needs_reconcile` still count. `category_reap_upserts_project_scoped_daily_metrics` tests equal slugs in two projects, uncategorised rows, two same-day reaps, a new day and rollback on failed publication. `category_reap_alerts_at_48_hours_with_ready_work` checks 47h59m, 48h and zero ready rows.

## Non-goals

Keep category ranking, claim gates and the existing experiment scope with their owners. Add Rust behavior and fixtures. Keep the Python source and stock API unchanged.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test keeper_category_metrics`. Confirm every test ID in the table appears in the corresponding suite’s `-- --list` output and compare the recorded live evidence to the pinned inputs where required. Resolve the open questions that affect implementation or live acceptance before enabling the corresponding behavior.

## Open questions

- Which clock applies before a category’s first proved merge? Use the first observed continuously ready time, or require a proved prior merge. Default proposed for owner confirmation is the first observed ready time, with gaps recorded as unknown.
- Does the historical uncategorised metric cover all active items or only classified ready items? Preserve the historical metric if recoverable. Default proposed if the source is unavailable is all active items, with a distinct ready count.
