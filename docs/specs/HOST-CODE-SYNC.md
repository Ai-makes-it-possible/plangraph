# Finish unattended host code rollout

plan_source — Supplied HOST-CODE-SYNC item contract for sb10-1102, ordered on 21 December 2026. D-7249, D-7277, D-7280, D-7283, D-7285 and D-7286.

base commit — `38e38aaee`

card SHA-256 — `83ff3536fb77fb089e788d775a6d2cab63b4bcd0d443af5b5396607589bdefde`

tree SHA-256 — `dc3a46c6ec98493b1df2d6ac4a89a85ec757ce845a7ee6c489c5c80d0762066a`

evidence_after_deploy — After HOST-UNITS-ON-CURRENT, record leader and follower receipts for one release, host onboarding readback, then a one-canary broken-release drill with restore, inbox finding and one revert request after the required second failure.

## Objective

Advance each host to the same eligible main release with verifiable bootstrap, activation and recovery.

## Decision sources

`rust/plangraph-cli/src/host_sync_release/rollout_preflight.rs::Cycle::run` already fetches, checks the exact candidate, enforces the canary and refuses a tracked-dirty checkout. `rust/plangraph-cli/src/host_sync_release/rollout_cli.rs::clear_bad`, `rust/plangraph-cli/src/host_sync_release/rollout_health.rs::retry` and the read-only release preview already cover the early incidents. The binary health probe now uses `health probe`, and the spawn gate uses a research-route probe that avoids Cargo admission. Preserve first-cycle rollback semantics and two-cycle confirmation. Host-sync's current `release_gate` uses all exact-head check-runs, including manual dispatches. Filter release evidence by authoritative exact-head Actions event, run and attempt while preserving protected app and context requirements. Keep the PR readiness gate on its current policy. [rust/plangraph-cli/src/oversight/checks/ready_gate.rs::release_gate, rust/plangraph-cli/src/oversight/checks/ready_gate.rs::gates]

The clean-checkout requirement is an activation invariant. Initial tracked-clean behind-main and fast-forwardable checkouts are necessary inputs to an automatic advance. Use `rust/plangraph-cli/src/host_sync_release/rollout_artifacts.rs::BuildHost::release` for a pinned builder receipt and stage local builds from a pinned candidate tree and validate HEAD, candidate and restore journal at the activation boundary. `rust/plangraph-cli/src/host_sync_release/refresh_main.rs` already takes the same host rollout lock for main refresh. Retain both protections.

## State and ownership

Host rollout retains exclusive ownership of activation and one durable restore journal. A crash before candidate handoff or receipt publication recovers through the journal. For a moved checkout, retire that journal only after proving all recorded files, unit state, and executable readback already match the pre-rollout set, and after checking the new checkout is clean and on the fetched main. Any ambiguity stays a named recovery refusal. Only candidate-attributable failures enter bad marking or revert confirmation. A configured interpreter missing before activation is a host-environment refusal without a bad marker. Use private config files and verify generated settings before enabling the timer. Preserve owner holds. The rollout preflight distinguishes a schema change, unchanged Keeper code, and an authorized same-schema Keeper code change. A schema change keeps the existing held marker and cannot enter Keeper restart or restoration. Unchanged Keeper code bypasses the restart. A same-schema change that needs deployment requires an authorized landed revision and an enabled host Keeper deployment config. Missing authority, an unverified Keeper deployment config or a busy merge-close pass yields a named WAIT before activation. Publish the healthy release receipt only after the authorized restart, startup verification and read-only whoami succeed. [rust/plangraph-cli/src/host_sync_release/rollout.rs::Cycle::recover, rust/plangraph-cli/src/host_sync_release/rollout_restore.rs::Snapshot::restore_release, rust/plangraph-cli/src/keeper_deploy.rs::run_landed]

## Call paths

- E1. Installed timer, preview and release gate. Resolve one site interpreter via `rust/worker-core/src/host_profile.rs::HostProfile::python_bin` and check it before mutable steps. Invoke the spawner probe with the candidate's source root in its module path, preserving configured argv and other module paths. A missing qualifying push or merge-group result defers. A qualifying red result refuses before mutation.
- E2. Activation, recovery and Keeper handoff. Carry the same pin and restore ownership into candidate activation. Candidate code must execute its own activation and health steps in that cycle. Preserve the single transaction and return the candidate's structured result to its owner. Apply Q1 before wiring candidate activation. The new rollout Keeper module owns the authority and unchanged-code checks, obtains the same-schema deployment reservation before activation, and hands the exact revision to the existing Keeper deploy transaction. Apply Q3 to site enablement only. An absent grant always defers.
- E3. Host onboarding and bootstrap. Expose the approved onboarding command through `rust/plangraph-cli/src/host_sync_release/rollout_cli.rs`, deriving host ID and transport from the registry and using `rust/plangraph-cli/src/host_sync_env.rs::create` for private files. Use an existing private file for the scoped Keeper reader identity. Verify config, environment, unit enablement, read-only whoami and canary deferral before declaring onboarding complete.

## Reuse

