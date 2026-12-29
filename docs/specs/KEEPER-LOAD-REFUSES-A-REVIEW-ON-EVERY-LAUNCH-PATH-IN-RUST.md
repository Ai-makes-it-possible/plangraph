# KEEPER-LOAD-REFUSES-A-REVIEW-ON-EVERY-LAUNCH-PATH-IN-RUST

- plan_source. Supplied item plangraph:KEEPER-LOAD-REFUSES-A-REVIEW-ON-EVERY-LAUNCH-PATH-IN-RUST, priority 8, review tier high. SHA-256 4fab29b8cb2a1183436f14cbf776077edc489f2cd052dee2d7cb196cdd38f504 of the Markdown from Objective through Open questions.
- base commit. 36a2a4fd6ea058e297043422407a084dab7cc8c3
- card SHA-256. a3070aabac8e9826182308f8f995df08003978d0129f46e04d6f3c9a9b452189
- tree SHA-256. 20b8e9f55575395c4c8b63029a361d3ce01a45f8c0f7674dd75f2e2dde5a2f76
- evidence_after_deploy. Verify an ordinary worker admission and a refusal after the native command and compatibility caller ship together.

## Objective

Native worker phase admission becomes the shared decision behind the remaining legacy launch door.

## Decision sources

`overflow.py::worker_host_refusal` reimplements the worker phase rule. The existing Rust owner is `worker_host.rs::placement_refusal`. The supplied keeper-load implementation and review_keeper_placement target are absent from this main. First land shared native phase admission so the same door can consume the load rule when it reaches main.

## State and ownership

Keep the state root and host name explicit. Return one JSON nullable refusal string and preserve absence of state, ready, unreachable, rejoining, invalid names and unreadable state semantics. An unavailable decision command fails admission with a clear compatibility reason. Pair the compatibility caller and native command in the same release.

## Call paths

Extend `host_tools.rs::execute` with a worker-host admission command. Replace the phase read and branch block of `overflow.py::worker_host_refusal` with one expression invoking the Rust command and decoding its JSON result. Retain the existing empty-name check, state resolution, imports and exception mapping. Keep any existing local helper dependencies within the one-line replacement rule. This adapter remains the one entry used by `seat_spawn.py::admit`, candidate filtering, and direct overflow launch.

- E1. pg-spawnd host command and the existing compatibility bridge using fixture host state.

## Reuse

Call `pg_worker_core::worker_host::placement_refusal` and use the installed binary discovery contract already used by `src/plangraph/spawner/run_refusal.py::named_spawn_refusal`. Map a nonzero helper exit through the existing error path. Preserve the current Rust placement admission call sites.

## Tests

- X1. E1, changed. cargo target host_tools::native_admission_consults_target_profile_without_service_environment. Asserts B1's observable result. A rejoining or unreadable phase refuses through the shared adapter, and ready or absent phase permits legacy placement. The fixture observes exactly one native worker phase decision per query.

## Non-goals

Proposed follow-up KEEPER-LOAD-SHARED-ADMISSION-CUTOVER adds the load decision to this door after the named precursor is on main, then covers review, checkout and native-Codex launch enforcement. Full adapter removal belongs to SPAWNER-ADMISSION-RUST.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A rejoining or unreadable phase refuses through the shared adapter, and ready or absent phase permits legacy placement. The fixture observes exactly one native worker phase decision per query. | X1 |

Mechanical check runs the exact existing cases listed in the card. Extend the changed cases before implementation and record their failing and passing results.

## Dispatch prerequisites

- Held at dispatch false

## Open questions

None.
