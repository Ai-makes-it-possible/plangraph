# UNIT-INSTALL-KEEPS-SITE-LINES

- plan_source. SHA-256 e20894e53cfb3a38f77678be2967f09e518fef8cbcc0b95254a356f28da4a14a of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. 38e85c8365da7bcf4bf09e413d4b7ba51c026e2db2e96f7f95e25aa446faafb2
- tree SHA-256. bd4c6bc58b0b0848de6075e8d0dfa5f0d7960df4ab35ae54d2d9515879fbf840
- evidence_after_deploy. Run one authorized controller install, record redacted dispositions and confirm the oversight oneshot succeeds and its timer remains active.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Preserve site-specific unit settings during installation or refuse with the affected directive names.

Serves. WISH-PIPELINE-RUNS-BY-ITSELF.

Chain. The installer compares the installed unit with its prior release, validates site overrides and probes the replacement.

Takes in. Unit receipt, candidate file and installed directives.

Gives. A safe activation or redacted refusal and rollback.

Replaces. Blind replacement of locally modified units.

## Decision sources

Source summary. December 21 unit replacement incident. Prior attempt 884698ea4 is a reference to reuse only if available and verified.

Use the last installed unit bytes or digest from its release receipt. Replace byte-identical units normally. With a verified prior template, diff only approved settings. Translate unambiguous `[Service]` Environment, EnvironmentFile, ExecStart, WorkingDirectory and supported limit edits to one managed drop-in beside existing operator drop-ins. Retain correct reset semantics for accumulated directives and ExecStart replacement. An unverifiable baseline, ambiguous diff, nonregular destination, or conflicting drop-in leaves the unit untouched and reports directive names and sections only. Never print environment values, raw changed lines or interpreter arguments.

## State and ownership

Plan the base unit and generated drop-in together before any mutation. Extend the existing rollback snapshot to cover both files, receipt and previous active/timer state. After reload, use the normal readiness probe and run an eligible previously healthy oneshot once. Failure restores prior unit and generated drop-in, reloads and restores activation and records a refusal. Preserve operator drop-ins and make retries idempotent.

## Call paths

- E1. Use `rust/plangraph-cli/src/host_sync_release/unit_plan.rs::prepare_with_settings`, `units.rs::install` and `rollout_restore.rs::Snapshot::capture_unit_files` for releases. Route unit destinations installed by `rust/plangraph-cli/src/setup.rs::apply` through the same guard. Use `rollout_unit_retry.rs::rerun` for the bounded oneshot check.

## Reuse

Reuse `host_sync_profile.rs::operator_keys` for site override conventions, `unit_files.rs::write_unit` for atomic write and the existing rollback journal. The prior attempt's object is absent at the pinned base clone. Treat accessible prior hunks as reference only after comparing them to these constraints.

## Tests

- X1. E1, changed. cargo target plangraph-cli::host_sync_rollout::unit_install_retains_environment_file_and_interpreter. Asserts B1's added Environment and EnvironmentFile, interpreter override, unchanged install and ambiguous/unreadable baseline refusal without leaking values.
- X2. E1, changed. cargo target plangraph-cli::host_sync_rollout::previously_healthy_oneshot_failure_restores_unit_and_drop_in. Asserts B1's actual unit install path, reload and post-install probe failing, then old files and prior activation restored.
- X3. E1, changed. cargo target plangraph-cli::setup_contract::setup_refuses_unverified_managed_unit_overwrite. Asserts B1's same guard on setup with site directives and no source contents shown.

## Non-goals

The oversight unit's own configuration and monitoring belong to their separate items.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Preserve site-specific unit settings during installation or refuse with the affected directive names. | X1 X2 X3 |

Run the card check command and collect the evidence after deploy on the landed revision. Require green CI and review outside every writer family.

## Open questions

None.