Use the existing release-install primitives, protected check discovery, exact revision marker path and manifest generation. `rust/plangraph-cli/src/keeper_restart.rs::run` already delegates its same-schema branch to `rust/plangraph-cli/src/keeper_deploy.rs::run`. Keep the migration branch outside this change. Extend the actual deployment owner in `rust/plangraph-cli/src/keeper_deploy.rs` to reserve the pass interlock and accept the pinned revision on its existing deployment entry. Preserve its current schema and idle checks, saved drop-in, rollback, smoke and new-invocation verification.

Reuse the applying-pass lock acquired by `rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon.rs::lock_pass`, and the legacy timer state lock used by `rust/plangraph-cli/src/merge_close_unit.rs::run_unit`. Centralize those lock derivations in `rust/plangraph-cli/src/merge_close_unit.rs`. Resolve the current daemon cursor state and the deployed continuation state from the configured local service inputs. Unknown paths or unverifiable ownership defer. Acquire the legacy pass lock and then the native pass lock with bounded, nonblocking acquisition. If either is busy, release any earlier lock and wait for a later cycle. Keep both across the Keeper deployment, its rollback or successful startup readback. Maintain one lock per applying door. Route any direct legacy applying pass through the legacy guard without taking it twice from the scheduled path. Read-only previews and the existing manual close smoke do not take the automatic-pass guard. Keep the legacy and native lock paths compatible with the installed release throughout cutover. The active HOST-SYNC-TIMER-CANARY-FIRST inbox follow-up owns shared rollout edits first. Rebase this slice on that result. HOST-SYNC-DISK-CHECK-FREES-TARGETS owns pre-refusal reclamation and HAND-WRITER-CLONE-REAPER owns hand-writer pruning. Units and companion timer recovery are owned by HOST-UNITS-ON-CURRENT.

## Tests

- X1 · E1 · B1 · new · `rust/plangraph-cli/tests/host_sync_rollout/release_contract.rs` · `timer_uses_only_eligible_release_ci_and_refuses_missing_interpreter`. Use dispatch-red and push-green for the same revision, then red, pending, missing, wrong-app, and rerun-attempt cases. Cover missing interpreter before mutation and prove the candidate source path reaches the probe.
- X2 · E2 · B2 · new · `rust/plangraph-cli/tests/host_sync_rollout/release_contract.rs` · `timer_executes_candidate_activation_at_pinned_clean_main`. Drive the installed timer with differing current and candidate activation fixtures on controller, worker and WSL guest. Assert pinned source under checkout motion, candidate behavior in the same cycle, and a named refusal for dirty or divergent state.
- X3 · E2 · B3 · new · `rust/plangraph-cli/tests/host_sync_rollout/recovery.rs` · `retires_only_verified_restored_journal_after_checkout_move`. Interrupt a release before receipt, then move checkout. An already-restored file and unit set permits progress. Changed bytes, unit state or mismatched readback retain the journal.
- X4 · E3 · B4 · new · `rust/plangraph-cli/tests/host_sync_rollout/first_cycle.rs` · `onboarding_bootstraps_own_units_and_verifies_registry_settings`. Start without prior config or units. Verify private files, named readback failures, idempotent repeat and follower wait.
- X5 · E2 · B5 · new · `rust/plangraph-cli/tests/host_sync_rollout/release_contract.rs` · `keeper_restart_waits_for_merge_close_and_preserves_schema_hold`. Drive a changed same-schema Keeper release with each real pass lock held in turn, no grant, and an approved unlocked path. Busy and unauthorized cases leave the old revision and receipts intact and publish a wait without fencing the candidate. The approved case verifies exclusive ownership during restart, new invocation and whoami. Repeat for unchanged Keeper code, a schema-change hold, and a failed post-restart verification with rollback.

## Non-goals

Existing canary order, disk capacity floors and the protected schema-migration and landing authorities continue to apply. Legacy failure cases covered by the current tests stay in the rollout suite.

## Acceptance

Require B1 through B5 plus the landed timer tests for no eligible CI, rollback after health failure, failure deduplication, schema hold and canary deferral. Resolve Q1 to Q4 before implementation dispatch.

For implementation, record the deploy step in `changelog.d/host-code-sync-followup.md`. The existing docs-map rules already cover the new paths. Run the card check command on the designated work host.

## Open questions

- Q1. How does a candidate take over activation? Options are an internal candidate subprocess protocol under the parent transaction or a separately authorized bootstrap command. Default is the internal handoff with no second rollout transaction.
- Q2. Who bootstraps the rollout's own units? Options are an explicit manifest class activated by onboarding or a standalone install command. Default is the manifest class with verified onboarding and a pre-provisioned reader credential.
- Q3. Which existing site grant will authorize unattended same-schema deployment? Options are the existing protected Keeper deploy authorization when it explicitly covers this timer or a separate owner approval to enable it. Default is WAIT until the owner confirms a matching grant. Both outcomes are part of B5. The schema hold remains invariant.
- Q4. When exact main CI push and merge-group evidence disagree, use the latest eligible attempt of the main push or require both eligible events to pass? Default is the main push when present, with exact-head merge-group as fallback when the push has no qualifying run.
