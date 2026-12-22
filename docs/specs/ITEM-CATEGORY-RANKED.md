# ITEM-CATEGORY-RANKED

- plan_source. Keeper item `plangraph:ITEM-CATEGORY-RANKED`, D-6686, D-7088, rules 3.59 and 3.76. SHA-256 of the reviewed umbrella input b37385763462cecaa9e84874b9ec6a0a4f93bb1b78b641879f4cb53d959ec682
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 659beab0c6add09ed24240e2068d87c0a91f58101e142e2176e02e8dc1ffe890
- tree SHA-256. b858f2635aabbeec92431b9c9a2881cee6abd792008189cc330c8c64c7717d3b
- evidence_after_deploy. Record activation revision, classified and uncategorized totals, seven days of per-category merge and ready counts, and any 48-hour alerts before deciding on a reserved share.

## Objective

Publish the native category page and observe the ranked-item experiment using the single Keeper projection.

## Decision sources

CATEGORY-RANK-CORE is the sole owner of the native migration, catalog and item operations, rank projection, ready and feeder comparator, and published category wire. Its twelve-seed list, catalog revision and numeric tail rank supersede the old umbrella design. CATEGORY-BACKFILL-LIVE owns the batch and its concurrent-edit fence. CATEGORY-WEB-TABLE owns the crate, workspace registration and mount. CATEGORY-WEB-SAVE owns any authorized browser mutation. The umbrella delivers only the native publisher boundary and read-only experiment observation.

## State and ownership

The publisher consumes the legacy renderer’s staged HTML and a revision-bound component bundle. It does not write Keeper state or compute rank. Oversight owns the observer’s durable per-check data via `rust/plangraph-cli/src/oversight/runner.rs:93` and the open/cleared finding state via `rust/plangraph-cli/src/oversight/inbox.rs::observe_with_coverage`. Checkpoint the first provably ready-without-merge time and rolling UTC daily totals by project/category. Emit an urgent starvation signal on every complete observation after 48 hours with ready work and no merge. Use a stable host/check/project/category subject so the existing inbox owns one open finding and notifies only on opening or reopening. A complete recovery clears it; incomplete reads leave the checkpoint and existing finding intact. Reopening after a later starvation interval uses the normal inbox lifecycle. Preserve merge-time category provenance.

## Call paths

Wire the native subcommand through `rust/plangraph-cli/src/main.rs::run`. Keep the dispatcher within its pinned line count with a thin delegation and no new inline publication logic. Keep the frozen renderer invoked by `deploy/systemd/plangraph-render.service:24` as the sole assembler of the base HTML. Extend that same unit to call the trusted installed `plangraph` publisher on the staged output before validation and the existing in-place publish. Pass the verified export revision and the installed bundle root. Read the category wire from the existing `snapshot-data` element in `src/plangraph/web/page_template.html:109`; scope the frozen template and JS/CSS directory consumed at `src/plangraph/render.py:345` through `src/plangraph/render.py:352`. Until the render deployment explicitly enables the shipped bundle, pass the assembled page through byte-for-byte even if Keeper has begun emitting category fields. After enablement, for a versioned page, require one bound mount marker and a verified, installed bundle for the full export revision, then inject it only at that marker. Verify HTML, build stamp, publication path and output inode contract before exposing the completed bytes. Failure leaves the previous page intact. The read-only table slice supplies the mount and bundle; keep category-enabled publication suppressed until its accepted artifact exists.

