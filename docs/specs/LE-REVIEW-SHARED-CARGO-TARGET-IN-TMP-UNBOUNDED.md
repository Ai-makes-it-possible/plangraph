# LE-REVIEW-SHARED-CARGO-TARGET-IN-TMP-UNBOUNDED

- plan_source. Keeper item `plangraph:LE-REVIEW-SHARED-CARGO-TARGET-IN-TMP-UNBOUNDED` (batch p9sg digest). D-6841, D-6845, D-6887 and router rule 9.23. D-6797 governs manifest deployment.
- base commit. e75569ca387213a86155c6c1a8727b4f225d4b9a
- card SHA-256. 808767a9ab0b999a7fd0c9c61af96048e620c469ebf8b865c90a06448c5e1a23
- tree SHA-256. 084bf1984e5241e201b13adffa3cd7eaa4bb9733da8682d1a492c56f084d6202
- evidence_after_deploy. On an affected review host, compare two real review launches and both cache paths, record cap enforcement and legacy cleanup, trigger and clear a measured root alert, and retain a before/after dry-run breakdown of sweep protections.

## Objective

Keep review Cargo storage in the host’s leased, capped pool and make disk alerts and sweep decisions reflect actual ownership.

## Decision sources

- The historical 99.5 GB directory and the 153 `live-run` classifications come from the item digest. Base evidence already includes legacy cache trim tests in `pg_disk_hygiene/review_cache_tests.rs`, per-device top-consumer output in `flow_watchdog_hosts/disks.rs`, and terminal filtering in `disk_hygiene.rs::Guards::load_reporting`. Verify on the installed host that each is on the actual path. Keep the tests and mechanisms already in place.
- The existing `cargo_pool.rs::configured_cap_bytes` reads `PLANGRAPH_CARGO_TARGET_CAP_GB` before the host config. A site-managed build mount is valid when `launch.rs::admit_review_build` pins it. Otherwise the managed host cache is the primary. Select existing review slots from that pool. A temporary legacy target is a cleanup candidate only, never an admission fallback.
- For sweep decisions keep `sweep_runs.rs::finished` as the terminal classifier. In `Guards::load_reporting`, classify a local nonterminal `running` record as `stale_active_run` only if `record.json` mtime is at least 15 minutes before the observation, there is no pending recovery and `survivors` is missing or empty, and all recorded identities are positively gone. Check `pid`/`pid_start` and any recorded `supervisor_pid`/`supervisor_pid_start` using the probe semantics of `disk_finished_runs.rs::ended_locally`: definite ESRCH or a readable `/proc` birth time different from the recorded one counts as gone. Use `run/monitor.rs`'s `proc.group` or `proc.pgid` and a positive empty-member observation so a missing leader alone cannot release a live group. Require a valid process identity and unchanged row generation at the final check. Missing, unreadable or ambiguous identity/group/clock evidence stays protected. Queued, starting and stopped/resumable records stay on the existing ownership rules. An origin-only receipt and finished attempt do not make the checkout live. Preserve typed stopped/resumable ownership and pins when they apply. Unknown or malformed evidence blocks deletion with its own reason. Root alert threshold and lifecycle use rule 9.23 and existing flow-watchdog transition state. Prefer the already running host collector and watermark inventory over launching a fresh whole-filesystem scan in the review process.

## State and ownership

Move the pool `cargo_pool.rs::SlotLease` into the supervised attempt's `RunSpec.finish` via `FinishHook::with_group_cleanup`, composed with existing checkout cleanup. Before registration succeeds the launch path owns the lease and drops it on refusal or failed start. After registration the monitor owns it until group cleanup runs after success, failure, cancellation with an empty group or verified survivor reap. A retry obtains a fresh lease for its own attempt through `review_retry.rs` and cannot use a released target. A daemon crash drops the kernel lock, so extend the adjacent `SlotLeaseRecord` with a review lease tag and the owner attempt number. Admission records both before the launch can create processes. Retain ownership until the matching run generation is proven settled and its group empty, including when a terminal attempt still has survivors. A reserved-but-unstarted attempt can only be released by the supervisor's existing definitive launch recovery. Make `cargo_pool.rs` admission/reap and `cargo_pool_trim.rs::hygiene_slot_leased` share that crash rule for tagged review leases. Refuse reuse or trimming when the matching row is unreadable or still owns live processes. Dry-run predicts the chosen mount and slot without holding a lease. If all slots are busy or the cap cannot be met safely, wait or refuse through existing admission semantics. Disk hygiene owns trimming. Reuse its mount IDs, lease rechecks, cap accounting and bounded scans. It must never unlink a leased target or cross a mount boundary. Treat trim completion and watchdog delivery as independently retryable.

