# STABILITY-W3-BUILD-CAPACITY-MEASURED-AND-CACHE-VERIFIED

- plan_source. Supplied item contract in spec batch sb6. November 27 stability plan, wave 3. SHA-256 of the supplied title 69e28d6850580b95b6b6a29193982a5e4660d7fc79ec3ec2a44e3efd43d1ac7c
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 86d18f4d2ff47d5f199b64c1440e3daa9aa4610e286331d456727d0607b9ed67
- tree SHA-256. 687f263c05220f7938c70b2580092ff68feb0d65f41ca871f6b4648ac7e0bc91
- evidence_after_deploy. Record each authorized ramp step with target occupancy and wait, duplicate work, disk and memory headroom, admitted slots and sccache request/hit deltas for native checks. Retain the chosen slot count and rationale.

## Objective

Bound build admission by measured headroom and the host profile, schedule primary-target users, and verify native checks use the installed compiler cache.

## Decision sources

At this base cargo_pool.rs::resource_slot_limit uses cores and memory, then clamps to a minimum of two. slot_limit_for treats PLANGRAPH_POOL_SLOTS as an override. slot_count retains a floor of one and configured_slot_count_for can force a second slot when an existing target is present. The new admission uses measured disk and available memory bounded by the profile. It can admit zero without headroom, including for an existing empty check slot. The pinned native_writer_cargo.rs::prepare_turn_target path already has run-owned targets. Inventory only remaining primary users rather than reverting run separation. docs/host-tools.md:50–93 documents the configured host-owned cache and existing measurement. Consolidate sibling packet 774dee0ba here. Use its shared capacity helper, policy prebuild caller, primary lease and ramp record with the native Cargo and standalone check callers below. Dispatch waits for the driver to retire the sibling packet.

## State and ownership

Capture comparable build target occupancy and duplicate command counts by run, target and committed head. Distinguish present target directories and existing holders from new admission. A leased target remains fenced while reducing the configured count or recovering disk. Release only a caller's own lease, including on cancellation and partial startup. Reuse warm targets only when measured incremental capacity for that operation exists. Observe native build/cache events by scoped sample and account for shared-server traffic. An unreadable cache statistic is unknown, with a reason.

## Call paths

- E1. Compute one admission decision in the worker-core Cargo pool capacity helper. Route native writer target allocation, CI policy prebuilds and standalone fast checks through it. Keep fast_check_target.rs net non-increasing and put queue-side decisions in fast_check_queue.rs. Return a typed unavailable/busy result before a build when available slots are zero.
- E2. Measure remaining primary use using cargo_pool_telemetry and serialize primary users with the existing lease or an approved separated target. Preserve per-run targets when they already isolate the operation.
- E3. Verify native local and selected remote check commands propagate the existing wrapper and cache settings. Sample sccache counters around comparable cold/warm check commands and report denominator and hit rate plus observed build duration.

## Reuse

Reuse existing Cargo pool lease, trim and measurement code, native run targets, and sccache service and stats. Read evidence-acquisition and profiling before the measured change. Keep transient failure classification in W1's stage owner.

The consolidated packet retains one capacity helper and the existing lease owner. Coordinate native_writer_review.rs with W1 and W4 before dispatch.

## Tests

- X1. E1, changed. cargo target cargo_pool::slot_admission_honors_disk_memory_and_profile_cap. Asserts B1's result. Cover independently binding disk, memory, profile and zero headroom, and verify a reclaim cannot touch a live leased target when slots shrink.
- X2. E2, changed. cargo target plangraph_cli::primary_target_users_respect_the_existing_lease. Asserts B2's result. Drive standalone fast-check admission against a held primary and zero headroom. Assert no early build, no reclaim of the held target and successful admission when eligible.
- X4. E2, changed. cargo target native_build_capacity::native_turn_and_prebuild_use_the_shared_primary_schedule. Asserts B2's result. New pg-spawnd integration fixture exercises normal native turns and the installed policy-prebuild entry against the same held lease.
- X3. E3, changed. cargo target sccache::native_check_preserves_configured_compiler_cache. Asserts B3's result. Drive the native check command with a controlled sccache reporting endpoint, assert the configured client is used and test reporting of hit/request deltas and unavailable measurements.

## Non-goals

A new compiler cache, blanket process sweeping and changes to claim or queue limits outside build admission are outside scope.

D-7207 keeps Python frozen. Implement behavior and tests in Rust.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-worker-core --test cargo_pool && cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --lib primary_target_users_respect_the_existing_lease && cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test sccache && cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test native_build_capacity`.

| Row | Entry point | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Cover independently binding disk, memory, profile and zero headroom, and verify a reclaim cannot touch a live leased target when slots shrink. | X1 |
| B2 | E2 | Native turns, policy prebuild and standalone fast checks honor the shared primary lease and preserve a leased target at zero headroom. | X2 X4 |
| B3 | E3 | Drive the native check command with a controlled sccache reporting endpoint, assert the configured client is used and test reporting of hit/request deltas and unavailable measurements. | X3 |

## Open questions

- What headroom and ramp stop thresholds should bind? Default: carry current per-slot resource estimates, add a zero headroom result, and review measured occupancy and failure before each next step. Option: approve different per-host measured thresholds before a ramp.
- How should remaining primary users be handled? Default: use the existing exclusive primary lease when sharing is intentional, with run targets for confirmed independent users. Option: isolate all remaining verified primary users if the measurement supports the storage cost.
- What signals isolate shared sccache traffic? Default: use a bounded, identified native-check sample with concurrent demand recorded. Option: use a separately approved idle control or per-command instrumentation.

Defaults are proposals for design approval. Dispatch waits for approval of choices that change scope or authority.

## Documentation coverage

Create one canonical fragment per numbered rule. Each fragment path in the tree is the lowercase SHA-256 of its source path followed by .map. Write the corresponding rule with one trailing newline.

1. `rust/worker-core/src/cargo_pool_capacity.rs -> docs/host-tools.md`
2. `rust/pg-spawnd/tests/native_build_capacity.rs -> docs/host-tools.md`
