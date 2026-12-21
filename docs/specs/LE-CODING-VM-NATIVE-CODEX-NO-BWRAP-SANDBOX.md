# LE-CODING-VM-NATIVE-CODEX-NO-BWRAP-SANDBOX

- plan_source. Supplied keeper digest for `plangraph:LE-CODING-VM-NATIVE-CODEX-NO-BWRAP-SANDBOX`.
- base commit. `38e38aaee`.
- card SHA-256. 82ff4ca22e21227559d54ec5ebbe2a84a13fd4cf3afd62b6a087d0dfc01d8a24
- tree SHA-256. c74ccfbf53b3942a1b31d230f667fddca6a32543f88bbb0000069bede8fe6638
- evidence_after_deploy. Record the D-6667 probe readback and fresh exit codes from the active host CLI, the empty file-capability readback, the workspace-write readiness receipt and the committed head from one hand run. Then read back ordinary native launch eligibility on the same worker.

## Objective

Admit native Codex writers on the affected worker after approved sandbox setup and a successful host canary.

## Decision sources

D-6616 explains the historical exception. D-6662 approves only the operator-owned, executable-specific AppArmor profile. D-6806 and the sandbox isolation of credentials item remain authoritative prerequisites.

Main's `rust/worker-core/src/host_readiness.rs:162` readiness check and `rust/pg-spawnd/src/native_writer_session.rs:168` runtime observations already gate sandbox availability. The base search found no current worker-specific native refusal in the Rust launch path.

D-6667 records operator installation and two successful unprivileged probes. It also records that the installed Codex used `codex sandbox -- /bin/true`, because that version had no `linux` subcommand. The outstanding proof is a fresh capability/readiness check and a completed native writer canary before batches.

### Open questions

- Q1. If the production registry retains the D-6616 exclusion, where is it removed? Default: after the canary, amend the actual operator-managed host policy and record its revision. Alternative: retain the exclusion until the authoritative launch setting is identified. Add the verified registry file to the implementation write set if it exists in scope.

The defaults below the choices are proposals for the driver. Confirm them before dispatch and update affected paths if the selected option changes the interface.

## State and ownership

The operator owns the profile installation. Preserve the credential-isolation dependency and current readiness freshness rules. A failed probe, capability readback, canary or readiness expiry leaves batch use blocked. Removal of a historical launch exclusion requires proof from the effective policy on the worker.

## Call paths

Document the protected operator step and two unprivileged post-install probes, then drive the real workspace-write hand run and read its committed head. Use the same host readiness evidence consumed by native launch before enabling normal batches. The implementation slice changes documentation and readiness verification; the canary and conditional policy edit are separately authorized deployment operations.

## Reuse

Use the existing real-sandbox integration test in `rust/plangraph-cli/src/codex_readiness_tests.rs:239` and `rust/worker-core/src/host_readiness.rs::writer_sandbox_args`. Keep the existing probe binary and profile ownership.

## Tests

- E1 · changed · `rust/plangraph-cli/src/codex_readiness_tests.rs` · `workspace_write_commit_passes_in_the_real_sandbox_when_it_can_start`. Extend the existing real-sandbox case to assert the run-bound readiness path rejects a missing/stale receipt and accepts the matching current receipt. Retain the committed Git fixture check and require a non-skipped run for the live canary.

## Non-goals

Retain workspace-write confinement, approved profile scope, and credential isolation. Host root work stays with OS-D6662-BWRAP-SUDO.

## Acceptance

Run the card’s `check_cmd` and require each named case to run and pass. Record the live evidence listed above.

Use the explicitly ignored real-sandbox test only on the authorized live canary. Preserve the normal fixture test lane and record the existing sandbox isolation prerequisite by its keeper key before commissioning the canary.

Update the mapped reference docs and the capability entry, and add the item changelog fragment.
