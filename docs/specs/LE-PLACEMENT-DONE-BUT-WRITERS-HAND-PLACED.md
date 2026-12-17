# LE-PLACEMENT-DONE-BUT-WRITERS-HAND-PLACED

plan_source: PLAN-pipeline-2026-12-17.v1.1.md, V3, §§2, 4, 7, 11 and 12; MAP2-plan-to-keeper.md, V3.
base commit: main (reference 9b942c361cfe597f91bce5c4d73be8ab06c5d430) with V1 and U1 available, or their dependency-closed pushed head under D-7251. Implement after the shared outcome schema in the V2/V3 PR.
card SHA-256: c506d4f2c9bff053630ce0cb1e26ec9081c31b280b0ab2ed3bf76cbf79818d3a
tree SHA-256: 904d033925f171c27ddaa5d16336620a2a67c52e633f44db592f8e21ca42282b
evidence_after_deploy: Supply the private evidence bundle by argument, independently replay its bound inputs, and attach a scrubbed summary with data completeness and any refusals.

## Objective

Compare CPU- and Cargo-aware shadow placement with actual placement before an independently authorized live canary.

## Decision sources

- Accepted plan §4 V3, §7, §12 D-7251 and B19. Require V1 baseline and U1 supplying the authoritative fleet execution-host lookup (MAP2 §cross-lane dependencies, S1664). Start on main after the prerequisites land, otherwise stack on the last named predecessor's pushed head with both proofs before seating. Separate live permission is required and bound to this ranking and canary window. V2's grant does not apply.
- Reuse the necessary transport and admission hunks from attended-alpha `cbc9afe77`, `061ab8638` and `dec15c277`. The comparator at `cbc9afe77:rust/pg-spawnd/src/overflow_placement.rs:301–313` already acts on CPU. Keep the deployed control's eligibility, priority, RAM/fallback ordering and refusal semantics during any required port. For the main Python overflow caller match `overflow.py:267–327`, including local-first, explicit, remote-required and no-ready-host behavior. Replace its superseded chooser with the single allowed Rust delegation line only if needed. Each commit editing that caller carries `Python-Edit: D-7250`. Keep CPU/Cargo ranking in shadow unless this placement grant is active and eligible. Any required fast-check helper port preserves deployed fast-check selection. The Python freeze does not permit copying the candidate's incidental Python edits.

## State and ownership

- Add `pg-spawnd health sample-placement --host-reading` to the existing Rust health CLI. The legacy hourly memory-only `Snapshot` and `HostSample` (`placement_admission.rs:37–78`) still serve health ranking history. The new host-local producer in that module reads the registry's canonical host, consumes `host_probe.rs::probe_load_optional` and obtains effective CPU capacity and current normalized load together with the local Cargo lease census. Collect readings from configured eligible hosts in parallel before each decision. Use the existing registry-bound `session/remote.rs:167–172,224–241` host command and deadline transport for remote calls. Call the same producer directly for local hosts. The selected transport identity must match the host-local identity in the sample. U1 binds actual run and generation to the resulting dispatcher outcome. Emit one versioned `HostReading` JSON object with host, UTC ms, probe revision, effective CPU capacity in cores, one-minute load and leased/eligible pool counts by build class. Use `cargo_pool_command.rs::host_cores` for effective capacity and normalize headroom as one minus load divided by capacity. Reject mismatched host, unknown or future timestamps and readings older than 60 seconds. Hard policy filters evaluate first. Rank valid writer hosts by normalized CPU headroom, then free eligible writer-pool slots as a fraction of eligible writer slots, then canonical host ID. A candidate with an unknown metric remains unrankable. Preserve reserve/release and refusal semantics.
- Extend the existing census at `cargo_pool_command.rs:14–28` with class eligibility and occupancy from `cargo_pool.rs::pool_slots` and the writer/check acquisition ranges at lines 602–604 and 627–629 and the same acquisition lock state. Report writer and check pools separately, subtract only leases on each class's eligible shared slots, and report private run targets separately. `cargo_pool.rs:628` excludes slot zero for checks. A busy private target alone leaves the free check slot available. Preserve the existing aggregate reader for its current callers.
- The existing shadow stream stores a versioned intent and terminal outcome keyed by dispatcher request ID and generation, including capture digest, eligibility/refusal, recommended host, control choice, grant/block/arm if active, selected host, U1-verified final execution host or definitive refusal, run ID and attempt. Persist the request before send, append the outcome only after the actual dispatch owner observes it, and reconcile a lost reply using U1 and block retries while the outcome remains uncertain. Retry increments generation only after allowed recovery, preserving its parent link. Dry-run/shadow makes no extra reservation.
- The attended owner issues a separate signed schema-1 V3 grant with decision reference, experiment V3, recording cohort, grant ID, authorized ranking revision, registry/host scope, fixed writer cap, policy and V1 baseline digests, stop thresholds and UTC block bounds. The placement owner records the active block and stop durably under the dispatch lock, validates the grant and class-specific eligibility immediately before send, and restores control before the next dispatch on expiration or committed stop. An evidence write failure leaves the shadow/control chooser in force and blocks an authorized treatment send until its intent is durable. An unreadable latch, ambiguous enrollment or unresolved send refuses further sends until reconciled. V2's shared outcome and stop evaluator consumes V3-bound admissions, V1 lease/wait, per-scope OOM receipts and exact-head CI/acceptance events using V2's missing-data and deduplication rules. V2 permission never authorizes V3, and the same dispatch cannot enroll in both live trials.