## Call paths

- E1. Set `CARGO_TARGET_DIR` from the verified review pool lease before launching repository-backed review processes in `runs.rs::start_prepared`. Ensure the normal and mount-managed adapter paths agree on the same canonical slot. Consume it through `launch.rs::admit_review_build` and `review_cargo.rs::finishing`. Release the lease in group cleanup before idle cleanup. Record chosen pool, target, lease outcome and cap refusal.
- E2. Exercise the manifest-managed hygiene unit with that same resolved cache pool and the retired directory as a legacy discovery candidate. Prove the actual review cache pool is among the installed hygiene unit’s measured roots. Drive the existing flow-watchdog outbox from those watermark samples. Verify an 85 percent crossing, a later measured report with five ranked same-filesystem consumers, and recovery on the configured role route. FILESYSTEM-DISK-ALERTS owns device-sample validation and alert transitions. This item wires the review-pool inventory into that existing path.
- E3. Trace the 153 historical protections using the retained run/sweep data if available. Group by distinct canonical worktree, positive owner proof, stale process, finished attempt, remote receipt and unknown source. If historical records are absent, say so and report the same classification on a current authorized dry run. `sweep_facts.rs` already asks `Guards::live_run_owns` separately from pins and process protection. Coordinate overlap in reaper tests with WORKTREE-REAPER. Tighten the upstream guard's active-run proof in `sweep_runs.rs` and carry `stale_active_run` through `sweep_facts.rs` into dry-run output. Read and apply paths use the same fresh guard.

## Reuse

Use the existing Cargo pool and trim code, disk hygiene discovery and watermark journal, and the existing run-terminal classification. Continue to honor protection for dirty, unpublished, pinned and process-owned checkouts.

## Tests

- `review_cargo_launch_uses_the_capped_host_pool_without_temp_fallback` drives native review launch twice, with a configured legacy temp target and an occupied managed pool. Assert the actual launch environment, stable pool, cap/refusal behavior and no newly created temp target.
- `review_cache_hygiene_caps_legacy_and_reports_top_consumers` extends the hygiene fixture with leased and idle slots plus six ranked consumers. Drive cleanup and watchdog delivery. Assert the lease survives and eligible legacy bytes are trimmed. Drive review_cargo_watchdog_reports_ranked_root_consumers through flow-watchdog and assert the notification gives the five largest same-device entries after crossing 85 percent.
- `review_cargo_sweep_rejects_stale_run_evidence_and_keeps_live_owners` drives the sweep fixture with a finished run, 14:59 and 15:00 stale candidates, reused PID, inaccessible process evidence, true survivor, remote origin copy and a dirty worktree. In the launch test exercise refused start, cancel, survivor reap and daemon crash with a still-live group. Assert the slot remains unavailable to both admission and trim until group settlement. Assert the reported reason for each and that apply eligibility matches fresh liveness.

## Non-goals

Retuning the writer pool, removing independent sweep protections and deleting live review caches are outside the item.

## Acceptance

Run from the checkout root.

```sh
cargo test --manifest-path rust/Cargo.toml --locked -p pg-spawnd --bin pg-spawnd review_cargo && cargo test --manifest-path rust/Cargo.toml --locked -p pg-worker-core --bin pg-disk-hygiene review_cache && cargo test --manifest-path rust/Cargo.toml --locked -p pg-worker-core --test flow_watchdog_hosts review_cargo && cargo test --manifest-path rust/Cargo.toml --locked -p pg-worker-core --test reaper review_cargo
```
