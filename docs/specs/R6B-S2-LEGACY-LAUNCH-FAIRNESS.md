# R6B-S2-LEGACY-LAUNCH-FAIRNESS

- plan_source. Supplied keeper contract, as recorded in this item's reviewed batch draft. SHA-256 23e330d9238204ed9b75d51ed9e61a0c00f1de2f50589e0b45c628902f1117e3
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 94cac2c5ebd8289220a2834f0f02fd715148a4ed5d6f8bfa06f49236838e7545
- tree SHA-256. 36d2e958191409ba7f9b3cd84e5a9349772e10ac40f67a64843c2f28547e8d4e
- evidence_after_deploy. No deployment in this slice. PLACEMENT-R6B-SPAWND-ADMISSION owns the scoped production canary.

## Objective

Route enabled legacy launches through pg-spawnd admission and preserve fairness across request sizes and roles.

## Decision sources

The full accepted one-door plan note and the R6B-S1 admission dependency are required before dispatch. `src/plangraph/spawner/runner.py:488` is the existing process factory call. The reviewed base has no launch bridge or switch. `docs/specs/LE-CODE-NAVIGATION-DONE-ITEMS-NEVER-REACHED-THE-WRITER-HOSTS.md:33` assigns the sole compatibility entry to the pre-render seam and A4's checked start.

## State and ownership

The planned bridge owner supplies one pre-render compatibility entry and retains its old disabled-mode path. Rust reads the rollout setting, default off, as part of that shared entry contract. The enabled receipt binds request and attempt identity to durable daemon admission. A refused or ambiguous grant launches nothing. Release capacity through the existing supervisor on failure, cancellation or exit. The landed daemon slot binding supplies ownership proof.

## Call paths

The legacy call path begins at `src/plangraph/spawner/runner.py::SpawnerRunner.spawn` via `src/plangraph/spawner/seat_spawn.py::_launch_leg` and `src/plangraph/spawner/service.py::_continue_writer`. A4 owns the Runner call and checked-start process boundary. This card owns the daemon-side admission operation through `rust/pg-spawnd/src/spawn.rs` and the worker-core supervisor. Bind the new Rust-side flag and receipt protocol to A4 before dispatch. Keep this card off all Python files.

## Reuse

Reuse `rust/worker-core/src/run/supervisor.rs::Supervisor::start` and the durable queue and reservation in `rust/worker-core/src/run/slot_bind.rs`. Use the R6B-S1 whole FIFO rule when the approved large request is a group, and apply the authorized role ceiling in the same grant. Model the integration launch capture on `rust/pg-spawnd/tests/review_probe_path.rs:60` and its instrumented runner. The new Rust fixture must go through the installed legacy entry instead of substituting a direct Rust route call.

## Entry points

- E1. Instrumented legacy CLI launch through admitted Rust bridge.
- E2. Instrumented legacy CLI with the Rust rollout switch off.
- E3. Supervisor grant of a large FIFO request.
- E4. Supervisor capacity grant across competing roles.

## Tests

The entry marker `changed` identifies an acceptance change in the spec renderer. The tree labels the corresponding test implementation as new.

- X1. E1, changed. cargo target legacy_launch_admission::legacy_launch_requires_daemon_grant. Asserts B1's observable result. File `rust/pg-spawnd/tests/legacy_launch_admission.rs`.

- X2. E2, changed. cargo target legacy_launch_admission::legacy_launch_bridge_off_matches_existing_behavior. Asserts B2's observable result. File `rust/pg-spawnd/tests/legacy_launch_admission.rs`.

- X3. E3, changed. cargo target pg_worker_core::run::supervisor::admission_tests::large_legacy_request_survives_small_arrivals. Asserts B3's observable result. File `rust/worker-core/src/run/supervisor_admission_tests.rs`.

- X4. E4, changed. cargo target pg_worker_core::run::supervisor::admission_tests::one_legacy_role_cannot_take_all_host_slots. Asserts B4's observable result. File `rust/worker-core/src/run/supervisor_admission_tests.rs`.

## Non-goals

A4 and the navigation item own the sole pre-render compatibility call, `runs.rs` launch adaptation and their documentation. This item owns daemon admission, fairness and integration checks. Production rollout stays with PLACEMENT-R6B-SPAWND-ADMISSION.

## Acceptance

Require all four Rust cases against the bridge supplied by the prerequisite. A test that cannot import and run the legacy entry fails. The fixture never calls a real harness.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Drive the genuine legacy CLI through SpawnerRunner.spawn from the Rust integration test using the existing Python executable and PYTHONPATH. Use a Rust fixture harness that appends one marker to a temporary launch ledger. With the bridge enabled assert zero markers on refusal or ambiguous response and one supervised marker after a durable grant, including a duplicate request. | X1 |
| B2 | E2 | Run the same legacy CLI with the rollout switch absent and then explicitly off. Assert one marker in each run, the original exit result and zero requests at the instrumented daemon fixture. | X2 |
| B3 | E3 | Hold partial capacity, stream small requests and release it deterministically. The large FIFO request launches once when the chosen policy permits. | X3 |
| B4 | E4 | Wait one role behind another, enforce the approved cap and assert exactly-once release after cancellation and retry. | X4 |

Run the card's `check_cmd` from the repository root. Every named test must report its own passing result. A missing, filtered or ignored test fails the command.

## Questions

- Q1. Resolve the accepted one-door note and A4 bridge protocol before dispatch. Default. Bind to the shared Rust configuration and checked-start contract. Option. Obtain an approved consolidated Rust cutover brief.
- Q2. Which fairness cost does the accepted plan specify? Default. Use the R6B-S1 group FIFO and configured role ceiling. Option. Choose an explicitly approved weighted request policy.
