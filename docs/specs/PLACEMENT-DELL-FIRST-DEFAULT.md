# PLACEMENT-DELL-FIRST-DEFAULT

plan_source: Supplied item contract for plangraph:PLACEMENT-DELL-FIRST-DEFAULT, batch sb11-1102
base commit: 38e38aaee
card SHA-256: dc999c6ac0de5a17de3c9489e56f55867272dcbe28999c77e652b0f088cef7f7
tree SHA-256: 48a3e3f6ecf9d1f108a799d39c863d6224ca15d1bfe26cfc358a85bcfb319120
evidence_after_deploy: Under the host owner's scope, use a real unnamed launch from the shared coding host with the designated Dell worker above its floor. Attach its target run record, the route reason and a controlled below-floor refusal. Obtain two reviewer families and green CI.

## Objective

Select and record a RAM-admitted default host on session and spawn routes.

## Decision sources

D-5528 supplies a mandatory post-reservation MemAvailable minimum of 3,000,000,000 bytes. Convert a finite nonnegative configured GiB value to the smallest whole-byte floor at or above `GiB × 2^30`. Integer GiB values convert exactly. Fractional values round up once, at the byte boundary. Reject invalid or overflowing values. Read Linux MemAvailable and Windows free-memory kB in units of 1024 bytes and convert with checked multiplication. Compare the remaining bytes directly and admit equality. A missing session floor uses the common minimum. Convert already-resolved MiB floors and reservations with the same checked byte arithmetic before comparing. This minimum replaces the local 2 GiB fallback and any lower per-host floor in the session selectors. A higher configured floor continues to narrow eligibility. For a route already governed by host Caps or the placement resolver, use the larger of the common minimum and that route's resolved floor. The 6144 MiB placement-rule default retains its existing scope and the 3000 MiB alarm remains diagnostic. Update the explanation in `docs/placement-rules.md:269` alongside the selector changes. Swap counters stay diagnostic. `rust/pg-spawnd/src/session/placement.rs:62`.

An unnamed L1-dispatched launch selects the policy-designated Dell worker whenever that worker admits. This priority takes precedence over the general headroom comparison. For every other unnamed selection, compare surplus above the effective floor across all eligible hosts, then break ties in stable policy order. Preserve last-resort eligibility and explicit or saved-target validation.

## State and ownership

The origin owns the selection decision. Record requested and selected host, observed headroom, and structured skip/refusal reasons in existing route or launch evidence. A route preview owns no reservation. A real launch rechecks admission at the receiving host before process creation. When all hosts fail, return the named failure for each checked host and start nothing.

## Call paths

E1. Route the Rust session command and the exported legacy host selector through the same scan, so the compatibility caller receives the same refusal (`rust/pg-spawnd/src/session/mod.rs::legacy_host`). Preserve saved target and SSH handoff on respawn.
E2. Attach chosen host and reason to route output and use the same decision for the real spawn. Route compatibility overflow through the native placement decision with one Rust call replacing the displaced Python selection. Keep disk, repository and readiness inputs to the decision, and serialize the reason from the same admitted choice. Share the policy core through `rust/worker-core/src/package_placement.rs::choose`. `rust/pg-spawnd/src/placement.rs::route`, `rust/pg-spawnd/src/place.rs`, `src/plangraph/spawner/overflow.py::memory_refusal`.

## Reuse

Use the existing host registry, target classification, local and remote memory readers and decision log. Keep worktree, disk and capacity checks in their existing owners.

## Tests

- **E1**, new test in a changed file, `rust/pg-spawnd/tests/fleet_launch_parity.rs`, `unnamed_session_selects_best_admitted_host` drives the default and explicit host paths with a disposable SSH target. Compare a higher-headroom alternate against the eligible Dell default, then lower the Dell reading below the threshold. Use the nearest probe readings on either side of the common minimum and assert a refusal with no process created.
- **E2**, new test in a changed file, `rust/pg-spawnd/tests/placement_tools.rs`, `route_reports_selected_host_and_memory_refusal` drives the route tool and placed spawn against the same readings.

- **E3**, changed test in a changed file, `rust/pg-spawnd/src/session/tests.rs`, `legacy_fallback_compares_byte_floors_and_refuses_without_headroom` drives the existing fallback case at `rust/pg-spawnd/src/session/tests.rs:202`, renamed for the new contract. Verify single-byte rounding on a fractional GiB floor, exact threshold equality, one byte below, higher configured floors, overflow or unreadable inputs, and refusal when all hosts fail.

Update the existing fleet-launch fixtures in `rust/pg-spawnd/tests/fleet_launch/remote.rs:119`, `rust/pg-spawnd/tests/fleet_launch/restart.rs:246` and `rust/pg-spawnd/tests/fleet_launch/resume.rs:23`. Give SSH, restart and resume success paths admitting readings, including the additional restart-policy fixture at `rust/pg-spawnd/tests/fleet_launch/restart.rs:397`. Preserve the existing transport, interrupted SSH, target identity and refusal assertions. Check lower-floor and missing-reading cases separately, with a named refusal and zero starts where no candidate admits. Replace the old successful all-hosts-below-floor fallback expectation at `rust/pg-spawnd/src/session/tests.rs:227`.

## Non-goals

This slice owns the RAM selection and decision evidence. The R6B launch barrier, R9 fleet swap and R11 planner migration have separate acceptance.

Document this cut in `docs/spawner/RAM-DEFAULT.md`. The spawner area fragment covers the mapped reference within its line cap.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test fleet_launch_parity --test placement_tools && cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --lib session::tests` and the card smoke checks. Verify every listed E-row runs at its named target. Register the named fixture in the fleet-launch target's custom list/dispatch protocol. The smoke check requires both its exact listed name and the success line from its exact filtered run. Attach green CI and the item's required independent review.
