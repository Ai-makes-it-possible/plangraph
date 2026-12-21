# LE-CODING-VM-DISK-FULL-FROM-LANE-AND-REVIEW-CARGO-TARGETS

- plan_source. Supplied keeper digest for `plangraph:LE-CODING-VM-DISK-FULL-FROM-LANE-AND-REVIEW-CARGO-TARGETS`.
- base commit. `38e38aaee`.
- card SHA-256. 58d07383666d3d93d7ba3cb92dc6cba3fa61c0954fb1ea10182d605822789078
- tree SHA-256. 9f2e71a519fa38cd561c794feacf7077d05c663c2b296a608aad8f72f98c5d69
- evidence_after_deploy. On the authorized worker canary, record one ordinary workday of free space on the affected filesystem, redirect/refusal counts, private target accounting and any stop receipt. Compare the minimum with 30 GiB.

## Objective

Apply a configured disk admission floor to Rust-building runs and stop the verified fastest-growing build at the hard floor.

## Decision sources

D-6954 and D-6959 explain the historical load and private targets. D-6967 retains load-balanced placement. Use the item’s 30 GiB admission floor and 3 GiB hard floor on the configured worker profile. Read the measured device for the admitted worktree and Cargo mounts. The cold-private-target placement spec owns creation and ordinary reclaim. This item extends accounting and pressure control. There is a supervisor cancellation path in `rust/pg-spawnd/src/jobs.rs::cancel_run` and `rust/worker-core/src/run/supervisor.rs::cancel`, with owner forwarding in `rust/pg-spawnd/src/placement.rs::owner_control`. Hygiene has no caller to it on the base. Add that caller and an identity-checked pressure request in this scope.

## State and ownership

Charge targets by device and canonical path, counting shared allocations once. Compare bounded growth samples and select a uniquely attributable active build. The hygiene caller sends run ID, device, target pin and observed supervisor instance to the local daemon over its same-user control transport. The daemon revalidates run generation, group ownership and active build/target identity under the cancellation guard. It can refuse a stale or unknown observation and never signals an arbitrary PID. If a shared target’s growth cannot be attributed uniquely, record the ambiguity and leave normal cleanup eligible. The owner records one bounded cancellation receipt for repeat ticks or a dead/reused process.

## Call paths

E1. Apply the profile floor at ordinary Rust implement/review admission and allow the placement caller to try another worker. Retain immediate child-side checking. B1. The hygiene service samples aggregate pressure and active allocation growth. X1. Route a typed local-only disk-pressure stop through the native daemon dispatch to the owner gate in `rust/pg-spawnd/src/jobs.rs::cancel_run`. Add a worker-core client for this restricted local call and its structured receipt. Revalidate the selector and pass the valid run to existing cancellation and escalation. Use the same double-check before handing off a native-writer stop. Report the chosen run and outcome, then remeasure the device.

## Reuse

Reuse mounted-space sampling, the hygiene inventory and run-target pins. Reuse the existing local same-UID transport (`rust/pg-spawnd/src/transport_unix.rs:120`), native/ordinary cancellation paths and existing reason codes. Call the new worker-core client through a public function; it never imports private pg-spawnd code.

## Tests

- E1 · new · `rust/pg-spawnd/tests/disk_pressure_admission.rs` · `rust_build_admission_redirects_below_profile_floor`. Use fixture worker mount samples immediately below and at the floor for both roles. Assert refusal with mount detail and placement on another eligible worker.
- B1 · new · `rust/worker-core/src/bin/pg_disk_hygiene/build_pressure.rs` · `allocated_disk_counts_live_private_and_shared_targets_once`. Drive hygiene with two distinct private allocations and shared alias paths and verify aggregate charge and private over-cap output.
- X1 · new · `rust/worker-core/src/bin/pg_disk_hygiene/build_pressure.rs` · `hard_disk_floor_stops_the_verified_fastest_build_once`. Fixture two growth intervals and fake supervisor control. Check chosen run, duplicate tick behavior and refusal on identity change or ambiguous attribution.
- X2 · new · `rust/pg-spawnd/tests/disk_pressure_control.rs` · `pressure_stop_revalidates_and_reaches_run_owner`. Send a pressure request over the daemon's local control entry. Assert supervisor cancellation on exactly matching active ownership and verify stale and nonlocal targets are refused without cancelling.

## Non-goals

Keep Cargo target isolation and idle-reclaim policies. The emergency path applies to verified builds only.

## Acceptance

Run the card check. The pressure selection fixture is paired with a native daemon test for real cancellation dispatch and refusal on owner-generation mismatch. Keep production changes out of the oversized hygiene entry file except for a module declaration and the call.

Update mapped reference docs and the capability entry, and add the item changelog fragment. Map new source in `docs-map.d/<fragment>.map`.
