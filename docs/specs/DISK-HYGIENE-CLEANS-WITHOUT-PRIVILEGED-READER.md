# DISK-HYGIENE-CLEANS-WITHOUT-PRIVILEGED-READER

- plan_source. pipeline-plan-1112 and D-7461 decision D2, superseding D-7330. Batch brief SHA-256 dce824d2027b76f6238912616145b28c30cb1696777042c4c0bff14cd4b0908d
- base commit. ab516e986cd7da1db1f6db3d9f861b31e55132c4
- card SHA-256. 06afd0632365fc836109a053fffbe343324492582ae3715983c2f64266a4fe6a
- tree SHA-256. 2966a5215f17a34358db0259cb67328177dadd9c90a199fbdf038ce0c901fe80
- evidence_after_deploy. Inspect the preview on each configured host, release deletion on that host, then observe a timer pass retaining a live tree and reclaiming positive bytes.

## Objective

Reclaim idle rebuildable trees on Linux using only the host service UID. Make the first pass a preview and keep deletion behind an explicit per-host release.

## Cleanup contract

- Count and report a run directory without `record.json` and continue to its siblings. Protect the directory, including any `attempt.delivered` delivery marker. Follow symlinked run directories for their records and protect dangling run-directory links. An unreadable or malformed existing record remains a protection error. [rust/worker-core/src/disk_hygiene.rs::Guards::load_reporting]
- Hygiene, cache trimming, sweeping and reaping share one scanner for readable cwd, executable, open files, maps and Cargo allocations from local proc. Retain positive evidence even when another operation for that PID fails. Report each unreadable PID and its process name when available. Recheck process paths, live run ownership, pins, site protections and leases at removal. An unreadable task alone gives no keep reason. Explicit reader mode is available for compatibility. [rust/worker-core/src/disk_runtime_inventory.rs::hygiene_cleanup_references_from; rust/worker-core/src/bin/pg_disk_hygiene/linux_pass.rs::execute_with]
- The automatic reaper requires at least one observed cwd for hand-writer cleanup and finished-run target cleanup. A partial inventory with a cwd can still authorize an idle path after the remaining safety proofs pass. A readable name that identifies a build tool marks the host busy for synchronous cache trims even when the tool's paths cannot be read. Path-only projections report the unreadable count, and the scheduled report carries the PID and name details. [rust/worker-core/src/reaper/automatic.rs::with_cleanup; rust/worker-core/src/reaper/finished_targets.rs::reap_finished_targets; rust/worker-core/src/disk_runtime_inventory.rs::scan_pid; rust/worker-core/src/disk_runtime.rs::host_cache_busy]
- Use a 24-hour minimum over the full candidate tree, keeping longer provider cutoffs. Rank ignored cache trees independently so reclaiming one does not change the age of its siblings. Terminal Git worktrees still require the existing clean, published commit and ownership proofs. Git status checks avoid optional index locks so their own writes cannot make a checkout look fresh. Recognize owned test scratch under the account temp root and literal `/tmp`, including `pg-affected-*`, pytest basetemp, `pgtest-*`, `.tmp*` and `tmp*` with the selector lease marker or a producer layout such as `affected_outcomes.py`, `pg-spawnd` or `pytest-*`. Keep the selector lease where available. A legacy test-layout marker leaves the scratch tree subject to the nested Git repository guard. Always observe the built-in `basic-analysis` protection, including nested or non-UTF-8 names. [rust/worker-core/src/disk_hygiene_plan_site_roots.rs::test_scratch_layout; rust/worker-core/src/disk_finished_runs.rs::sweep_finished_runs_with_units]
- Host-sync publishes and reads back the user copy of `pg-process-cwds` through its ordinary binary receipt. A reported false `process_reader_current` is a separate protocol diagnostic and leaves the receipt eligible to report the artifact installed. Its legacy process modes count denied or vanished entries and its hygiene protocol includes unreadable PID diagnostics. Remove the root-owned reader destination from the deploy manifest. [rust/plangraph-cli/src/host_sync_release/process_reader.rs::current; rust/worker-core/src/bin/pg-process-cwds.rs; deploy/manifest.toml]
- Report the minimum final `free_bytes` with `free_bytes_mount`, the mount name for each device, and the affected mount in pressure alarms. Ignore pseudo mounts without an owned cleanup tree. An owned tree on a tmpfs makes that filesystem eligible for sampling. Resolve the shared-memory root before applying its filesystem-based floors. [rust/worker-core/src/disk_hygiene_devices.rs::Layout::sample_cleanup_devices; rust/worker-core/src/disk_hygiene_plan.rs::HygieneReport::pressure_events]
- The first pass writes `disk-hygiene-delete-preview.json` in state with the estimated bytes and eligible paths in descending size order. Apply requires the service's `--apply`, a previous preview and `PG_DISK_HYGIENE_DELETE=1`. Otherwise report `would_free_bytes` and finish in preview mode. Both modes route pressure alerts. Pressure alone leaves preview successful. If writing the preview fails, return the populated report with the write error. [rust/worker-core/src/bin/pg_disk_hygiene/release.rs::ReleasePolicy]

## Verification

Use isolated proc and state fixtures through the Linux pass. Cover missing records, unreadable foreign and own processes, readable cwd, exe, file and map references, fresh contents, pins, active runs, protected projects, marked temp layouts, mount filtering and the two deletion controls. Run the CLI as an unprivileged user on the real proc filesystem with a deliberately unreadable process, fixture state and dry run. Verify host release readback against the user binary. Candidate handoff forwards the requested full, receipted or artifact-only scope to the digest-verified candidate. The retired privilege-only rollback probe has no candidate handoff. [rust/plangraph-cli/src/host_sync_release/rollout_handoff.rs::verify; rust/plangraph-cli/src/host_sync_release/readback.rs::readback_local]

