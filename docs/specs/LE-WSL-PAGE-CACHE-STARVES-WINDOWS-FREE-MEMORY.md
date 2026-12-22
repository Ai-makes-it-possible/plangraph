# Automatically reclaim WSL cache and defer starts under the Windows RAM floor

plan_source: Supplied keeper digest and 2026-12-21 incident under D-7362/D-7363, with D-6480, D-6495, D-6612, D-6649, D-7028, D-7032 and D-7034.
base commit: 1121cd96ab8169b5f2060d398bba54f26ec64fad
card SHA-256: 07845639700d7d8e6d6ba523590674af38ae014f09ce862fda7182042179b053
tree SHA-256: 86c3cc0e3832b89e765a4c27c3a603a769a54326bce8aac39e8564a92ba52ed3
evidence_after_deploy: On an owner-approved Windows-memory host, capture release and timer readback, automatic reclaim telemetry and writer/test wait and recovery receipts during a sustained WSL test workload.

## Objective

Prevent WSL guest page cache from starving Windows physical memory during managed test runs and writer starts.

## Decision sources

The 2026-11-27 incidents distinguish Windows physical free RAM from commit. A page-cache drop lifted available physical memory from 25.7 to 35.3 GiB while committed memory held at about 284.7 GiB. The operator's 64 GB cap and restart under D-7028 reduced commit to 175.5 GiB. On 2026-12-12 the workstation reached 0.8 GB free despite the 64 GB cap and gradual reclaim. The 2026-12-21 incident reports 4.6 GB free on 2026-12-18, with an invalid full test run (530 failures and 115 errors). Dropping cache recovered Windows free RAM to 55 GB without restarting WSL. That evidence supports form (a), the existing floor-triggered system watchdog. The measured cap plus gradual reclaim failed to sustain the physical floor. Keep commit headroom as separate telemetry when available and never score a physical reclaim by a commit drop.

The recorded configuration for the settings-first option is exactly:

```ini
[wsl2]
memory=64GB

[experimental]
autoMemoryReclaim=gradual
```

**Operator only.** Changing those lines in the Windows user's `.wslconfig`, and restarting with `wsl --shutdown` if needed, require the owner's express instruction on the shared workstation. Preserve the other keys. If the owner authorizes a restart, preserve the persistent Windows keep-alive, wait for the WSL user bus and services, restore transient units via the existing host procedure and record readback of the cap, keep-alive and service health. The default watchdog rollout applies no Windows configuration change.

## State and ownership

Host sync owns the root install, generated floor setting and three-minute system timer. Read the exact target row with `memory_source=windows` using `rust/plangraph-cli/src/host_sync_wsl.rs::floor`. Its positive `cache_guard_min_free_mb` overrides the existing 20,480 MiB default. Use the configured Windows admission floor from the writer-cap PR, initially 12,288 MiB per the incident, with the reclaim trigger higher than that floor. The two thresholds govern different actions. Missing or ambiguous selected rows fail the guard step. Valid non-Windows rows skip before privileged operations.

Install the checked release binary and units on the target, atomically reconcile the one generated assignment on changes, then reload systemd and enable/start the timer. `rust/plangraph-cli/src/host_sync_wsl.rs::install` currently writes the config only when absent. Keep that general helper for other uses. The managed step refuses symlinks or invalid files, records failures before claiming success and is idempotent on replay. Dry run has zero writes. Keep the legacy stopgap until the new guard is active and its release, reclaim and admission evidence is verified. Driver retires the stopgap.

## Call paths

