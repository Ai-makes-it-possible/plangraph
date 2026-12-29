# UNIT-INSTALL-KEEPS-SITE-LINES

- plan_source. SHA-256 e20894e53cfb3a38f77678be2967f09e518fef8cbcc0b95254a356f28da4a14a of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. 94101b23f50bff3ca84fde5ec92dc9225ff2e66c016c38098f4567ec45f0f812
- tree SHA-256. 5939eb4138261a0a3abd85dd9d4168f1a948a33ce0ff9a134667866b384365a3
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

For release-managed units, read the old manifest and source blob at `ReleaseReceipt::activated_head()` through the existing `committed_blob` reader. Require the old receipt to say that exact destination was installed and the old manifest or explicit-copy rule to resolve it to one source. Use `build_head` only through the existing activated-head fallback for a legacy receipt. Refuse an unreadable source or a generated/ambiguous prior template. Replace byte-identical units normally. With a verified prior template, diff only approved settings. Translate unambiguous `[Service]` Environment, EnvironmentFile, ExecStart, WorkingDirectory and supported limit edits to one managed drop-in beside existing operator drop-ins. Retain correct reset semantics for accumulated directives and ExecStart replacement. An unverifiable baseline, ambiguous diff, nonregular destination, or conflicting drop-in leaves the unit untouched and reports directive names and sections only. Never print environment values, raw changed lines or interpreter arguments.

## State and ownership

Plan the base unit and generated drop-in together before any mutation. Extend the existing rollback snapshot to cover both files, receipt and previous active/timer state. After reload, use the normal readiness probe and run an eligible previously healthy oneshot once. Failure restores prior unit and generated drop-in, reloads and restores activation and records a refusal. Preserve operator drop-ins and make retries idempotent.

## Call paths

- E1. Use `rust/plangraph-cli/src/host_sync_release/unit_plan.rs::prepare_with_settings`, `units.rs::install` and `rollout_restore.rs::Snapshot::capture_unit_files` for releases. Route `setup_oversight.rs::configure_units` and other setup-managed units installed by `setup.rs::apply` through the same comparison. Setup owns a private per-destination baseline under the existing plangraph state directory, storing the last installed unmodified template bytes plus component and source identity, with owner-only permissions. Record it atomically with a successful install and roll it back with the unit. For a legacy setup with no baseline, adopt the existing unit if its bytes match the current embedded template exactly, or use a verified release baseline for that same destination if one exists. A differing unit with neither baseline stays untouched. In check mode report the same disposition without writing baselines. Use `rollout_unit_retry.rs::rerun` for the bounded oneshot check.

## Reuse

Reuse `host_sync_profile.rs::operator_keys` for site override conventions, `unit_files.rs::write_unit` for atomic write and the existing rollback journal. The prior attempt's object is absent at the pinned base clone. Treat accessible prior hunks as reference only after comparing them to these constraints.

## Tests

- X1. E1, changed. cargo target plangraph-cli::host_sync_rollout::unit_install_retains_environment_file_and_interpreter. Asserts B1's added Environment and EnvironmentFile, interpreter override, unchanged install and ambiguous/unreadable baseline refusal without leaking values.
- X2. E1, changed. cargo target plangraph-cli::host_sync_rollout::previously_healthy_oneshot_failure_restores_unit_and_drop_in. Asserts B1's actual unit install path, reload and post-install probe failing, then old files and prior activation restored.
- X3. E1, changed. cargo target plangraph-cli::setup_contract::setup_uses_its_saved_baseline_and_refuses_unknown_overwrites. Asserts B1's clean first setup and identical legacy adoption, then a later setup upgrade preserving site directives against the saved baseline. A legacy differing file with no baseline is refused without printing source contents.

## Non-goals

The oversight unit's own configuration and monitoring belong to their separate items.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Preserve site-specific unit settings during installation or refuse with the affected directive names. | X1 X2 X3 |

Run the card check command and collect the evidence after deploy on the landed revision. Require green CI and review outside every writer family.

## Open questions

None.
