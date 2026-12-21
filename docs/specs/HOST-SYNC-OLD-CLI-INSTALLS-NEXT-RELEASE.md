# HOST-SYNC-OLD-CLI-INSTALLS-NEXT-RELEASE

- plan_source. Supplied sb3 order from pipeline-plan-1100 via attended-impl-1101 on 2026-12-21 at 10.33 UTC. SHA-256 55f52f0369ef724929a0b27b23c3c4826e99a29d546637e7d87bcaffb5c97560 identifies the supplied order locator, key and item title.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 825362aee8e22541f59368c8d06fc3211921fbe1d9cd52c3c744257a9eb18265
- tree SHA-256. f271418fe74180acdbc1540c2a1f9761a7596ab4c5b94955d2f8fdf280f2843c
- evidence_after_deploy. Read back an unattended timer upgrade from two releases behind with its activated release receipt, installed unit records and journal, including the absence of a hand step between the enrolled starting release and the target.

## Objective

Allow a host running the supported previous installer to activate the verified candidate release when the candidate extends its unit manifest.

## Decision sources

- The supplied incident identifies release #1549's `config_files` addition. At this base `deploy/manifest.toml` carries the field. `unit_plan.rs::prepare_with_receipt` strictly parses the candidate's committed manifest, and `install_with` calls it before artifact acquisition. Rollout and refresh call the same old parser even earlier through `unit_plan::preflight`.
- `readback.rs::readback` calls `units.rs::verify`, which reaches the same parser through `prepare_with_receipt`. `claude_hooks.rs::required` parses the manifest for hook planning, installation and readback. `rollout_unit_owner.rs::definition` reads historical manifest unit definitions for failure attribution. Use the compatible, revision-bound decoder boundary for each of these callers. Preserve the existing refusal to attribute a revert when an owning revision cannot be established.
- Use the candidate release stamp and artifact provenance already required by `deploy_manifest/stamp.rs::ReleaseReceipt::verify` and `rollout_artifacts.rs::BuildHost::release`. A staging response must bind the target revision and the exact verified binary and plan inputs. Preserve the authority and guard order for required CI, known bad releases, canary, schema holds, disk checks and existing operator modes (`rollout_preflight.rs::Cycle::run`, `refresh_main.rs::refresh`).
- Open question. Which enrollment is authorized for binaries already shipped without any handoff support? Default option is a separately authorized, old-schema-compatible bridge release offered through the normal timer, followed by the new manifest. The other option is a separately authorized scoped bridge installer on the canary and followers. If no old-schema-compatible route to the bridge can be shown, hold rollout and ask the release owner. Strict binaries already shipped cannot learn a protocol from a manifest they refuse.
- Open question. How should the candidate return the prepared unit operations? Default option is a versioned read-only plan response from the verified staged candidate, whose stable schema binds the candidate revision, input hashes and operation destinations. The other option is to pass control to the candidate for the whole existing transactional activation after authority and state validation. A protocol that returns candidate-specific manifest fields to the old decoder leaves the defect in place.

## State and ownership

The installed CLI owns the existing cycle and install locks, temporary artifacts and restore journal. Reuse staging for local builds and build-host artifacts. Keep the checkout, published binaries, units and receipts at their prior state until candidate-owned planning succeeds. Revalidate the release binding at publication. A staging or planning refusal cleans staging, releases locks, and publishes no healthy or bad marker. Post-publication failures continue through the existing journal and health classifications.

For immediate readback, keep the verified candidate available through hook and unit verification, including the local build case. `rollout.rs::Cycle::activate` currently drops the build-host source before readback. For later receipted cycles and explicit checks, use the installed candidate only after the pinned release stamp and its recorded binary digest verify. Both paths use a read-only, versioned verification operation that cannot recurse into another compatibility handoff. It verifies live unit bytes, roles, holds, enablement and hook executable presence before the caller treats the release as good. A missing or mismatched verifier or response fails verification. Preserve existing narrow readback modes and the prior-release restore path. Keep preview read-only and name any verification it cannot perform without staged artifacts (`publication.rs::publish_release`, `readback.rs::readback`, `units.rs::verify`, `rollout_preview.rs::Cycle::preview_install`).