## Entry points

- E1. Run the scheduled Linux filesystem hygiene pass.
- E2. Publish and read back the user process reader through host-sync.
- E3. Route a hygiene pressure event to Keeper.
- E4. Verify a landed host binary from its release receipt.
- E5. Reap hand-writer caches or checkouts with observable process evidence.
- E6. Collect the host build flag for synchronous target trimming.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A delivery-only directory survives and its missing record is reported without aborting the pass. | X1 |
| B2 | E1 | Observable process evidence, freshness, live runs, pins and protected projects keep the relevant trees. A preview precedes release, then apply removes eligible Cargo and test scratch. | X2 |
| B3 | E1 | An empty tmpfs contributes no pressure reading. A tmpfs with owned scratch is sampled and named in the receipt. | X3 |
| B4 | E2 | Host-sync verifies the user artifact digest and distinguishes its protocol readback. | X4 |
| B5 | E3 | Routed pressure alerts include the mount when the outbox receipt provides one, including during the unreleased timer preview. | X5, X11 |
| B6 | E4 | An otherwise valid staged-reader receipt reports the binary installed when the protocol diagnostic is false. | X6 |
| B7 | E1 | The unprivileged CLI uses real proc to exit zero and write a non-empty preview without deleting fixture trees. | X7 |
| B8 | E1 | Fresh terminal worktrees stay in place. Idle finished and fast-check worktrees appear in the preview. Eligible worktree caches and disposable clones are reclaimed without self-induced freshness changes. | X8, X9, X10 |
| B9 | E2 | An older installer can use the candidate for live and artifact-only release readback. A receipted timer repeat retains the verified release. | X12, X13 |
| B10 | E1 | After a preview and deletion release, eligible main and legacy targets older than 24 hours are removed while target pins, configured shared targets and embedded Git repositories are kept. | X14, X15, X16 |
| B11 | E5 | Failed or empty process inventories keep the target. A usable partial reply with a cwd outside the checkout permits reclaiming an otherwise eligible target. | X17 |
| B12 | E6 | An identified build tool contributes to the host build flag even when some of its process data is unreadable. Readable path evidence still protects only the trees it references. | X18 |
| S1 | E1 | Each configured host reclaims positive bytes after its deletion release and keeps a live tree. | judged: the fixture cannot attest deployed storage / the timer reports positive bytes and retains the live tree / the host preview and timer receipt |

## Tests

- X1. E1, changed. cargo target pg-disk-hygiene::tests::delivery_only_run_does_not_abort_hygiene. Asserts B1's observable result.
- X2. E1, changed. cargo target pg-disk-hygiene::release_tests::release_preview_and_apply_use_observable_processes. Asserts B2's observable result.
- X3. E1, changed. cargo target pg-disk-hygiene::release_tests::release_preview_samples_tmpfs_only_when_it_has_cleanup_trees. Asserts B3's observable result.
- X4. E2, changed. cargo target plangraph_cli::host_sync::release::process_reader::tests::release_readback_rejects_process_reader_without_inventory_protocol. Asserts B4's observable result.
- X5. E3, changed. cargo target plangraph_cli::host_link_bridge::pressure_tests::hygiene_pressure_alert_names_the_mount. Asserts B5's observable result.
- X6. E4, preserved. cargo target deploy_host_check::staged_process_reader_does_not_block_host_binary_deployment. Asserts B6's observable result.
- X7. E1, changed. cargo target disk_hygiene::real_proc_hygiene_publishes_a_preview_as_an_unprivileged_user. Asserts B7's observable result.
- X8. E1, changed. cargo target pg-disk-hygiene::pressure_tests::finished_run_sweep_preserves_worktree_referenced_by_unit_alias. Asserts B8's finished-run freshness and preview.
- X9. E1, changed. cargo target pg-disk-hygiene::tests::cli_arguments_sweep_two_roots_even_with_an_offline_mount. Asserts B8's fast-check preview and multiple worktree cache removals.
- X10. E1, changed. cargo target pg_worker_core::work_copies::reap::tests::disposable_clone_pass_reclaims_an_idle_clone_and_keeps_a_nested_project. Asserts B8's disposable clone removal and nested project protection.
- X11. E3, changed. cargo target pg-disk-hygiene::release_tests::release_preview_samples_tmpfs_only_when_it_has_cleanup_trees. Asserts B5's pressure routing before the host releases deletion.
- X12. E2, preserved. cargo target host_sync_release::previous_installer_activates_next_manifest. Asserts B9's live and artifact-only candidate readback.
- X13. E2, preserved. cargo target host_sync_rollout::timer_canary::timer_installs_future_manifest_with_staged_candidate. Asserts B9's receipted timer repeat.
- X14. E1, changed. cargo target main_target_cli::a_unit_pinning_the_checkout_root_does_not_stop_the_idle_main_target_sweep. Asserts B10's distinction between a checkout pin and a target pin.
- X15. E1, changed. cargo target main_target_cli::the_configured_shared_target_under_a_legacy_container_is_never_swept. Asserts B10's legacy sibling cleanup and configured target protection.
- X16. E1, changed. cargo target main_target_cli::an_aged_target_holding_a_bare_repository_survives_the_cli. Asserts B10's protection of embedded bare repositories.
- X17. E5, changed. cargo target pg_worker_core::automatic_reap::tests::authority_cases::hand_writer_gate_refuses_empty_inventory_and_accepts_partial_replies. Asserts B11's refusal and target removal outcomes.
- X18. E6, changed. cargo target pg_worker_core::disk_runtime::fallback_tests::observable_scan_retains_readable_foreign_paths_with_denied_descriptors. Asserts B12's build flag and path protection.