Register `category.experiment` in the existing `rust/plangraph-cli/src/oversight/checks.toml`, `rust/plangraph-cli/src/oversight/checks/mod.rs::CHECK_IDS`, and the evaluator dispatch. Schedule it on the already deployed `deploy/systemd/pg-oversight.service:7` due runner. Use the existing configured period and inbox destination mechanisms, with a 15-minute cadence and the existing Keeper role in this check’s checks row. Enable the observer on the authoritative Keeper runner only. Set `signal = "ready category without a merge"`, `algorithm = "threshold"`, `period = 900`, `hosts = ["keeper"]`, `dedup = "category.experiment:<host>:<subject>"`, `to = ["overseer"]` and `clear_after = 1`. Set the recovery threshold explicitly because `rust/plangraph-cli/src/oversight/config.rs::clear_default` returns three. The exact ten inserted lines are one blank separator, `[[check]]`, and eight assignments for id, signal, algorithm, period, hosts, dedup, to and clear_after. Delete only the blank separators at pinned `rust/plangraph-cli/src/oversight/checks.toml:13`, `rust/plangraph-cli/src/oversight/checks.toml:23`, `rust/plangraph-cli/src/oversight/checks.toml:32` and `rust/plangraph-cli/src/oversight/checks.toml:42` to finish at 400 without changing other entries. `rust/plangraph-cli/src/oversight/config.rs::checks_toml_matches_registry` must pass. Do not add a monitored systemd timer entry for an in-process check. Implement the observer in `oversight/checks/category_experiment.rs` and read ready rows through the authenticated `v1/ready` endpoint already used at `rust/plangraph-cli/src/throughput/readiness.rs:270`. Do not use the PR-readiness projection as Keeper eligibility. Reuse repository resolution from `rust/plangraph-cli/src/oversight/checks/operational_sources.rs::forge`. Extend `rust/plangraph-cli/src/throughput/items_landed.rs` with a bounded seven-day timed read over the existing `throughput_item_landing` table and its contiguous hourly coverage; preserve the existing 24-hour API for other callers. The observer joins receipt item and `landed_at` UTC epoch seconds against Rank Core’s immutable `category_landing` rows, carrying `category_at_merge` as a slug or an explicit null. Absent or conflicting provenance is unknown coverage, not a null category, and must not clear an alert. Keep recording coverage and display the missing count. Enable the experiment only after CATEGORY-RANK-CORE’s E2/B2 producer and PostgreSQL-to-snapshot receipt check pass on the deployed path.

- E1. Publish an uncategorized legacy snapshot without requesting a category bundle.
- E2. Assemble a native page for a versioned snapshot with staged assets.
- E3. Run the existing oversight observation path against the seven-day category experiment fixture.
- E4. Run the read-only bundle verifier on a private release-stage directory.

## Bundle contract

This card owns `docs/contract/category-table-bundle-v1.json` and the consumer; CATEGORY-WEB-TABLE owns the committed mount, builder, and release artifact. The render unit enables category injection only when `PLANGRAPH_CATEGORY_TABLE=1`; unset or `0` passes through byte-for-byte. Enabled deployments set `PLANGRAPH_CATEGORY_BUNDLES` to the installed release-artifact root. Use the full lowercase 40-character Git object ID `source_commit` of the verified export. The export abbreviates the verified archive commit at `src/plangraph/live_follow.py:627`. Use the same `PLANGRAPH_LIVE_TREE` checkout as the export to resolve that prefix to exactly one object, require that object to be a commit, and verify the staged page carries the same original export stamp. Refuse a missing, ambiguous or mismatched result before reading the installed bundle. Pass the full revision to the publisher. Read only `<root>/<source_commit>/manifest.json` and its sibling `category-table.js` as regular files under that revision directory.

The manifest has exactly `schema`, `source_commit`, `asset` and `sha256`. Schema is the literal `category-table-v1`, asset is the literal `category-table.js`, and `sha256` is the lowercase 64-hex digest of the asset bytes. The UTF-8 asset is a self-contained generated script with inline Wasm bytes and no relative file or network fetch. It initializes once against the existing `#snapshot-data` JSON and the unique mount `<div id="category-table-root"></div>`. The source template places `<!-- category-table-bundle -->` immediately after the mount. After complete verification replace exactly that comment with one inline classic `<script>` element containing the verified asset bytes followed by `</script>`. Preserve the remaining HTML. Refuse missing or duplicate markers and keep the prior published bytes and inode. Reject an ASCII case-insensitive closing script delimiter in the asset even if its digest matches. Include end-tag candidates followed by HTML whitespace, `/` or `>`.

The publisher and `plangraph verify-category-bundle --revision REV --dir DIR` call the same validator in the scoped native publisher module. It checks the closed manifest, full revision, regular asset and manifest files, UTF-8, digest and closing script delimiter. The CLI reads the private staged directory and leaves it unchanged. CATEGORY-WEB-TABLE must pass that CLI against the exact staged directory before it can be atomically installed. Publication rechecks the installed bytes through the same validator before modifying the staged HTML.

## Reuse

