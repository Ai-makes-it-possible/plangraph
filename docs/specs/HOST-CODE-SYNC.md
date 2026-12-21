# Finish unattended host code rollout

plan_source — Supplied HOST-CODE-SYNC item contract for sb10-1102, ordered on 21 December 2026. D-7249, D-7277, D-7280, D-7283, D-7285 and D-7286.

base commit — `38e38aaee`

card SHA-256 — `80a3568f3a629292496e792abb1ee3e00e475fa3d4e450c30e71eddab5f04487`

tree SHA-256 — `2374f7639f6c28340e125710bbc0f1f7d7ae4124cc1b97f944d52afc755b2be8`

evidence_after_deploy — After HOST-UNITS-ON-CURRENT, record leader and follower receipts for one release, host onboarding readback, then a one-canary broken-release drill with restore, inbox finding and one revert request after the required second failure.

## Objective

Advance each host to the same eligible main release with verifiable bootstrap, activation and recovery.

## Decision sources

`rust/plangraph-cli/src/host_sync_release/rollout_preflight.rs::Cycle::run` already fetches, checks the exact candidate, enforces the canary and refuses a tracked-dirty checkout. `rust/plangraph-cli/src/host_sync_release/rollout_cli.rs::clear_bad`, `rust/plangraph-cli/src/host_sync_release/rollout_health.rs::retry` and the read-only release preview already cover the early incidents. The binary health probe now uses `health probe`, and the spawn gate uses a research-route probe that avoids Cargo admission. Preserve first-cycle rollback semantics and two-cycle confirmation. Host-sync's current `release_gate` uses all exact-head check-runs, including manual dispatches. Filter release evidence by authoritative exact-head Actions event, run and attempt while preserving protected app and context requirements. Keep the PR readiness gate on its current policy. [rust/plangraph-cli/src/oversight/checks/ready_gate.rs::release_gate, rust/plangraph-cli/src/oversight/checks/ready_gate.rs::gates]

The clean-checkout requirement is an activation invariant. Initial tracked-clean behind-main and fast-forwardable checkouts are necessary inputs to an automatic advance. Use `rust/plangraph-cli/src/host_sync_release/rollout_artifacts.rs::BuildHost::release` for a pinned builder receipt and stage local builds from a pinned candidate tree and validate HEAD, candidate and restore journal at the activation boundary. `rust/plangraph-cli/src/host_sync_release/refresh_main.rs` already takes the same host rollout lock for main refresh. Retain both protections.

## State and ownership

Host rollout retains exclusive ownership of activation and one durable restore journal. A crash before candidate handoff or receipt publication recovers through the journal. For a moved checkout, retire that journal only after proving all recorded files, unit state, and executable readback already match the pre-rollout set, and after checking the new checkout is clean and on the fetched main. Any ambiguity stays a named recovery refusal. Only candidate-attributable failures enter bad marking or revert confirmation. A configured interpreter missing before activation is a host-environment refusal without a bad marker. Use private config files and verify generated settings before enabling the timer. Preserve owner holds and scope any Keeper restart to an authorized same-schema release after its merge-close interlock. [rust/plangraph-cli/src/host_sync_release/rollout.rs::Cycle::recover, rust/plangraph-cli/src/host_sync_release/rollout_restore.rs::Snapshot::restore_release, rust/plangraph-cli/src/keeper_restart.rs]

## Call paths

- E1. Installed timer, preview and release gate. Resolve one site interpreter via `rust/worker-core/src/host_profile.rs::HostProfile::python_bin` and check it before mutable steps. Invoke the spawner probe with the candidate's source root in its module path, preserving configured argv and other module paths. A missing qualifying push or merge-group result defers. A qualifying red result refuses before mutation.
- E2. Activation, recovery and Keeper handoff. Carry the same pin and restore ownership into candidate activation. Candidate code must execute its own activation and health steps in that cycle. Preserve the single transaction and return the candidate's structured result to its owner. Apply Q1 and Q3 before wiring a mutating door.
- E3. Host onboarding and bootstrap. Expose the approved onboarding command through `rust/plangraph-cli/src/host_sync_release/rollout_cli.rs`, deriving host ID and transport from the registry and using `rust/plangraph-cli/src/host_sync_env.rs::create` for private files. Use an existing private file for the scoped Keeper reader identity. Verify config, environment, unit enablement, read-only whoami and canary deferral before declaring onboarding complete.

