# LE-WS-DISK-FULL-STALE-WORKTREES-AND-CAP-REFUSALS

- plan_source. Keeper item `plangraph:LE-WS-DISK-FULL-STALE-WORKTREES-AND-CAP-REFUSALS`, supplied batch digest.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `0db80514f3ffe94b395968c985a6f7098b257a39c611809dc7536d34cd81129e`.
- tree SHA-256. `c6854772fc57fbdde13e8f4d3c5ac5cb65771b3b62bea05183a825ffd589ef28`.
- evidence_after_deploy. Record one report/apply comparison on an approved host, disk and pool readings before/after, expected keep reasons, and an observed admitted and cap-refused run.

## Objective

Close the remaining disk-admission and reporting gaps without deleting active or unproved worktrees.

## Decision sources

- D-6767 records recurrence. D-6697 (router/docs/decisions-log.md:541 at the pinned routing revision) authorizes only its incident's verified clean pushed worktrees. D-6887 (same ledger, :351) orders stale fast-check discovery, approved job reaping, safe Cargo trimming, cap/refusal status, then live verification. Retain existing release slices.
- Use Layout.cache's existing cache parent resolution (disk_hygiene_plan_discovery.rs:214–219). Explicit `Layout.cache` comes first for fixtures, then absolute `XDG_CACHE_HOME`, then the host's home cache. Have pg-disk-hygiene.rs::execute_with supply the resolved parent instead of `None`; share the same resolver with Layout. Examine only direct `fc-*` children of that parent's `plangraph` directory and of the legacy home cache's `plangraph` directory when distinct. The candidate must be a direct, non-symlink directory with a nonempty safe slot name, owned by the worker UID, and satisfy private_targets.rs::cargo_target (regular .rustc_info.json, a real debug or release directory and no Cargo.toml). Require the existing idle age, complete process/ownership/pin evidence and removal guards. The prefix is a discovery hint. Current fast-check slots are chosen under leased target pools (fast_check_target.rs and fast_check_queue.rs::resolve_cargo_target) and remain protected by their existing leases.
- General reap continues to use pg_reap::classify_with_clean_age with its merged-into-main requirement. The D-6697 class gets a separate approved clean pushed-job mode in the existing classifier, reusing the same `live_protection` predicate and approved reaper boundary. Its approved exact upstream backup replaces the merged requirement only for that mode. Extend sweep_facts.rs with a dedicated exact-backup predicate. The current Facts.pushed (any containing origin ref) is insufficient. Require a registered agent-owned job worktree, exact safe path/branch/head and an explicit bounded approved job-root list. Query the verified repository origin noninteractively for the exact mapped branch and compare full OID to the checked-out head. A detached, missing, advanced, ambiguous or unreadable ref protects the tree. Bind approval to exact repo/path/branch/head. Never expand D-6697 into standing apply authority.
- Native admission already writes `status:"refused"`, `exit_code:8` and reason (native_writer_commands.rs::execute). run_owner_client.rs::settled also requires a numeric ended for terminal records. Fill the missing terminal fields at the producer and preserve the existing status reader contract.

## State and ownership

Disk hygiene owns cache discovery and reports. The approval-gated reaper owns worktree and journal mutations. Preserve quarantine, age, clean/ignored-file checks, exact job identity, branch, lock, active claim, mount and process protections. Recheck the exact live upstream OID, clean status and unchanged path/head under the existing creation fence immediately before quarantine and delete, including a resumed apply. A wrong or inaccessible proof protects the worktree. Do not delete the branch.

Before native Cargo-cap refusal, trim only lease-free target variants on the affected device within the remaining admission deadline and remeasure. For a refused launch, persist `run_id` from the accepted request, `role`, `cwd`, `status:"refused"`, numeric Unix-seconds `ended`, `exit_code:8` and sanitized `reason` with the existing `cargo_target_cap:` or other admission code. Publish through the same lifecycle writer as `refuse_card`, then hand the committed record to placement. Keep existing start metadata if present and create no fake start time. Transport may acknowledge the durable record separately from the terminal status. The operator-facing status must report refused and its nonzero exit even if transport success is zero. A retry reads the same run record and cannot emit a new terminal event for it.

## Call paths

Extend pg-disk-hygiene discovery/report for the validated legacy cache roots. Pass only registered, exactly authorized worktree candidates to the existing reaper mode and its journal. Normal periodic hygiene cannot delete out-of-root jobs on its own. Apply bounded idle trim via rust/worker-core/src/cargo_build_profile.rs::resolve_native for fresh and saved-run admission. At native_writer_commands.rs::execute publish the terminal refusal record before returning, and at placement.rs::native_call surface the durable status and alert from that record for local and forwarded launch. A missing or malformed record is a launch failure. Keep run_owner_client.rs::settled and the Python formatter contract unchanged.

## Reuse

Reuse disk_hygiene_plan_discovery.rs::Layout and FinalProof, private_targets.rs ownership/target predicates, pg_reap::live_protection, the approved reaper's journal and cargo_pool_trim.rs::enforce_pool_cap. Use run::lifecycle::publish for native refusal. Keep the cap and admission deadline.

## Tests

- `disk_hygiene_discovers_stale_fast_check_targets_in_configured_cache` distinguishes a proved legacy cache from live, unmarked or symlinked directories.
- `reaper_handles_only_approved_clean_remote_backed_job_trees` covers clean exact-remote, remote-moved, dirty, locked, pinned and unrelated out-of-root candidates. Exercise report mode and an interrupted apply.
- `cargo_cap_trims_idle_variants_before_refusal` proves admission after enough safe reclaim and a typed refusal when protected/active data keeps usage high. Retry cannot touch a leased target.
- `native_launch_logs_cap_refusal_from_durable_record` drives local and forwarded launch with the outer process returning success and inner status refused. Assert reason, alert, nonzero terminal result and separate completed/failed outcomes.

Test that the existing classifier still protects unmerged trees. In the approved path exercise clean unmerged exact upstream, an origin branch merely containing HEAD, a changed exact ref between report and apply, and remote lookup failure. In the native fixture exercise the existing owner wait path so run_owner_client::settled recognizes the persisted refused record and verify epoch-style numeric ended, exit 8 and a cap reason before the caller alerts.

## Non-goals

General deletion approval, moving personal worktrees, raising the Cargo cap or broad live rollout are outside scope.

## Acceptance

Run the card targets. Compare report and approved apply on the incident class and read back an actual native refusal and clean subsequent admission. Record the D-6887 slice dispositions in the keeper item.