Run the deployed render command chain against temporary staged inputs for X2. Use a temporary Git checkout for X5's unique and missing prefixes and a controlled resolver result for the ambiguity branch. Register X3 under the existing test-only `oversight::runner_tests` module. Use the same `run_checks` runner invoked by `rust/plangraph-cli/src/oversight/mod.rs:92`, starting from `Config::parse(BUILTIN)` and its actual category check row. Inject the existing `FakeClock` and controlled fixture inputs, advance through seven UTC days, and reopen a temporary `Store` on each tick. Drive `forced = None` so cadence is exercised. Setup seeds ready and landing data, never the runner’s persisted checkpoints or inbox. Do not expose a production clock override. Keep deployment and host guides within their inherited ceilings by replacing existing text in place. CATEGORY-BACKFILL-LIVE owns the touched Keeper operations guide; this card uses its focused publisher guide and the systemd deployment guide.

A legacy no-growth ceiling records a file already above the 400-line guidance at the pinned base. In that file make only in-place replacements or extractions, with no net growth. Keep added behavior in the scoped bounded files. A lower specific ceiling in the tree governs a file being split by this slice.

Consume published snapshots and existing merge receipts. Before umbrella closure, read back CATEGORY-RANK-CORE’s catalog mutations, compatibility and comparator proof, the backfill result and browser publication evidence. Obtain a separate operator decision before any reserved share or browser write.

## Tests

Every named test below is new. The renderer’s `changed` marker applies to every test added by this implementation. The per-test annotation gives the file status.

- X1. E1, changed. cargo target category_publisher::category_publisher_keeps_legacy_snapshot_without_bundle. Asserts B1's outcome. `rust/plangraph-cli/tests/category_publisher.rs` (new test, new file).
- X2. E2, changed. cargo target category_publisher::category_publisher_embeds_bound_table_assets. Asserts B2's outcome. `rust/plangraph-cli/tests/category_publisher.rs` (new test, new file).
- X3. E3, changed. cargo target plangraph_cli::oversight::runner_tests::category_experiment::category_experiment_reports_starvation. Asserts B3's outcome. `rust/plangraph-cli/src/oversight/runner_tests/category_experiment.rs` (new test, new file).
- X4. E4, changed. cargo target category_publisher::category_bundle_verifier_checks_release_stage. Asserts B4's outcome. `rust/plangraph-cli/tests/category_publisher.rs` (new test, new file).
- X5. E2, changed. cargo target category_publisher::category_publisher_resolves_export_abbreviation. Asserts B5's outcome. `rust/plangraph-cli/tests/category_publisher.rs` (new test, new file).
- X6. E2, changed. cargo target category_publisher::category_publisher_refuses_duplicate_marker_and_script_end_tag. Asserts B6's outcome. `rust/plangraph-cli/tests/category_publisher.rs` (new test, new file).

## Non-goals

Reserved shares before the experiment is read, reprioritizing numeric values, inferring categories for terminal history, a new web app or a Node source change.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A legacy snapshot publishes without the category bundle and the legacy table remains usable. | X1 |
| B2 | E2 | The deployed render chain injects the verified installed asset as one script element. A missing bundle, schema mismatch, revision mismatch, digest mismatch or absent marker preserves the prior page and inode. | X2 |
| B3 | E3 | Successive runs of the registered due check across restarts produce seven UTC days of totals, one open finding at 48 hours, no clear on incomplete input, recovery, and a reopened finding only on renewed starvation. | X3 |
| B4 | E4 | Invoke the real verifier on a good stage and on independent schema, revision and digest mismatches. Check exit results and leave the candidate bytes unchanged. | X4 |
| B5 | E2 | A unique short export stamp selects the bundle at its full commit path. Missing or ambiguous prefixes and a mismatched HTML stamp refuse before lookup and preserve the published page. | X5 |
| B6 | E2 | Test a second marker and a digest-matching asset containing a mixed-case closing script delimiter separately. Each refuses with the corresponding error and preserves the previous page and inode. | X6 |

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
run X3 oversight::runner_tests::category_experiment::category_experiment_reports_starvation -p plangraph-cli --lib
run X4 category_bundle_verifier_checks_release_stage -p plangraph-cli --test category_publisher
run X5 category_publisher_resolves_export_abbreviation -p plangraph-cli --test category_publisher
run X6 category_publisher_refuses_duplicate_marker_and_script_end_tag -p plangraph-cli --test category_publisher
'
```

For umbrella closure, record the live experiment and the CATEGORY-WEB-TABLE artifact and browser receipts. CATEGORY-WEB-SAVE supplies any separately authorized write proof.

Run the card’s separate heldout check as well as the main check.