## Reuse

Use the existing release-install primitives, protected check discovery, exact revision marker path, Keeper deploy command and manifest generation. The active HOST-SYNC-TIMER-CANARY-FIRST inbox follow-up owns shared rollout edits first. Rebase this slice on that result. HOST-SYNC-DISK-CHECK-FREES-TARGETS owns pre-refusal reclamation and HAND-WRITER-CLONE-REAPER owns hand-writer pruning. Units and companion timer recovery are owned by HOST-UNITS-ON-CURRENT.

## Tests

- X1 · E1 · B1 · new · `rust/plangraph-cli/tests/host_sync_rollout/release_contract.rs` · `timer_uses_only_eligible_release_ci_and_refuses_missing_interpreter`. Use dispatch-red and push-green for the same revision, then red, pending, missing, wrong-app, and rerun-attempt cases. Cover missing interpreter before mutation and prove the candidate source path reaches the probe.
- X2 · E2 · B2 · new · `rust/plangraph-cli/tests/host_sync_rollout/release_contract.rs` · `timer_executes_candidate_activation_at_pinned_clean_main`. Drive the installed timer with differing current and candidate activation fixtures on controller, worker and WSL guest. Assert pinned source under checkout motion, candidate behavior in the same cycle, and a named refusal for dirty or divergent state.
- X3 · E2 · B3 · new · `rust/plangraph-cli/tests/host_sync_rollout/recovery.rs` · `retires_only_verified_restored_journal_after_checkout_move`. Interrupt a release before receipt, then move checkout. An already-restored file and unit set permits progress. Changed bytes, unit state or mismatched readback retain the journal.
- X4 · E3 · B4 · new · `rust/plangraph-cli/tests/host_sync_rollout/first_cycle.rs` · `onboarding_bootstraps_own_units_and_verifies_registry_settings`. Start without prior config or units. Verify private files, named readback failures, idempotent repeat and follower wait.
- X5 · E2 · B5 · new · `rust/plangraph-cli/tests/host_sync_rollout/release_contract.rs` · `keeper_restart_waits_for_merge_close_and_preserves_schema_hold`. Cover changed same-schema Keeper code, a busy close pass, unchanged code and a schema-change hold. Verify approved restart, new whoami and refusal paths with one receipt or wait per cycle.

## Non-goals

Existing canary order, disk capacity floors and the protected schema-migration and landing authorities continue to apply. Legacy failure cases covered by the current tests stay in the rollout suite.

## Acceptance

Require B1 through B5 plus the landed timer tests for no eligible CI, rollback after health failure, failure deduplication, schema hold and canary deferral. Resolve Q1 to Q4 before implementation dispatch.

For implementation, record the deploy step in `changelog.d/host-code-sync-followup.md`. The card's `docs-map.d/<fragment>.map` stands for the source-named rule fragment(s) generated according to `CONTRIBUTING.md:517`. Run the card check command on the designated work host.

## Open questions

- Q1. How does a candidate take over activation? Options are an internal candidate subprocess protocol under the parent transaction or a separately authorized bootstrap command. Default is the internal handoff with no second rollout transaction.
- Q2. Who bootstraps the rollout's own units? Options are an explicit manifest class activated by onboarding or a standalone install command. Default is the manifest class with verified onboarding and a pre-provisioned reader credential.
- Q3. May an unattended same-schema Keeper restart use existing deployment authority, or does it need a distinct owner grant? Default is to require the existing authorized Keeper deployment path and wait when unavailable. The schema hold remains invariant.
- Q4. When exact main CI push and merge-group evidence disagree, use the latest eligible attempt of the main push or require both eligible events to pass? Default is the main push when present, with exact-head merge-group as fallback when the push has no qualifying run.
