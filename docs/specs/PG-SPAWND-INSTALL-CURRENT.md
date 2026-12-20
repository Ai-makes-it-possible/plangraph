# PG-SPAWND-INSTALL-CURRENT

plan_source: supplied keeper digest for plangraph:PG-SPAWND-INSTALL-CURRENT
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: d23443debcf8b35ace633f8d8b9bc82b0f0967d6d4ed9bfcb53c2fcf73eb26c9
tree SHA-256: 891bf623d60edde4f8143c1471310c9374a3da737613c8c8f37f1263ea04dab2
evidence_after_deploy: Record the controller release head, pg-spawnd artifact digest and redacted snapshot status from the actual consumer executable.

## Objective

Verify that the controller uses the protected-main pg-spawnd artifact and that its fleet snapshot command works.

## Decision sources

D-5832 identifies a stale deployment. The native command exists at `rust/pg-spawnd/src/cli.rs:132` and the install paths come from `deploy/manifest.toml:350`. Use the current protected-main release selected by host sync. Version text alone does not identify its contents.

## State and ownership

Use the release owner's rollout lock, canary prerequisites and rollback journal (`rust/plangraph-cli/src/host_sync_release/rollout.rs`). Scope the live work to the controller role and configured service account. Resolve the executable used by the consumer and verify that artifact against the release. On command failure or fallback, preserve the failure evidence and leave the item open.

## Call paths

Run the existing rollout if the controller is stale, then run release readback. Resolve `PG_SPAWND_BIN` under the consumer's own service account and environment, using `src/plangraph/fleet_snapshot.py::_projection_binary`'s order: service `PATH`, the user's release install directory, then the checkout release target. Record which candidate won and compare its digest to the enrolled release receipt. `fleet_snapshot.py::build_fleet` writes a JSON object to stdin. Supply `{"registry":[{"id":"fixture"}],"samples":[["fixture",{"cpu_percent":12}]],"runs":[{"run_id":"fixture-run","host":"fixture","status":"running"}]}` to the resolved executable with argv `fleet-snapshot`. `rust/pg-spawnd/src/fleet_snapshot.rs::run` reads this single object. Then observe the actual consumer path `fleet_snapshot.py::load_fleet`, which supplies projected registry and persisted run records and samples. Refresh the consumer if it retains an old process or projection and recheck.

## Reuse

Use `rust/plangraph-cli/src/host_sync_release/readback.rs::readback` and the normal deploy manifest. The released artifact includes `fleet_snapshot::run`.

## Tests

The native fixture drives the same executable and stdin protocol as `build_fleet`. Require exit zero, no JSON `error`, `running_agents` equal to `1`, one `fixture` host with `samples == "available"`, `sample.cpu_percent == 12` and `running_agents == 1`. The stale executable fails the fixture even if `--version` works. Run the real consumer once and retain only redacted coverage and failure summaries. No implementation edit is needed because the command exists at the base.

## Non-goals

Fleet snapshot schema changes and manual binary copies.

## Acceptance

Run the card command with `RELEASE_CHECKOUT`, `RELEASE_HEAD` and the resolved `PG_SPAWND_BIN` set on the controller. Require the receipt digest to match the exact consumer path and the fixture assertions to pass. Attach one successful live consumer projection with its data availability. Unknown live inputs stay marked unavailable.
