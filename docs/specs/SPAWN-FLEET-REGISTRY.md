# SPAWN-FLEET-REGISTRY

- plan_source. sb1 item contract from the attended batch order, D-6524, D-6528 and one-door step 9 amendment 1 v12 sections C4, E2, E3B and E5. SHA-256 e05927e961e8cbe92e1aab809c04e82f7c7601c9793865c2b83ef536c0a2ae68
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. d8983bdb6ac8ff707ee6e5ac26c7f62f742348924bacfecfaf199d24e0456ce4
- tree SHA-256. 004b5f476cdafde9b775772ba6c558c721da590f5b3a4d1b16c890a0080e1b14
- evidence_after_deploy. Record concurrent cross-host starts, mixed-verb ownership refusal, mixed-version activation block, interrupted recycle recovery and CI delivery to the recorded writer.

## Objective

Move session numbering, batch ownership and role locks to one daemon authority for all fleet starts.

## Decision sources

The source digest covers this UTF-8 contract locator, without a trailing newline.

> SPAWN-FLEET-REGISTRY — Move session numbering, batch ownership and role locks to one daemon authority for all fleet starts. D-6524, D-6528 and one-door step 9 amendment 1 v12 sections C4, E2, E3B and E5

- D1. The controller authority issues `{request_id, attempt, session_name, batch_reservation, role_lock}` from one transaction after verified identity and role/host admission. Use one monotonic sequence for the fleet. `rust/pg-spawnd/src/session/storage.rs::next_seq` and `role_lock` are currently relative to local state.
- D2. Batch identity comes from the normalized project/phase/batch and admitted keeper roster, reconciled with `rust/pg-spawnd/src/native_batch_admission.rs::check`. A session and a run claiming the same batch use the same owner key and cannot both win. The refusal names the recorded writer.
- D3. Clients forward request identity, not a proposed sequence number or alternate state directory for an activated host. Require compatible protocol and retired old launchers before activating. Launch only while the authority's permit is valid and bound to the exact owner, request, role and host.
- D4. After SPAWN-DOOR-ENFORCED and the launch-recovery and session-admission designs, pause both launch verbs fleet-wide, reconcile legacy launches without attempt numbers under amendment C4, seed sequence above the highest verified existing name, and verify ledger agreement before activating once. Rollback pauses both verbs and settles issued permits before restoring any approved prior mode.

## State and ownership

One authority state transaction increments the counter and records permit and ownership decisions. Persist before forwarding, make duplicate request IDs return the same outcome, and release a proven unstarted reservation or a terminal owner according to existing lifecycle transitions. An unreachable or stale authority refuses activated starts. Retain a durable recycle intent across the confirmation-to-stop boundary; a manual role start is refused until recycle completes or reconciles. CI repairs use the same owner row even if the original submitter has gone.

## Call paths

- E1. `rust/pg-spawnd/src/session/request.rs::launch` and `rust/pg-spawnd/src/session/mod.rs::run` become clients or daemon workers under a permit for interactive sessions.
- E2. `rust/pg-spawnd/src/spawn.rs::spawn` and `rust/pg-spawnd/src/run_query_cli.rs::spawn` use the same admission for runs. Serve the authority operation from `rust/pg-spawnd/src/serve.rs`.
- E3. `rust/pg-spawnd/src/session/restart/lifecycle.rs` resumes interrupted recycle, and `rust/plangraph-cli/src/ci_watch/batch_delivery_tests.rs` anchors the repair delivery regression for the owner binding.

## Reuse

- R1. Reuse durable session ledger writes in `rust/pg-spawnd/src/session/storage.rs`, run generation and owner binding in `rust/worker-core/src/run/lifecycle.rs::publish` and the existing `rust/pg-spawnd/tests/fleet_launch_parity.rs` fixtures. Land SPAWN-LAUNCH-RECOVERY-DESIGN and SPAWN-SESSION-ADMISSION-DESIGN before the cutover.

## Tests

- X1. E1, changed. cargo target fleet_launch_parity::fleet_registry_rejects_old_clients_and_allocates_once. Asserts B1's activation and counter checks.
- X2. E2, changed. cargo target fleet_launch_parity::fleet_registry_mixed_verbs_share_one_owner. Asserts B2's cross-verb checks.
- X3. E3, changed. cargo target fleet_launch_parity::fleet_registry_durable_recycle. Asserts B3's recycle checks.
- X4. E3, changed. cargo target plangraph_cli::ci_watch::batch_delivery_tests::fleet_registry_ci_repair_uses_owner. Asserts B4's delivery destination.

## Non-goals

- N1. Keep unrelated routing and capacity decisions with their existing owners; introduce one authority registry across both verbs.

## Open questions

- Which authority transport and persistence are fixed by the two prerequisite designs? Options are extend the existing authenticated daemon transport and durable ledgers or adopt a store named in the approved designs. Default is reuse existing components unless the prerequisite designs name a different substrate.
- The amendment's phase sequence in the digest is truncated. Options are recover the approved C4 playbook or require a new reviewed cutover order. Default is recover the playbook before scheduling activation.

## Acceptance

Run the card's `check_cmd`. Each focused Cargo filter must execute its named tests.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Two distinct concurrent host requests receive consecutive names; a forwarded number, alternate state and older launcher refuse on activation. | X1 |
| B2 | E2 | A writer run racing a writer session for the same batch admits one and identifies the owner in the refusal; a retry of the same request is idempotent. | X2 |
| B3 | E3 | A restarted watchdog completes a confirmed recycle while hand launch is refused; a CI repair uses the authoritative writer record. | X3 |
| B4 | E3 | CI repair finds the registered writer through the batch owner binding. | X4 |
