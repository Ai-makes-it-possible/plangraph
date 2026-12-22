# PROJECTOR-RECONCILE-WORKDIR-ON-KEEPER-HOST

- plan_source — Supplied item plangraph:PROJECTOR-RECONCILE-WORKDIR-ON-KEEPER-HOST, attended-impl-1108, pipeline-plan-1109, D-7207.
- base commit — `e7d5c4182`.
- card SHA-256 — fe6e3c90ac2f79062180be404ce3328bca83f0ad9e9b059eb8f6bb498ab4fd56
- tree SHA-256 — b59010872caeade5e9403d34e996b2b738504782dd4eaf500bf80c35ab555f77
- evidence_after_deploy — Record both family-member skip reasons, the timer's disabled and inactive state, and the service's nonfailed state on the controller. Retain the release revision and any pre-cleanup CHDIR journal entry.

## Objective

Have host-sync withhold the nightly projector reconcile family with an explicit working-directory receipt when its checkout is unavailable, including on hosts that already have the timer enabled.

## Decision sources

- The incident and required receipt are in the supplied item. The pinned family is a Keeper user unit with an optional environment file. The oneshot declares a checkout as its working directory and calls the Python reconciler. D-7207 applies to that entry point. See `deploy/manifest.toml:195`, `deploy/systemd/plangraph-projector-reconcile.service:7`, `deploy/systemd/plangraph-projector-reconcile.service:9` and `deploy/systemd/plangraph-projector-reconcile.service:10`.
- `rust/plangraph-cli/src/deploy_manifest/mod.rs::UnitEntry` and `rust/plangraph-cli/src/host_sync_release/unit_preconditions.rs::missing` describe and check file inputs. A directory requires its own typed input. The existing file probe deliberately rejects directories. See `rust/plangraph-cli/src/host_sync_release/unit_preconditions.rs::usable`.
- **Question P1.** Which rollout should this item ship? **A (default):** record the declared working directory and park this family with `not_deployed` pending a separate Rust port. **B:** approve the Rust port in this item and choose a release-provisioned working directory. B needs a revised card covering the reconciler, its store and Temporal interfaces, tests and unit template. The scope and tests below model A.

## State and ownership

- Add a single optional manifest directory input to the family, mirroring the pinned service's `WorkingDirectory`. Accept a nonempty `%h/`-relative directory with no parent traversal or alternatives. Expand against the target home for the check and use the manifest spelling in the receipt. A regular file or dangling symlink is missing. No checkout is provisioned. Pair the input with a `not_deployed` reason for the Rust port. Follow the existing manifest disposition rules for `hosts` and `first_run`. See `rust/plangraph-cli/src/deploy_manifest/validate.rs::check_disposition` and `rust/plangraph-cli/src/host_sync_release/unit_preconditions.rs::resolve`.
- On a Keeper release without a usable directory, both member records carry `missing site inputs: <dir>`. With the directory present, the parking reason still withholds both members. Receipted verification checks this opt-in precondition again, including after an earlier release recorded the timer as enabled. Preserve the general receipt exception for transient file inputs at `rust/plangraph-cli/src/host_sync_release/unit_plan.rs:212`.
- On upgrade, disarm an installed enabled or active timer before clearing an existing failed oneshot state. Confirm the timer is inactive and its scheduled activation is disabled or masked. Clear only the failed state of the withdrawn service, after observing it failed, and preserve the journal. No timer resume is scheduled for this parked family. Repeated runs reconcile the same state, including an interrupted run between disarm and service cleanup. Fresh hosts require no unit mutation. A manager failure prevents a clean receipt. Keep the behavior of other families and operator masks in `rust/plangraph-cli/src/host_sync_release/unit_preconditions.rs::timer_state` and `rust/plangraph-cli/src/host_sync_release/units.rs::verify`.

## Call paths

- In `rust/plangraph-cli/src/host_sync_release/unit_plan.rs::prepare_with_receipt`, handle the opted-in parked family before the generic `Activation::NotDeployed` skip and before explicit copy can enqueue a member. Read the directory and the existing manager state for these family members. Carry the reason and pending manager actions in the same pinned plan for preview, installation and verification. Other generic `not_deployed` rows retain their existing semantics. See `rust/plangraph-cli/src/deploy_manifest/unit_activation.rs:43` and `rust/plangraph-cli/src/host_sync_release/unit_plan.rs:126`.
- `rust/plangraph-cli/src/host_sync_release/rollout_preview.rs::preview_units` reports the actual skip and proposed manager actions. `rust/plangraph-cli/src/host_sync_release/units.rs::install` executes them. `rust/plangraph-cli/src/host_sync_release/units.rs::verify` rejects a clean receipt while a transition is still required. Feed the intentional parked reason into the existing withheld classification used by release health and preview. This extends the missing-input behavior landed by HOST-UNITS-ON-CURRENT to an opted-in, parked directory-dependent family. See `rust/plangraph-cli/src/host_sync_release/units.rs::withheld`.
- Update the install and verification instructions in `deploy/systemd/README.md:78` and the current scheduling description in `docs/projector.md:157` to reflect the parked disposition.

## Reuse

Use `rust/plangraph-cli/src/host_sync_release/unit_preconditions.rs::resolve` within its module for the home expansion, `rust/plangraph-cli/src/host_sync_release/unit_plan.rs:41` for the shared disable command, and the existing fixture manager and pinned-manifest fixture in `rust/plangraph-cli/tests/host_sync_rollout/manifest_units.rs::write_systemctl` and `rust/plangraph-cli/tests/host_sync_rollout/unit_regressions.rs::publish_manifest_families`. Use the existing unit receipt records.

## Tests

| ID | Test | File | Label | Entry point and expected failure on base |
| --- | --- | --- | --- | --- |
| E1 | `projector_reconcile_reports_missing_workdir` | `rust/plangraph-cli/tests/host_sync_rollout/unit_regressions.rs` | new | Publish the real family from the manifest and drive host-sync release installation as Keeper. Exercise an absent directory and a regular file at its path. Release succeeds, both members show the exact skip, and neither is copied, enabled or started. The base selects the timer for activation. |
| E2 | `projector_reconcile_disarms_an_installed_timer` | `rust/plangraph-cli/tests/host_sync_rollout/unit_regressions.rs` | new | Start with installed members, an enabled active timer and a failed service. Check the release preview's planned actions and lack of side effects, then install with the directory absent. Assert targeted disarm precedes failure cleanup, both records show the missing input, and a repeat run makes no further changes. Create the directory, run again and assert the park reason and continued absence of activation. The base leaves the installed timer armed and the service failed. |

## Non-goals

The continuous projector, Temporal reconciliation behavior, alarm contract, timer cadence, and Python sources stay outside this item. The existing service and timer definitions remain the source for the pinned family.

## Acceptance

Run the card's host-sync rollout check. After deployment, obtain the controller's family receipt with `missing site inputs: <dir>` for the reported incident and verify the disabled or masked, inactive timer and the nonfailed service. Complete release verification against the saved receipt.
