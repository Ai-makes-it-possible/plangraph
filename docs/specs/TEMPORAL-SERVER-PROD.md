# TEMPORAL-SERVER-PROD

plan_source: Supplied TEMPORAL-SERVER-PROD digest, D-5174, and TEMPORAL-PILOT-A prerequisite. The plan-improve pages named in the digest are external to this checkout.
base commit: 00bd13543
card SHA-256: b7df13e1c090bf1d19297cabc226c273dab2441c97087176832e108f36132414
tree SHA-256: 204d49e10c00fcc402a7e456665d3097789ed5e102d1706317b9beb71a8161d4
evidence_after_deploy: Capture the running binary/version and service state, authenticated cluster health from both required worker locations, scratch restore receipt, peak server RSS sample and a working workflow deep link.

## Objective

Deploy a pinned Temporal coordination server backed by PostgreSQL and verify TLS health, restore and workflow UI access.

## Decision sources

D-5174 and the item bind CP1 to the default coordination host with PostgreSQL, TLS and a pinned server version. The base's rust/pg-spawnd/src/bin/ci-temporal.rs::main is a CI helper and docs/ci-parallel.md describes local dev isolation. Production runs a separate persistent service using owner-managed database configuration and certificate paths. The obsolete shell check name in the digest denotes the acceptance probe. Implement it as a Rust CLI under the repository language rule. Consult the owner for external plan status before deploying.

## State and ownership

Use the unit activation receipt and pinned binary identity as deployment authority. PostgreSQL owns persistence. Use a restricted backup destination and an explicitly designated disjoint scratch database for restore validation. Backups become visible only on successful completion. A failed restore leaves production untouched and reports the attempt. Read certificate references via managed runtime configuration. Record health and RSS with invocation/start identity so old samples cannot pass.

## Call paths

E1 verifies unit state, version and SQL-backed TLS service setup. E2 verifies the installed nightly backup timer and a dump restored and validated once in a scratch database. E3 invokes the Temporal cluster health CLI over TLS from both worker locations and checks a workflow link for an actual run. TEMPORAL-SERVER-BACKUP owns further backup policy and the verdict-off batch owns authorized teardown.

For each mapping below, use the canonical fragment name from `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. The tree uses the fragment placeholder.

- `deploy/systemd/pg-temporal.service -> docs/plan/rtp1-live-run.md`
- `deploy/systemd/pg-temporal-backup.service -> docs/plan/rtp1-live-run.md`
- `deploy/systemd/pg-temporal-backup.timer -> docs/plan/rtp1-live-run.md`
- `rust/plangraph-cli/src/bin/temporal-prod-check.rs -> docs/plan/rtp1-live-run.md`
- `rust/plangraph-cli/tests/temporal_prod_check.rs -> docs/plan/rtp1-live-run.md`

## Reuse

Use standard Temporal CLI health, PostgreSQL dump and restore utilities, and the existing systemd deployment manifest. Use the existing RT-P1 live guide's environment contract for client endpoint and TLS server name. Keep local CI tooling on its development path.

## Tests

| Test | Entry | Case | File | Label | Named test or probe | Expected result |
| --- | --- | --- | --- | --- | --- | --- |
| X1 | E1 E3 | B1 | `rust/plangraph-cli/tests/temporal_prod_check.rs` | new | `production_check_requires_pin_tls_and_both_worker_health_receipts` | Invoke the proposed CLI with fake service and Temporal adapters. Require exact host-bound proof and exercise a wrong version, missing TLS and missing worker receipt. |
| X2 | E2 | B2 | `rust/plangraph-cli/tests/temporal_prod_check.rs` | new | `backup_check_requires_isolated_successful_restore` | Exercise good and failed backup/restore receipts and a production-equivalent scratch identity. Assert refusal before any restore call in the latter case. |

## Non-goals

Leave Temporal piloting, worker cutover, ongoing backup retention policy and verdict-off service removal with their named items.

## Acceptance

Run the card command, then run the Rust production verifier on the coordination host after authorization. Require enabled systemd unit, exact pin, PostgreSQL, verified TLS, nightly backup activation and a scratch restore with data readback. Require healthy temporal operator cluster health from each required worker context, peak server RSS under 1.5 GB for the agreed observation window, and an opened UI deep link whose workflow identity matches the receipt.

```sh
sh -ec 'one() { result=$(cargo test --offline --locked --manifest-path rust/Cargo.toml -p "$@") || { printf "%s\n" "$result"; return 1; }; printf "%s\n" "$result"; printf "%s\n" "$result" | grep -Eq "^test result: ok[.] 1 passed; 0 failed; 0 ignored;"; }; one plangraph-cli --test temporal_prod_check production_check_requires_pin_tls_and_both_worker_health_receipts; one plangraph-cli --test temporal_prod_check backup_check_requires_isolated_successful_restore'
```

## Open questions

- Q1. Is the Temporal production verdict still active? Options: provision under D-5174 or close through TEMPORAL-VERDICT-PLAN if verdict-off was recorded. Default: hold deployment until the owner confirms the current verdict.
- Q2. Which production pin, TLS identity policy and activation owner are approved? Options: use the production server repository's approved pin and issuance, or agree a new pin and trusted issuance before activation. Default: use approved existing production inputs when available.