- Wire `rust/plangraph-cli/src/host_sync_release/rollout.rs::activate` to the existing guard installer and the target service runner before release settlement. Keep the existing staging CLI `host-sync --install-wsl-guard`. Reuse `deploy/systemd/pg-wsl-cache-guard.service` and `pg-wsl-cache-guard.timer`, already declared in `deploy/manifest.toml`. The system timer supplies the required privilege automatically.
- `rust/pg-spawnd/src/host_tools.rs::wsl_guard` samples live Windows free physical memory using the low-level Windows probe shared with the admission reader. Below the reclaim floor, `::reclaim` syncs then drops page cache, and resamples immediately. On interop failure it logs a named skip and changes no cache. Log every attempt/result in the service journal with host, timestamp, threshold and before/after values or missing reason, including the outcome when the post-reclaim measurement fails.
- Writer starts, including retries, use item 1's live target admission and wait telemetry. Wire managed long-test launches through that same pre-exec call on the actual runner from `rust/plangraph-cli/src/affected_test_run.rs::execute` and `rust/plangraph-cli/src/site/host_run.rs::run`. Use explicit managed test/build intent even for a legacy test workload. Do this immediately before starting a child, including remote execution. Under the Windows floor, or while its required reading is unavailable, book a typed wait and recheck with the existing retry bounds. No parent-side cached success permits the target to start. Record every wait with the owner/run or invocation ID and sample details, and link the eventual start or timeout to the wait. The test wrapper consumes the shared Rust decision and wait recording from item 1, including the typed Windows RAM refusal. The legacy capacity tuple carries no preflight evidence. It contains no memory reader or second set of floors.

## Reuse

Reuse the existing guard, timer, verified binary, release lock and target rollout receipts. Reuse the writer-cap PR's only admission reader, WSL memory probe and wait contract. Its preflight fixture owns writer-start evidence. Preserve the installation prerequisite in the existing HOST-CODE-SYNC rollout. Fleet candidate readiness from the placement spec does not replace the target preflight.

## Tests

- `wsl_guard_rollout_applies_only_to_windows_policy` verifies the default and custom floor, threshold change, dry run, non-Windows skip, malformed configuration and target-side install/reload/enable ordering.
- `wsl_guard_failed_activation_reconciles_on_retry` verifies incomplete receipt on failure and safe replay on the same target.
- `wsl_guard_reclaims_below_floor_and_records_each_outcome` exercises the binary's private `rust/pg-spawnd/src/host_tools.rs::reclaim` through its injected memory and cache-drop closures. Test below/equal-floor behavior, interop failure, failed reclaim and unavailable post-sample. Assert exactly one cache drop for an eligible tick. Run the existing read-only CLI integration check separately for argument validation.
- `affected_test_run_waits_for_windows_headroom_before_child` and `host_run_long_test_waits_on_execution_host` drive managed test launch with high guest RAM but low Windows RAM, then recovery. Assert no child during the wait and one child after recovery, with telemetry for each wait. Include stale telemetry, bounded expiry and both language workload fixtures through the same entry point.

| Test file | File change | Test IDs and status |
| --- | --- | --- |
| `rust/plangraph-cli/tests/host_sync_rollout/wsl_guard.rs` | new | new `wsl_guard_rollout_applies_only_to_windows_policy`, `wsl_guard_failed_activation_reconciles_on_retry` |
| `rust/pg-spawnd/src/host_tools.rs` | changed | new `wsl_guard_reclaims_below_floor_and_records_each_outcome` |
| `rust/plangraph-cli/tests/affected_test_run.rs` | changed | new `affected_test_run_waits_for_windows_headroom_before_child` |
| `rust/plangraph-cli/tests/site_host_run.rs` | changed | new `host_run_long_test_waits_on_execution_host` |

## Non-goals

Keep reclaim to form (a), preserve Windows commit remediation as an operator decision and limit launch wrapping to managed paths. The implementation and host-sync rollout never alter the shared workstation's `.wslconfig` or restart WSL.

## Acceptance

Run the card's checks after the shared admission contract is available. On the approved host, observe a 30-minute representative managed Rust and Python test load. Prove automatic reclaim without a root hand step, Windows free physical memory at or above the 12 GiB admission floor during the sustained phase, and successful admission above that floor. Capture one controlled below-floor writer and long-test wait and their later admissions with timestamps and reclaim evidence. Verify rollout readback, retire the manual stopgap and record CI and review acceptance. Python workloads here are existing test commands.

Document the rollout in `deploy/systemd/README.md`, which already covers the new fixture through the rollout test glob. Document the managed test waits in `docs/TESTING.md` and the site-side invocation in `docs/site-config.md`.

## Open questions

- **Can settings alone sustain the floor?** Deploy the watchdog backed by the 12 December and 18 December evidence, or run an owner-approved settings-only trial before selecting it? Default: watchdog. For a settings-only choice, show sustained Windows physical headroom at the same workload and persistent telemetry for every reclaim. A settings trial with a restart needs its own operator approval.
