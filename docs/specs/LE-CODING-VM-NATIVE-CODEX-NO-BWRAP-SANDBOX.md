# LE-CODING-VM-NATIVE-CODEX-NO-BWRAP-SANDBOX

- plan_source. Supplied keeper digest for `plangraph:LE-CODING-VM-NATIVE-CODEX-NO-BWRAP-SANDBOX`.
- base commit. `38e38aaee`.
- card SHA-256. 9204975cc16a57be8843089b5be5726fe65be9c2ad6a21e49da56df2e0ad80da
- tree SHA-256. f9db14bfd0c3509342a4e55d272aa856cb9a62226cef302f25558fb04f6e0b17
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

Document the completed operator step and D-6667 probe evidence, then read back current host readiness. Drive the real workspace-write hand run with a committed head before enabling normal batches. Keep the real-sandbox test name pinned by `rust/pg-spawnd/src/native_writer_review.rs:21` and `rust/pg-spawnd/src/native_writer_host_review_tests.rs:267`. The Rust readiness fixture runs as part of ordinary CI. The existing ignored real-sandbox test remains the live check.

## Reuse

Use `rust/worker-core/src/host_readiness.rs::Record::read` and `rust/worker-core/src/host_readiness.rs::Record::refusal` through the public worker-core crate. Run the existing real sandbox case (`rust/plangraph-cli/src/codex_readiness_tests.rs:239`) on the authorized host.

## Tests

- E1 · new · `rust/worker-core/tests/host_readiness_receipts.rs` · `workspace_write_readiness_requires_current_matching_receipt`. Drive a normal non-ignored Rust test over missing, stale, future, wrong-host, wrong-sandbox and current receipts. Persist through the existing record writer and reread from fixture state before checking eligibility.
- B1 · changed · `rust/plangraph-cli/src/codex_readiness_tests.rs` · `workspace_write_commit_passes_in_the_real_sandbox_when_it_can_start`. Keep the existing ignored test name and run only on the authorized host. Extend the real sandbox fixture to verify and report the committed Git head before cleanup. Receipt freshness cases stay in E1.

## Non-goals

Retain workspace-write confinement, approved profile scope, and credential isolation. Host root work stays with OS-D6662-BWRAP-SUDO.

## Acceptance

Run the card check in normal CI. On the authorized host set `PLANGRAPH_CHECK_LIVE_SANDBOX=1` for the same check to run B1 and record the canary commit and effective eligibility. Keep the test name and its ignored status.

Update mapped reference docs and the capability entry, and add the item changelog fragment. Map new source in `docs-map.d/<fragment>.map`.
