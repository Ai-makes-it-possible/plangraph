# OVERSIGHT-CHECK-RUNS-FROM-MAIN-AND-ALARMS-THE-ATTENDED-SESSION

plan_source: supplied keeper digest for plangraph:OVERSIGHT-CHECK-RUNS-FROM-MAIN-AND-ALARMS-THE-ATTENDED-SESSION
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: e988f018cfdea9da83268c120864ea03e1bd4b820f0baa690e1bf0555926484d
tree SHA-256: 491617f203ebcb2c24b153e511bffe17c9c93be0bf10ebe5d03271139a22e9c8
evidence_after_deploy: Attach enabled/active timer and last-run journal, the installed ExecStart and digest, plus both inbox deliveries from an induced test finding.

## Objective

Run the half-hour Keeper digest from the installed Rust release and deliver findings and timer-health failures to the attended session and routing.

## Decision sources

`deploy/systemd/plangraph-oversight-check.service:8` still uses Python and a fixed checkout even though `deploy/manifest.toml:275` registers the unit. The 30-minute timer is already tracked. D-7207 requires porting the active digest writer. The independent Rust replacement for the old idle watcher is `oversight/checks/units/oversight.rs::oversight_health` under `pg-oversight`; the `oversight.unit` check is already routed to both required roles. Use that second watcher and the existing role-scoped deploy-manifest installer, with the host's configured Keeper database and repository registry.

## State and ownership

The installed command owns digest and alarm writes. Keep the sorted digest row schema, ASCII JSON/hash contract, atomic pair and legacy digest files from `cli_oversight.py::write_digest`, and the `--no-alarms` behavior. Use a single Writer transaction for the `projector_alarms` diff. Preserve the existing open row IDs and raise ages, refresh changed details, clear only observations from complete rules and keep failed or skipped rules open. Reuse the oversight inbox lock and dedup lifecycle for delivery keyed by rule, kind and item. Let a retry reconcile the same findings after a partial publish. A failure returns nonzero and the independent watcher still runs. Preserve the existing R8 operator alarm formatting.

## Call paths

The unit starts the installed CLI by its defined executable path with no worktree dependency. Load Keeper storage and repository paths from configuration. Port the R1/R2 stall adapters, R3 critical idle, R4 lane idle, R5 windows, R6 projector, R7 burn and R8 operator checks from the existing `run_checks` and its helpers. Preserve every supported Keeper database backend. Keeper `oversight-check` retains its argument and exit contract through one forwarding call that passes the already parsed configuration and arguments to the native command. Route `oversight-audit` through that same call with its audit flag. Port the audit reader with the existing paired-file fallback, cursor monotonicity and stdout-before-cursor ordering because its fixtures exercise the shared digest writer. Preserve parser names and argument forms. Use the same native inbox for digest and independent service health, then the existing urgent notification path. Apply the keeper unit family through `plangraph land-train deploy-host --op install`, the existing per-host unit installer in `rust/plangraph-cli/src/land/deploy_host.rs::install`. The setup installer at this base has no such component. Reload, enable/start the timer, then verify the first run. Recover a failed activation via the host rollout restore path.

## Reuse

Use `oversight::inbox`, the scheduled runner's notification path, bounded native host-command execution, the Keeper storage connection and SQL dialect conventions, and the deploy manifest's enable-unit rule. Port the parity cases before deleting their old versions. The already-installed unit health watcher scans timer enablement and service failure independently.

## Tests

`keeper_digest_uses_installed_command_from_unrelated_directory` checks the manifest unit and drives the binary with an isolated installed fixture. `keeper_digest_preserves_pair_and_audit_contract` verifies exact bytes and hash. `keeper_digest_keeps_unobserved_alarms_and_routes_new_findings` runs partial coverage, repeated delivery, recovery and `--no-alarms` against both backend fixtures. `keeper_digest_timer_health_reaches_both_roles_while_digest_is_down` drives the independent watcher with disabled timer and failed service states. Carry the active R1-R8 and audit case matrices into Rust, including repeated audit reads and an output failure that leaves the cursor untouched.

## Non-goals

Changing the operational landing and writer checks, Keeper oversight write grants or the audit's router-row rules.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test oversight_keeper_digest`. On the authorized Keeper host, verify the installed timer shows its next half-hour run and starts after reboot. Run it once from the installed release, then demonstrate a controlled disabled/failed unit fixture reaching both inboxes while the digest is down.
