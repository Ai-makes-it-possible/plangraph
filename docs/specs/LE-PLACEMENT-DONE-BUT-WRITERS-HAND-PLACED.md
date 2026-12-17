# LE-PLACEMENT-DONE-BUT-WRITERS-HAND-PLACED

plan_source: PLAN-pipeline-2026-12-17.v1.1.md, V3, §§2, 4, 7, 11 and 12; MAP2-plan-to-keeper.md, V3.
base commit: main 9b942c361cfe597f91bce5c4d73be8ab06c5d430; named readiness and live dependencies apply.
card SHA-256: 3e01e4ed0ca75cad0fefbb424d902e73a295d620e1e116d261a36527b3ef0022
tree SHA-256: c1045b4401a6171502710f2426801acd8f5c946dc5cae3e8332cca91599bf7dd
evidence_after_deploy: Supply the private evidence bundle by argument, independently replay its bound inputs, and attach a scrubbed summary with data completeness and any refusals.

## Objective

Compare CPU- and Cargo-aware shadow placement with actual placement before an independently authorized live canary.

## Decision sources

- Accepted plan §4 V3, §7, §12 D-7251 and B19. Require V1 baseline and U1 supplying the authoritative fleet execution-host lookup (MAP2 §cross-lane dependencies, S1664). Start on main after the prerequisites land, otherwise stack on the last named predecessor's pushed head with both proofs before seating. Separate live permission is required and bound to this ranking and canary window. V2's grant does not apply.
- Reuse the attended-alpha placement work in order: `cbc9afe77` (overflow selector), `061ab8638` (shares CPU-headroom ranking with fast checks), `dec15c277` (registry-filtered shadow). Take the existing selector and registry validation if still missing. Port the overflow call through the single legal Rust delegation line in the existing Python caller and delete its superseded selection body, as in the placement port. Each commit editing that caller requires the Python-Edit: D-7250 trailer. M2-ws §4's acquisition and CPU records establish the need to measure, not a result. Confirmed `place.rs::observe_route` currently logs a decision without the paired actual host or current Cargo occupancy.

## State and ownership

- The existing sampler produces versioned `HostReading` JSON. Add capture time, effective CPU capacity/headroom and occupied/available eligible Cargo slots from the same host's actual lease census. Require a consistent host alias and a maximum age of 60 seconds. Keep unknown fields explicit. Hard policy filters evaluate first: registry/class, health, project, checkout/base, capabilities, RAM, disk and existing capacity. For remaining writer hosts rank by greatest normalized CPU headroom, then greatest free eligible Cargo-slot fraction, then canonical host ID. A candidate with either input unknown stays unrankable for this experiment. Recommend the first with both observations. Keep existing refusal and reserve semantics for acting callers.
- The existing shadow file receives immutable tuples keyed by request ID and generation: captured readings digest, eligible hosts/refusals, actual selected host or refusal, recommendation or missing cause. One replay per attempt. Dry-run/shadow reads private inputs without reservations. During the authorized canary the existing placement owner performs reservation and release with its existing path and rechecks eligibility immediately before dispatch. Missing/stale grant, stop or restart with expired grant restores control before the next dispatch. Running work retains its existing ownership.

## Call paths

- Replay via `pg-spawnd place --json --readings FILE` and accept `--bundle DIR` for actual/recommended comparison. The writer route, remote overflow and retry use the same common admission ranking after existing policy filters. Supervisor consumes actual witnessed placement by execution-host identity. Review routes E09, E10, E11 and E18 from ENTRY continue to select and launch seats through their existing owners.

## Reuse

- Extend `rust/worker-core/src/admission/decide.rs::decide`, `rust/pg-spawnd/src/place.rs::observe_route` and `rust/pg-spawnd/src/placement_admission.rs::execute`. Use the host Cargo census from `rust/worker-core/src/cargo_pool_command.rs::busy_slots` with the pool's current class-specific slots. Fast-check routing keeps the common CPU helper from the predecessor.

## Tests

- `writer_placement_shadow_records_actual_and_recommendation` invokes the shadow and real chooser with same synthetic input and shows no duplicate reservations. `placement_replay_rejects_stale_or_noneligible_rank_winners` drives CLI with stale/unknown, exhausted/locked, mismatched host and refusal controls. `writer_canary_requires_own_grant_and_restores_control` drives route/fallback across restart and stop. Assert typed records and no change to reviewer placement.

## Acceptance

- Two matched weeks of shadow on V1 cohorts and at least 30 eligible dispatches. Feasibility requires at least 90% complete, current rank inputs, at least 20% materially different eligible recommendations, and zero hard-policy-invalid recommendations (snapshot and actual decisions are the sources). Drop if policy is violated. Sparse evidence is inconclusive. Shadow establishes feasibility.
- After approval, use a separate two-week blocked switchback at fixed writer cap, policy revision, workload and reviewer load. Require at least 20 observed placements per arm and 15% lower median Cargo acquisition wait; stop on one attributable OOM, any rise in lease timeouts, or greater than 10% p90 gate latency increase. Require green items/day at least control. Read V1 samples, confirmed OOM/timeout events and first-gate/green head receipts. Adopt only if all bounds pass, restore control otherwise, and report missingness, costs and enrollment. Verify card tests and replay with directory argument before recommending rollout.

## Non-goals

- The canary neither reimplements placement nor combines authority with the feeder cap trial.

### Command and scope handoff

The card and tree name the allowed writer paths, including regression tests carried from listed candidates. The candidate's legacy capability-registry hunk stays with S1/DUP-GATES. If the accepted S1/DUP-GATES registry has not landed, hand its owner the documented command and its entry point for the single future registry. Once deployed, use the S1 schema for registration.

Ship with: none (requires an independent canary and an authoritative fleet lookup)
