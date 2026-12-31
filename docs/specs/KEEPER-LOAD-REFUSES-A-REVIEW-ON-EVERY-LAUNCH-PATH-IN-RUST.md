# KEEPER-LOAD-REFUSES-A-REVIEW-ON-EVERY-LAUNCH-PATH-IN-RUST

- plan_source. Supplied item plangraph:KEEPER-LOAD-REFUSES-A-REVIEW-ON-EVERY-LAUNCH-PATH-IN-RUST, priority 8, review tier high. SHA-256 2364cb93ed0f1066fccfbc6c395e310f60cd7e345ee8d81b6f39484d09584af7 of the Markdown from Objective through Open questions.
- base commit. 36a2a4fd6ea058e297043422407a084dab7cc8c3
- card SHA-256. c047d46226d0f7fd104f4615833253f7bf94a772def21816ab1947c527cb7a0f
- tree SHA-256. dc935a04bbe394e07791273674102a9f0178899d85bb4a5cfc281b48b762ad78
- evidence_after_deploy. After prerequisite and implementation land with green CI and independent review, retain authorized host-profile and launch exposure evidence after rollout.

## Objective

Review, checkout and native Codex launch paths share one Rust phase and Keeper-load admission decision.

## Decision sources

`seat_spawn.py::admit` calls `overflow.py::worker_host_refusal` for the target before launching. `worker_host.rs` owns published phase, `host_policy.rs::named_spawn_refusal` owns a separate placement exception, and `host_tools.rs::execute` handles native host verbs. The prerequisite load policy and its fixtures are from review-1254.

Neither the recorded base nor fetched main 43b11372 contains `keeper_load.rs` or `review_keeper_placement.rs`. Main adds native launch claim fencing; insert the common admission decision before that fence takes a claim.

## State and ownership

For the named host, preserve existing phase-first refusal including phase-only legacy JSON, a complete Rust State document, missing state, malformed state and noncanonical but previously representable basenames. Reject unsafe names before path resolution. Consume complete State through worker-core and use a phase-only compatibility read only for old shape. Resolve the explicit state root using `state.rs::resolve_state`; resolve exact target profile from hosts.json. In a valid registry a Keeper host above its configured per-core bound (default 0.8) refuses and lists eligible hosts with room. Missing or invalid Keeper load returns `keeper_load_unknown`. Worker hosts and absent hosts.json preserve phase-only behavior. Malformed configured registry or native transport failure refuses distinctly.

## Call paths

Add `pg-spawnd host launch-admission --state PATH --host NAME` and update HOST_USAGE. Return one JSON null or refusal string for successfully evaluated policy. Use a single Rust bridge owned at the existing `overflow.worker_host_refusal` symbol so all callers keep their name/state arguments, including `apply_worker_refusals` and remote fallback. Prefer a native embedded binding installed before imported admission modules run, deleting the Python policy and retaining at most its one-line Rust delegation if necessary. Keep `run_refusal.py::named_spawn_refusal` separate. The Rust bridge resolves the binary/target context, performs typed decoding if a process bridge is used, maps failures to refusal, and makes one call per admission target.

- E1. Native host decision and normal review, checkout and native-Codex callers through legacy admission.

## Reuse

Reuse the prerequisite worker-core load measurement, phase publication and native launcher. Review r1 2: rejected adding a Python test file. `AGENTS.md` freezes Python tests, while Rust `tests/host_tools.rs` already drives child binaries; a Rust external test can exercise the Python adapter via a recording fixture entry point.

## Tests

- X1. E1, changed. cargo target host_tools::native_admission_consults_target_profile_without_service_environment. Asserts B1's observable result. Extend the Rust target to launch each actual admission path against a recording fake decision provider and fixture profiles. Assert one call with explicit state and exact host, overload with alternative, unknown load, worker/absent registry pass, phase-only and full-state refusals, and bridge failure. A successful control reaches the launch stub without real spawn.

Use the card command in the implementation checkout. Record the selected test count, red on the base, and green on the implementation. Offline fixtures use synthetic inputs.

## Non-goals

Placement-exception and lane claim authorization policies stay at their existing boundaries.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | All three launch paths refuse overload or unknown load with the promised reason and preserve normal worker/registry compatibility. | X1 |

## Dispatch prerequisites

- Held at dispatch true

## Open questions

Release the hold after review-1254 lands and the orchestrator pins its load API, service wiring and the approved adapter boundary. The cited out-of-clone patch is unavailable. Options are use the landed Rust path plus one permitted delegation, or hold if a separate Python adapter edit is required. Default hold.
