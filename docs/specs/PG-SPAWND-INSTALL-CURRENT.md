# PG-SPAWND-INSTALL-CURRENT

plan_source: supplied keeper digest for plangraph:PG-SPAWND-INSTALL-CURRENT
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: 0b26297ba3dde0fde93cf4c1503246867a502415acbfd6a0bb8e779ee4f102a6
tree SHA-256: 891bf623d60edde4f8143c1471310c9374a3da737613c8c8f37f1263ea04dab2
evidence_after_deploy: Record the controller release head, pg-spawnd artifact digest and redacted snapshot status from the actual consumer executable.

## Objective

Verify that the controller uses the protected-main pg-spawnd artifact and that its fleet snapshot command works.

## Decision sources

D-5832 identifies a stale deployment. The native command exists at `rust/pg-spawnd/src/cli.rs:132` and the install paths come from `deploy/manifest.toml:350`. Use the current protected-main release selected by host sync. Version text alone does not identify its contents.

## State and ownership

Use the release owner's rollout lock, canary prerequisites and rollback journal (`rust/plangraph-cli/src/host_sync_release/rollout.rs`). Scope the live work to the controller role and configured service account. Resolve the executable used by the consumer and verify that artifact against the release. On command failure or fallback, preserve the failure evidence and leave the item open.

## Call paths

Run the existing host rollout when stale, then the read-only release check. Invoke `fleet-snapshot` via the consumer's resolved executable with the normal configured environment. Check valid JSON from the native command and record data availability for the expected fleet. If a running service uses a different executable, reconcile that service through its existing restart plan and repeat the readback.

## Reuse

Use `rust/plangraph-cli/src/host_sync_release/readback.rs::readback` and the normal deploy manifest. The released artifact includes `fleet_snapshot::run`.

## Tests

The deployed CLI smoke test exercises `fleet-snapshot`. It fails for the stale installation even when `--version` works. The source command already exists at the base, so a new Rust implementation test is unnecessary.

## Non-goals

Fleet snapshot schema changes and manual binary copies.

## Acceptance

On the controller run `host-sync --check-release "$RELEASE_CHECKOUT" "$RELEASE_HEAD"` and `pg-spawnd fleet-snapshot` under the consumer environment. Close on exit zero, a matching digest for the consumer path and usable snapshot JSON. The contract also applies where the live install is already current.