`rollout.rs::Cycle::fail_install` restores the previous release before requesting a revert. Retain or recover validated candidate evidence for unit-definition lookup after rollback and on retry, bound to the failed revision and the historical revisions compared. The restored executable is no longer evidence that the failed candidate's manifest can be decoded.

## Call paths

- E1. `plangraph host-sync run` through `rollout_preflight.rs::Cycle::run`, `rollout.rs::Cycle::activate` and their shared readback. Cover the already-receipted and preview paths as well as the first activation.
- E2. `plangraph host-sync --refresh-main` through `refresh_main.rs::refresh` and `activate`, including hook installation before checkout advance and full readback after activation.
- E3. `plangraph host-sync --install-release` through `host_sync_release.rs::run`, `install` and `install_with`. Plan and verify units and hooks through the same boundary.
- E4. `plangraph host-sync --check-release` through `readback.rs::check`, including full and artifact-only verification. `fleet.rs` and `restart_plan.rs::plan` inherit their existing verification modes through the shared readback.

## Reuse

Use the existing Cargo metadata and artifact checks in `host_sync_release.rs::install_with`, the local build scope in `build.rs`, the build-host receipt verifier, and the existing unit plan, activation and restore machinery. The candidate must continue strict validation of its own schema. Confirm the release owner's intended second-phase seam because the supplied How stops mid-sentence.

## Tests

- X1. E1, changed. cargo target host_sync_rollout::timer_canary::timer_installs_future_manifest_with_staged_candidate. Asserts B1's result that the timer waits for the exact canary receipt, installs the candidate units and hooks, and reads them back in the same cycle. Repeat with the old executable and the receipt after removing staging. Assert that the healthy path neither reinstalls nor invalidates the receipt, that read-only preview preserves state, and that a bad plan is refused before activation. Cover both local and build-host staging.
- X2. E2, changed. cargo target host_sync_release::refresh_main::refresh_uses_staged_candidate_to_plan_units. Asserts B2's result that refresh with the old executable plans units and hooks before activation, refuses a bad plan and succeeds through full readback for the future manifest.
- X3. E3, changed. cargo target host_sync_release::previous_installer_activates_next_manifest. Asserts B3's result that the frozen prior-schema decoder rejects the supplied new field while the old installer uses the verified staged candidate and installs the units, hooks and matching receipt.
- X4. E4, changed. cargo target host_sync_release::previous_installer_verifies_next_manifest. Asserts B4's result that the old executable verifies the activated candidate with staging gone in both full and artifact-only modes, while altered verifier bytes or missing hooks fail verification. A changed unit or hold fails full verification.
- X5. E1, changed. cargo target host_sync_rollout::unit_regressions::unit_regression_attributes_future_manifest_owner. Asserts B1's result that a confirmed unit regression names the verified owning revision with a candidate-only manifest field and withholds attribution when the historical definition cannot be verified.

## Non-goals

Existing release trust, canary policy and transactional rollback stay under their current owners. No Python, workflow edit, decoder-wide leniency or live enrollment authority is included.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The timer respects admission, verifies the first activation, reuses a verified receipt on later cycles, and preserves unit failure attribution. | X1 X5 |
| B2 | E2 | Refresh completes planning, activation and readback with the candidate decoder. | X2 |
| B3 | E3 | Direct activation accepts a candidate-only field and rejects altered or malformed artifacts. | X3 |
| B4 | E4 | The old executable verifies live state with a proven candidate verifier and refuses drift in the requested scope. | X4 |
| S1 | E1 | An enrolled worker two releases behind advances unattended. | judged E1: requires authorized host / journal shows timer activation and exact target receipt and installed units / private release readback |

Run the card's check command. Record the live acceptance rows through the authorized rollout owner.
