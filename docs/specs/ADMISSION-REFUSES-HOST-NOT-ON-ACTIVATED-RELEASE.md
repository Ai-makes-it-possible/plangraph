# ADMISSION-REFUSES-HOST-NOT-ON-ACTIVATED-RELEASE

- plan_source. Supplied keeper digest for `plangraph:ADMISSION-REFUSES-HOST-NOT-ON-ACTIVATED-RELEASE`.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `d646329ea9052f9d0d675d6fa76714412fc3960f7b834576c80ffb9522407684`.
- tree SHA-256. `87735153f3aab44f56617590f5996cb9156e225da3068b04e960032997fe6f3d`.
- evidence_after_deploy. Attach one generation-bound shadow report with zero false refusals, explicit sample counts, and an authorized pilot trace showing a stale process refused and a restarted process admitted.

## Objective

Refuse placement when a pilot host's verified release receipt or running service generation differs from the fleet's activated generation.

## Decision sources

Router rules 3.97 (D-6962) and 3.98 (D-6965) authorize registry synchronization. The digest specifies one activated fleet release and a zero-false-refusal shadow before pilot enforcement. RELEASE-RECEIPT-CARRIES-REGISTRY-SEED-AND-ROUTE-DIGESTS must supply the verified seed and route digests as trusted inputs. `rust/plangraph-cli/src/deploy_manifest/stamp.rs::ReleaseReceipt` distinguishes build head from activated head, and `rust/plangraph-cli/src/host_sync_release/readback.rs::readback` verifies installed binaries. Build reuse across unchanged release inputs is valid. A disk receipt alone is insufficient for a process attestation.

## State and ownership

The authorized rollout controller atomically publishes one expected generation in the existing repository-scoped shared rollout state after its activation succeeds. Define generation identity from the activated revision and the verified release, registry-seed and route digests. A failed activation leaves the previous generation. Recovery repeats publication idempotently, and authorized rollback publishes the previous verified identity through the same writer. Readers pin the expected generation once per decision. Use the configured fleet identity and exact host ID. Each long-lived admission-serving process reports the generation and loaded artifact/config identity captured at startup or proven reload, plus its process instance and sample time. The process reports its startup state even after disk content advances. A compatibility supervisor may attest a child only with a pinned immutable launch bundle and live instance identity. Without a verified witness the process is unknown. Receipt, membership and process witnesses are read together under the existing fleet deadline. No read failure substitutes a fresh generation.

Use the Rust evaluator for both shadow and enforcement. Match the expected generation against the installed receipt's activated identity and every service relevant to that host's admission path. Missing, malformed, stale and conflicting evidence have distinct detail under `host_out_of_sync` for an enforced host. Include expected, receipt and process generation values (or null) and a reason. Shadow records would-refuse and observed independently verified good/bad truth without changing admissibility. To enable one explicitly configured pilot, require retained current-generation shadow rows that cover every required service and include matching, stale-process and missing-evidence controls with zero mismatches against independent truth. A new generation without that evidence starts in shadow. A failed pilot can return to shadow through the existing release control. The lifecycle owners retain responsibility for running jobs.

## Call paths

Collect through `host_sync_release/fleet.rs::read` plus process endpoint readback. Add a Rust post-sampling readiness publication step to `deploy/host-ready/host-ready.service`. It projects the release observation into the existing readiness row with the Rust-owned refusal and `ok=false` only for enforced mismatches, retains the Python producer's facts, and uses the same freshness time instead of extending it. Publish the authoritative admission verdict separately under the existing private state. An interrupted or manual legacy refresh can alter the placement hint, so the native target launch and MCP dispatch recheck the authoritative verdict, including for explicitly named hosts. `overflow.py::registry_caps` remains the registry read and its `ready_records` consumes the projected readiness row. The feeder applies the shared verdict before reserving capacity or claiming work. Keep remote retries eligible for another ready host and retain the original refusal in diagnostics.

## Reuse

Reuse host-sync activation/recovery, verified release receipts, `host_sync_release::fleet::read`, host aliases and the existing health/readiness deadline and atomic file writer. Implement the comparison once in worker-core. Keep the deployed expected generation separate from each caller's working checkout.

## Tests

Drive host-sync readback plus native CLI/MCP dispatch and feeder planning with two caller checkouts. `activated_release_rejects_old_process_with_new_receipt` retains an old running instance while installing the new receipt. `activated_release_accepts_reused_binaries_after_verified_reload` covers matching release inputs and an earlier build head. `release_pilot_uses_same_decision_as_shadow` covers missing, stale, malformed and future evidence, a failed activation, rollback and shadow-to-pilot transition. Verify that a scheduled refresh projects refusal, an interrupted projection cannot authorize a target launch, and the feeder does not claim.

## Non-goals

A fleet-wide hard switch, comparing against local Git HEAD, changing model route order, or rewriting the full Python readiness stack.

## Acceptance

Run the card checks and confirm the named release and placement fixtures execute. Verify the process before and after installing the same activated generation on the pilot. Preserve the shadow report, pilot authorization, exact observed and expected generations, and the fallback result.
