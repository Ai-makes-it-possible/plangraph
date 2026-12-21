# LE-REVIEW-SEATS-LOAD-KEEPER-HOST

- plan_source. Supplied sb12-1102 digest for plangraph:LE-REVIEW-SEATS-LOAD-KEEPER-HOST, 2026-12-21 12:33 UTC. SHA-256 of the embedded contract sections 1faa89db03ab717b8439f34fa03edd47034ff899f98aeb51fc75993d3d5743b3.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. ecb3a5afcdbaae5eb964d67573c2804d154d6d8ce192ea944923a427ebdaaaf2
- tree SHA-256. 8cd7d58fc6f28603db8dfd9e3970aeffb246aeb22f6903adad235ea52afce89d
- evidence_after_deploy. Over three days with reviews running, record Keeper latency p95 with host load, above-bound admission refusals, client-bound alerts and zero Keeper timeouts. Record the operator’s decision on the tested bound.

## Objective

Protect Keeper latency by admitting review work on worker hosts and bounding load on the Keeper host.

## Decision sources

D-6889 and the item designate Keeper-host placement and an initial experimental guard of one unit of one-minute load per logical core. Use typed host role, fresh placement measurements and existing admission dimensions, including work and target capacity. Keep freshness at review and fix admission unless the operator authorizes a scoped stale review or a publication route.

## State and ownership

Record actual placement, admitted host role, load sample and alternate host on a denial where one is eligible. Check on the receiving host before checkout, review harness or fast checks. Reuse reservations and unwind them on refusal, and route retry through the same gate. Sample typed claim and define duration against their client bounds with host load, retaining p95, timeout totals, refusal totals and sample counts for the experiment. Use bounded measurements and label any sampling gaps. Existing request evidence can be consumed in a Rust report if it carries the operation name, elapsed duration and host context.

## Call paths

- E1. Apply worker-first review placement through the existing placement path for native and CLI seats, with selected and part attempts checking the receiving host before starting checkout or test work. Use the existing fast-check selection path for builds. Adjust service CPU weight through `deploy/systemd/plangraph-keeper.service` and expose latency and guard counters in the existing health report.

- E2. For the later stale-branch incident, preserve exact head, prior counted scope and review-store authority independently of placement. Make the approved path use the maintained CLI and its records, with explicit `base_behind` evidence if a stale-delta mode is authorized.

## Reuse

Use `rust/worker-core/src/host_probe.rs::CpuHeadroom`, sampling in `rust/pg-spawnd/src/placement_admission.rs::execute`, `rust/plangraph-cli/src/fast_check_dispatch.rs::dispatch` and the existing receiver binding in `docs/specs/NATIVE-REVIEW-PLACEMENT-REMOTE-SWITCH.md`. The fix-floor spec remains authoritative at fix admission.

## Tests

- X1. E1, changed. cargo target review_keeper_placement::worker_hosts_own_review_checkout_and_keeper_load_refuses. Asserts B1's observable outcome. File `rust/pg-spawnd/tests/review_keeper_placement.rs` (new). Observe receiver cwd and test execution, reject a loaded Keeper with an alternate, cover no eligible host and verify refuser bootstraps no checkout or build. Assert latency counters on fixture observations.

- X2. E2, changed. cargo target review_keeper_store::authorized_stale_review_reaches_authoritative_store. Asserts B2's observable outcome. File `rust/plangraph-cli/tests/review_keeper_store.rs` (new). Use the chosen approved mode on a held branch. Confirm readback by exact head and scope, and reject stale or unbound evidence for landing or fix admission.

## Non-goals

Keeper requests remain on the designated service host. The three-day measurement supplies the result of the threshold experiment.

## Open questions

- Q1. Can a Keeper host ever run a seat? A. Reserve it for Keeper and route seats only to workers. B. Allow last-resort seats below the bound with explicit authorization. Default A matches the outcome, pending clarification of the last-resort language.
- Q2. Which held-branch evidence route is authorized? A. Scoped stale delta with a prior accepted seat and recorded lag, with separate landing freshness. B. Authenticated publication of external seat evidence with equivalent exact-head checks. Default A pending approval. The write set assumes A.
- Q3. Which CPUWeight and telemetry provider should be used? A. Relative Keeper service weight and the existing health report backed by measured client calls. B. Existing host slice policy and existing Keeper telemetry if it captures both latency and load. Default A after verifying the actual systemd slices share a scheduler parent.
- Q4. Which request metrics can represent the Keeper host across clients? A. Existing service timing rows plus the placed host sampler and timeout records. B. A Rust client instrumented at the shared request boundary if those rows are incomplete. Default A, and add the concrete boundary to scope before dispatch if B is required.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | An eligible worker gets the actual checkout and tests. A keeper host above the bound rejects seats and builds and reports the eligible alternate. | X1 |
| B2 | E2 | An authorized stale-branch review can reach the existing review store while underlying freshness and landing policy retain their own checks. | X2 |
| I1 | E1 | The operator can inspect the recorded check against the deployed contract. | judged: deployment evidence / Over three days with reviews running, record Keeper latency p95 with host load, above-bound admission refusals, client-bound alerts and zero Keeper timeouts. Record the operator’s decision on the tested bound. / Save the run or observed interval receipt with the item. |

Run the card's exact named checks and require each target to report one passing test per invocation. Record the run output in close evidence. Update the mapped documentation and item changelog fragment, and record the covered capability when the card includes its registry. For added source coverage, `docs-map.d/<fragment>.map` denotes the canonical fragment per source pattern generated by `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. Resolve the placeholder to concrete paths before issuing the implementation card. Map `rust/pg-spawnd/tests/review_keeper_placement.rs`, `rust/plangraph-cli/tests/review_keeper_store.rs` to `docs/REVIEW-METHOD.md`.
