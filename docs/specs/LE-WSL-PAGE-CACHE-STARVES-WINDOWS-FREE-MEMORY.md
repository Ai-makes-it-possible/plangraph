# LE-WSL-PAGE-CACHE-STARVES-WINDOWS-FREE-MEMORY

plan_source: Supplied keeper digest, D-6480, D-6495, D-6612, D-6649, D-7032 and D-7034, and the implementation at the pinned base.
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: e0351b9923645e9ef15ff06d85d7376dc4fcb1571ac3f7c131a07e31daaefed5
tree SHA-256: 0bc5840b8fba948cc7b31322f54533f87c72980440acf5751609848c25f874c2
evidence_after_deploy: On one approved Windows-memory host, record the deployed release, active three-minute system timer and before/after Windows free-memory journal fields, then verify placement can admit above its existing floor before retiring the stopgap.

## Objective

Activate the existing WSL system cache guard from the normal host-code-sync release path for Windows-memory placement hosts.

## Decision sources

The guest had abundant available RAM while Windows fell below the placement floor. D-6495 selects form (a) and keeps the manual guard until the managed timer is witnessed. The root service, three-minute timer and Windows interop implementation already exist (`deploy/systemd/pg-wsl-cache-guard.service:3`, `deploy/systemd/pg-wsl-cache-guard.timer:5`, `rust/pg-spawnd/src/host_tools.rs::wsl_guard`). Use the exact local placement row and `memory_source=windows`. Use its positive `cache_guard_min_free_mb` or 20480. The manifest labels the unit WSL and system-scoped (`deploy/manifest.toml:325`). The release must use the same policy copy used for placement. The release host identity selects the row.

## State and ownership

Host sync owns the root installation and timer. The existing installer checks the root binary, creates the environment only when absent, and installs unit files atomically per file (`rust/plangraph-cli/src/host_sync_wsl.rs::{install,check_root_binary}`). For the managed guard, replace its exact generated environment assignment atomically when the selected floor changes. Refuse a symlink or invalid managed file. Leave the generic create-once helper in place for other environment files. After the release's verified binary is available, reload systemd and enable/start the timer. Configuration, install and activation errors leave the guard step pending and the stopgap available. Replays reconcile the files and active timer before acknowledging completion. Hosts with a valid non-Windows row report a skip with zero privileged operations. Missing or ambiguous selected rows refuse. Preview reports intended work and dry run has zero writes. Use the existing rollout serialization. Installer, reload and activation must run on the target host.

## Call paths

Wire the managed release apply path through the existing guard installer and target system service runner. Feed its selected policy path and host identity, then surface activation failure through the existing rollout result before success settles. Keep the explicit installer CLI path and its staging-only behavior (`rust/plangraph-cli/src/host_sync.rs:122`, `docs/operations/worker-disks.md:119`). The service uses the verified root binary. It exits successfully with a named skip on interop failure. A low reading runs sync then writes only the page-cache reclaim value. A failed second Windows read remains visible in the completed reclaim log (`rust/pg-spawnd/src/host_tools.rs::reclaim`).

## Reuse

Use `host_sync_wsl::floor`, the existing root binary check and unit definitions, and the existing host-sync rollout preview, target command runner and receipt. Keep the service's existing virtualization check.

## Tests

Add `wsl_guard_rollout_applies_only_to_windows_policy` through the rollout fixture with Windows default and custom floors, Linux skip, missing/duplicate/invalid selected rows and an unprivileged dry run. Assert the exact install/reload/enable ordering, default or configured value, and a later policy change replacing the old floor. Add `wsl_guard_failed_activation_reconciles_on_retry` with a failed activation followed by a successful same-release replay. Assert the first run cannot claim guard completion and both runs use the same target. Keep the existing installer skip regression.

## Non-goals

Forms (b) and (c), changes to placement admission or WSL reclaim policy, and live effects during implementation review.

## Acceptance

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test host_sync_rollout wsl_guard && cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test host_sync wsl_guard_install_skips_non_windows_placement
```
