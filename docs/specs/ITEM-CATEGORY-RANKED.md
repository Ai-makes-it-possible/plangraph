# ITEM-CATEGORY-RANKED

- plan_source. Keeper item `plangraph:ITEM-CATEGORY-RANKED`, D-6686, D-7088, rules 3.59 and 3.76. SHA-256 of the reviewed umbrella input b37385763462cecaa9e84874b9ec6a0a4f93bb1b78b641879f4cb53d959ec682
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 51f0575a63e6329663d297e5490266c13d3ddfcf982b143685b2af837735b95d
- tree SHA-256. 0ebb9ea46d5f7441c3f2f6bdcf2af678fdef988d69ab74844bd517f83b0f073c
- evidence_after_deploy. Record activation revision, classified and uncategorized totals, seven days of per-category merge and ready counts, and any 48-hour alerts before deciding on a reserved share.

## Objective

Publish the native category page and observe the ranked-item experiment using the single Keeper projection.

## Decision sources

CATEGORY-RANK-CORE is the sole owner of the native migration, catalog and item operations, rank projection, ready and feeder comparator, and published category wire. Its twelve-seed list, catalog revision and numeric tail rank supersede the old umbrella design. CATEGORY-BACKFILL-LIVE owns the batch and its concurrent-edit fence. CATEGORY-WEB-TABLE owns the crate, workspace registration and mount. CATEGORY-WEB-SAVE owns any authorized browser mutation. The umbrella delivers only the native publisher boundary and read-only experiment observation.

## State and ownership

The publisher consumes the legacy renderer’s staged HTML and a revision-bound component bundle. It does not write Keeper state or compute rank. Oversight owns the observer’s durable per-check data via `rust/plangraph-cli/src/oversight/runner.rs:93` and the open/cleared finding state via `rust/plangraph-cli/src/oversight/inbox.rs::observe_with_coverage`. Checkpoint the first provably ready-without-merge time and rolling UTC daily totals by project/category. Emit an urgent starvation signal on every complete observation after 48 hours with ready work and no merge. Use a stable host/check/project/category subject so the existing inbox owns one open finding and notifies only on opening or reopening. A complete recovery clears it; incomplete reads leave the checkpoint and existing finding intact. Reopening after a later starvation interval uses the normal inbox lifecycle. Preserve merge-time category provenance.

## Call paths

Wire the native subcommand through `rust/plangraph-cli/src/main.rs::run`. Keep the dispatcher within its pinned line count with a thin delegation and no new inline publication logic. Keep the frozen renderer invoked by `deploy/systemd/plangraph-render.service:24` as the sole assembler of the base HTML. Extend that same unit to call the trusted installed `plangraph` publisher on the staged output before validation and the existing in-place publish. Pass the verified export revision and staged bundle location. Read the category wire from the existing `snapshot-data` element in `src/plangraph/web/page_template.html:109`; scope the frozen template and JS/CSS directory consumed at `src/plangraph/render.py:345` through `src/plangraph/render.py:352`. Until the render deployment explicitly enables the shipped bundle, pass the assembled page through byte-for-byte even if Keeper has begun emitting category fields. After enablement, for a versioned page, require one bound mount marker and a schema- and revision-matching staged bundle, then inject it only at that marker. Verify HTML, build stamp, publication path and output inode contract before exposing the completed bytes. Failure leaves the previous page intact. The read-only table slice supplies the mount and bundle; keep category-enabled publication suppressed until its accepted artifact exists.

Register `category.experiment` in the existing `rust/plangraph-cli/src/oversight/checks.toml`, `rust/plangraph-cli/src/oversight/checks/mod.rs::CHECK_IDS`, and the evaluator dispatch. Schedule it on the already deployed `deploy/systemd/pg-oversight.service:7` due runner. Use the existing configured period and inbox destination mechanisms, with a 15-minute cadence and the existing Keeper role in this check’s checks row. Enable the observer on the authoritative Keeper runner only. Require one complete recovery sample to clear. `rust/plangraph-cli/src/oversight/config.rs::checks_toml_matches_registry` must pass. Do not add a monitored systemd timer entry for an in-process check. Implement the observer in `oversight/checks/category_experiment.rs` and consume only verified published readiness and merge receipts.

- E1. Publish an uncategorized legacy snapshot without requesting a category bundle.
- E2. Assemble a native page for a versioned snapshot with staged assets.
- E3. Run the existing oversight observation path against the seven-day category experiment fixture.

## Reuse

Run the deployed render command chain against temporary staged inputs for X2. Drive the real configured oversight runner against a temporary persisted store across due ticks for X3. Keep deployment and host guides within their inherited ceilings by replacing existing text in place. CATEGORY-BACKFILL-LIVE owns the touched Keeper operations guide; this card uses its focused publisher guide and the systemd deployment guide.

A legacy no-growth ceiling records a file already above the 400-line guidance at the pinned base. In that file make only in-place replacements or extractions, with no net growth. Keep added behavior in the scoped bounded files. A lower specific ceiling in the tree governs a file being split by this slice.

Consume published snapshots and existing merge receipts. Before umbrella closure, read back CATEGORY-RANK-CORE’s catalog mutations, compatibility and comparator proof, the backfill result and browser publication evidence. Obtain a separate operator decision before any reserved share or browser write.

## Tests

Every named test below is new. The renderer’s `changed` marker applies to every test added by this implementation. The per-test annotation gives the file status.

- X1. E1, changed. cargo target category_publisher::category_publisher_keeps_legacy_snapshot_without_bundle. Asserts B1's outcome. `rust/plangraph-cli/tests/category_publisher.rs` (new test, new file).
- X2. E2, changed. cargo target category_publisher::category_publisher_embeds_bound_table_assets. Asserts B2's outcome. `rust/plangraph-cli/tests/category_publisher.rs` (new test, new file).
- X3. E3, changed. cargo target category_publisher::category_experiment_reports_starvation. Asserts B3's outcome. `rust/plangraph-cli/tests/category_publisher.rs` (new test, new file).

## Non-goals

Reserved shares before the experiment is read, reprioritizing numeric values, inferring categories for terminal history, a new web app or a Node source change.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A legacy snapshot publishes without the category bundle and the legacy table remains usable. | X1 |
| B2 | E2 | The deployed render unit’s publication chain calls the trusted publisher and installs a matching staged bundle. An absent or mismatched bundle preserves the prior page and inode. | X2 |
| B3 | E3 | Successive runs of the registered due check across restarts produce seven UTC days of totals, one open finding at 48 hours, no clear on incomplete input, recovery, and a reopened finding only on renewed starvation. | X3 |

Run the card check from the checkout root.

```sh
sh -ec '
run() {
  row=$1; test_name=$2; shift 2
  output=$(cargo test --locked --manifest-path rust/Cargo.toml "$@" "$test_name" -- --exact --format pretty --color never) || { printf "%s\n" "$output"; return 1; }
  printf "%s\n" "$output"
  printf "%s\n" "$output" | grep -Fxq "test $test_name ... ok" || { printf "%s missing passing result: %s\n" "$row" "$test_name" >&2; return 1; }
}
run X2 category_publisher_embeds_bound_table_assets -p plangraph-cli --test category_publisher
run X3 category_experiment_reports_starvation -p plangraph-cli --test category_publisher
'
```

For umbrella closure, record the live experiment and the CATEGORY-WEB-TABLE artifact and browser receipts. CATEGORY-WEB-SAVE supplies any separately authorized write proof.

Run the card’s separate heldout check as well as the main check.