## Call paths

- Replay via `pg-spawnd place --json --readings FILE` or `pg-spawnd place --json --bundle DIR`. Pass dispatcher request and generation through `placement.rs::route` (its present hook at line 182 sees only state and role) and `spawn.rs::spawn`, then attach selection, refusal and actual outcome where the Rust supervisor records admission in `runs.rs::start_prepared` and on the session overflow path in `session/request.rs::launch` and `session/remote.rs:244–314`. Distinguish an admitted execution receipt from the remote mirror. The existing supervisor/dispatcher retry path recovers the same request and records the final execution host still under the correct generation. ENTRY E09/E10/E11/E18 keep review selection and launch on existing routes.

## Reuse

- Extend `rust/worker-core/src/admission/decide.rs::decide`, `rust/pg-spawnd/src/place.rs::observe_route` and `rust/pg-spawnd/src/placement_admission.rs::execute`. Reuse the class-aware census, current fast-check CPU helper, V2's shared outcome contract and U1 recovery.

## Tests

- `writer_placement_shadow_records_actual_and_recommendation` drives production routing and dispatch with divergent control/rank outputs in shadow, without a V3 grant, and after stop/rollback. Cover overflow refusal, lost reply, retry generation and final host with zero duplicate reservations. `host_reading_round_trips_from_sampler_to_ranking` drives the host-local health verb through the fleet transport fixture and into ranking. `cargo_slot_census_keeps_private_target_out_of_free_check_count` drives the real slot census with slot zero and a busy private target beside a free check slot. `placement_replay_rejects_stale_or_noneligible_rank_winners` drives the CLI with stale/unknown, exhausted and mismatched readings. `writer_canary_requires_own_grant_and_restores_control` drives expiry, overlapping OOM, missing CI evidence, stop and restart in dispatch, then repeats without an acting grant. Each asserts new typed evidence or control protection. Existing reviewer placement and rollout controls still execute.

## Acceptance

- Two matched weeks of shadow on V1 cohorts and at least 30 eligible dispatches. Feasibility requires at least 90% complete, current rank inputs, at least 20% materially different eligible recommendations, and zero hard-policy-invalid recommendations (snapshot and actual decisions are the sources). Drop if policy is violated. Sparse evidence is inconclusive. Shadow establishes feasibility.
- After approval, use a separate two-week blocked switchback at fixed writer cap, policy revision, workload and reviewer load. Require at least 20 observed placements per arm and 15% lower median Cargo acquisition wait; stop on one attributable OOM, any rise in lease timeouts, or greater than 10% p90 gate latency increase. Require green items/day at least control. Read V1 samples, confirmed OOM/timeout events and first-gate/green head receipts. Adopt only if all bounds pass, restore control otherwise, and report missingness, costs and enrollment. Verify card tests and replay with directory argument before recommending rollout.

## Non-goals

- The canary neither reimplements placement nor combines authority with the feeder cap trial.

### Command and scope handoff

The card and tree name the allowed writer paths, including regression tests carried from listed candidates. The candidate's legacy capability-registry hunk stays with S1/DUP-GATES. If the accepted S1/DUP-GATES registry has not landed, hand its owner the documented command and its entry point for the single future registry. Once deployed, use the S1 schema for registration.

Ship with: WRITERS-PER-HOST-CAPPED-AT-ADMISSION
