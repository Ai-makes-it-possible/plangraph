# DISK-HYGIENE-CLEANS-WITHOUT-PRIVILEGED-READER

- plan_source. pipeline-plan-1112 and D-7461 decision D2, superseding D-7330. Batch brief SHA-256 dce824d2027b76f6238912616145b28c30cb1696777042c4c0bff14cd4b0908d
- base commit. ab516e986cd7da1db1f6db3d9f861b31e55132c4
- card SHA-256. a727771438d42611a79b2acee5bfc3b695ed038c07c6a8ce55366a074852ace1
- tree SHA-256. e4b5d42599a66eb3a5236e8809b5a668d0a45bef49ecf821542f03384e6caa49
- evidence_after_deploy. Inspect the preview on each configured host, release deletion on that host, then observe a timer pass retaining a live tree and reclaiming positive bytes.

## Objective

Reclaim idle rebuildable trees on Linux using only the host service UID. Make the first pass a preview and keep deletion behind an explicit per-host release.

## Cleanup contract

- Count and report a run directory without `record.json` and continue to its siblings. Protect the directory, including any `attempt.delivered` delivery marker. An unreadable or malformed existing record remains a protection error. [rust/worker-core/src/disk_hygiene.rs::Guards::load_reporting]
- The default inventory collects readable cwd, executable, open files, maps and Cargo allocations from local proc. Retain positive evidence even when another operation for that PID fails. Report each unreadable PID and its process name when available. Recheck process paths, live run ownership, pins, site protections and leases at removal. An unreadable task alone gives no keep reason. Explicit reader mode is available for compatibility. [rust/worker-core/src/disk_runtime_inventory.rs::hygiene_cleanup_references_from; rust/worker-core/src/bin/pg_disk_hygiene/linux_pass.rs::execute_with]
- Use a 24-hour minimum over the full candidate tree, keeping longer provider cutoffs. Terminal Git worktrees still require the existing clean, published commit and ownership proofs. Recognize owned test scratch under the account temp root and literal `/tmp`, including `pg-affected-*`, pytest basetemp, `pgtest-*`, `.tmp*` and `tmp*` with the selector lease marker or a producer layout such as `affected_outcomes.py`, `pg-spawnd` or `pytest-*`. Keep the selector lease where available and always observe the built-in `basic-analysis` protection. [rust/worker-core/src/disk_hygiene_plan_site_roots.rs::test_scratch_layout; rust/worker-core/src/disk_finished_runs.rs::sweep_finished_runs_with_units]
- Host-sync publishes and reads back the user copy of `pg-process-cwds` through its ordinary binary receipt. Its legacy process modes count denied or vanished entries and its hygiene protocol includes unreadable PID diagnostics. Remove the root-owned reader destination from the deploy manifest. [rust/plangraph-cli/src/host_sync_release/process_reader.rs::current; rust/worker-core/src/bin/pg-process-cwds.rs; deploy/manifest.toml]
- Report the minimum final `free_bytes` with `free_bytes_mount`, the mount name for each device, and the affected mount in pressure alarms. Ignore pseudo mounts without an owned cleanup tree. An owned tree on a tmpfs makes that filesystem eligible for sampling. [rust/worker-core/src/disk_hygiene_devices.rs::Layout::sample_cleanup_devices; rust/worker-core/src/disk_hygiene_plan.rs::HygieneReport::pressure_events]
- The first pass writes `disk-hygiene-delete-preview.json` in state with the estimated bytes and eligible paths in descending size order. Apply requires the service's `--apply`, a previous preview and `PG_DISK_HYGIENE_DELETE=1`. Otherwise report `would_free_bytes` and finish in preview mode. [rust/worker-core/src/bin/pg_disk_hygiene/release.rs::ReleasePolicy]

## Verification

Use isolated proc and state fixtures through the Linux pass. Cover missing records, unreadable foreign and own processes, readable cwd, exe, file and map references, fresh contents, pins, active runs, protected projects, marked temp layouts, mount filtering and the two deletion controls. Verify host release readback against the user binary.

## Entry points

- E1. Run the scheduled Linux filesystem hygiene pass.
- E2. Publish and read back the user process reader through host-sync.
- E3. Route a hygiene pressure event to Keeper.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A delivery-only directory survives and its missing record is reported without aborting the pass. | X1 |
| B2 | E1 | Observable process evidence, freshness, live runs, pins and protected projects keep the relevant trees. A preview precedes release, then apply removes eligible Cargo and test scratch. | X2 |
| B3 | E1 | An empty tmpfs contributes no pressure reading. A tmpfs with owned scratch is sampled and named in the receipt. | X3 |
| B4 | E2 | Host-sync verifies the user artifact digest and distinguishes its protocol readback. | X4 |
| B5 | E3 | Routed pressure alerts include the mount when the outbox receipt provides one. | X5 |
| S1 | E1 | Each configured host reclaims positive bytes after its deletion release and keeps a live tree. | judged: the fixture cannot attest deployed storage / the timer reports positive bytes and retains the live tree / the host preview and timer receipt |

## Tests

- X1. E1, changed. cargo target pg-disk-hygiene::tests::delivery_only_run_does_not_abort_hygiene. Asserts B1's observable result.
- X2. E1, changed. cargo target pg-disk-hygiene::release_tests::release_preview_and_apply_use_observable_processes. Asserts B2's observable result.
- X3. E1, changed. cargo target pg-disk-hygiene::release_tests::release_preview_samples_tmpfs_only_when_it_has_cleanup_trees. Asserts B3's observable result.
- X4. E2, changed. cargo target plangraph_cli::host_sync::release::process_reader::tests::release_readback_rejects_process_reader_without_inventory_protocol. Asserts B4's observable result.
- X5. E3, changed. cargo target plangraph_cli::host_link_bridge::pressure_tests::hygiene_pressure_alert_names_the_mount. Asserts B5's observable result.
