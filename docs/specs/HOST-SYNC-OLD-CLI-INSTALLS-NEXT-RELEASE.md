# HOST-SYNC-OLD-CLI-INSTALLS-NEXT-RELEASE

- plan_source. Supplied sb3 order from pipeline-plan-1100 via attended-impl-1101 on 2026-12-21 at 10.33 UTC. SHA-256 55f52f0369ef724929a0b27b23c3c4826e99a29d546637e7d87bcaffb5c97560 identifies the supplied order locator, key and item title.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 7c3fbbd732a8c740f2e70d7f16788cedf83143a1ce2f54c62ac42ae966f3012d
- tree SHA-256. 0bf27c8a408a0aea490c2a272e1db4194fc9f5cf790d573e8b6167369b1b56b3
- evidence_after_deploy. Read back an unattended timer upgrade from two releases behind with its activated release receipt, installed unit records and journal, including the absence of a hand step between the enrolled starting release and the target.

## Objective

Allow a host running the supported previous installer to activate the verified candidate release when the candidate extends its unit manifest.

## Decision sources

- The supplied incident identifies release #1549's `config_files` addition. At this base `deploy/manifest.toml` carries the field. `unit_plan.rs::prepare_with_receipt` strictly parses the candidate's committed manifest, and `install_with` calls it before artifact acquisition. Rollout and refresh call the same old parser even earlier through `unit_plan::preflight`.
- Use the candidate release stamp and artifact provenance already required by `deploy_manifest/stamp.rs::ReleaseReceipt::verify` and `rollout_artifacts.rs::BuildHost::release`. A staging response must bind the target revision and the exact verified binary and plan inputs. Preserve the authority and guard order for required CI, known bad releases, canary, schema holds, disk checks and existing operator modes (`rollout_preflight.rs::Cycle::run`, `refresh_main.rs::refresh`).
- Open question. Which enrollment is authorized for binaries already shipped without any handoff support? Default option is a separately authorized, old-schema-compatible bridge release offered through the normal timer, followed by the new manifest. The other option is a separately authorized scoped bridge installer on the canary and followers. If no old-schema-compatible route to the bridge can be shown, hold rollout and ask the release owner. Strict binaries already shipped cannot learn a protocol from a manifest they refuse.
- Open question. How should the candidate return the prepared unit operations? Default option is a versioned read-only plan response from the verified staged candidate, whose stable schema binds the candidate revision, input hashes and operation destinations. The other option is to pass control to the candidate for the whole existing transactional activation after authority and state validation. A protocol that returns candidate-specific manifest fields to the old decoder leaves the defect in place.

## State and ownership

The installed CLI owns the existing cycle and install locks, temporary artifact lifetime and original restore journal. Reuse its verified staging for both local builds and build-host artifacts. Keep the checkout, published binaries, units and receipts at their prior state until candidate-owned planning succeeds. Bind the staged binary and planned inputs again at publication. A staging or planning refusal cleans staging, releases locks, and publishes no healthy or bad marker. Post-publication failures continue through the existing journal and health classifications. Install and re-read the unit result before issuing the good receipt. The preview must remain read-only and identify any checks that require verified staged artifacts (`install_with`, `publication.rs::publish_release`, `rollout_restore.rs`, `rollout_preview.rs::Cycle::preview_install`).

## Call paths

- E1. `plangraph host-sync run` through `rollout_preflight.rs::Cycle::run` and its unit preflight.
- E2. `plangraph host-sync --refresh-main` through `refresh_main.rs::refresh` and `activate`.
- E3. `plangraph host-sync --install-release` through `host_sync_release.rs::run` and `install_with`.

## Reuse

Use the existing Cargo metadata and artifact checks in `host_sync_release.rs::install_with`, the local build scope in `build.rs`, the build-host receipt verifier, and the existing unit plan, activation and restore machinery. The candidate must continue strict validation of its own schema. Confirm the release owner's intended second-phase seam because the supplied How stops mid-sentence.

## Tests

- X1. E1, changed. cargo target host_sync_rollout::timer_canary::timer_installs_future_manifest_with_staged_candidate. Asserts B1's result that the timer waits for the exact canary receipt and then uses the staged candidate to install the unknown additive field, with no live mutation on a rejected plan.
- X2. E2, changed. cargo target host_sync_release::refresh_main::refresh_uses_staged_candidate_to_plan_units. Asserts B2's result that refresh avoids early decoding of the future manifest, checks a bad plan and activates the candidate units only after validation.
- X3. E3, changed. cargo target host_sync_release::previous_installer_activates_next_manifest. Asserts B3's result that the frozen prior-schema decoder rejects the supplied new field, while the installed bridge uses the verified staged candidate and installs the unit/config and matching receipt.

## Non-goals

Existing release trust, canary policy and transactional rollback stay under their current owners. No Python, workflow edit, decoder-wide leniency or live enrollment authority is included.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The shipped timer respects admission and installs after a compatible staged plan. | X1 |
| B2 | E2 | Refresh shares the staging and planning boundary. | X2 |
| B3 | E3 | Direct activation accepts a candidate-only field and rejects altered or malformed artifacts. | X3 |
| S1 | E1 | An enrolled worker two releases behind advances unattended. | judged E1: requires authorized host / journal shows timer activation and exact target receipt and installed units / private release readback |

Run the card's check command. Record the live acceptance rows through the authorized rollout owner.
