# STABILITY-W3-BUILD-CAPACITY-MEASURED-AND-CACHE-VERIFIED

- plan_source. Supplied item contract in spec batch sb6. November 27 stability plan, wave 3. SHA-256 of the supplied title 69e28d6850580b95b6b6a29193982a5e4660d7fc79ec3ec2a44e3efd43d1ac7c
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. c21021a9b38d46d05e89254cbeb1532639b2e05f83f163139e0b3a8dcb9ed055
- tree SHA-256. 18c75709e03f134e0d9c67b614fa4267a07131d0aff1bb88238725c1129235bc
- evidence_after_deploy. Record each authorized ramp step with target occupancy and wait, duplicate work, disk and memory headroom, admitted slots and sccache request/hit deltas for native checks. Retain the chosen slot count and rationale.

## Objective

Bound build admission by measured headroom and the host profile, schedule primary-target users, and verify native checks use the installed compiler cache.

## Decision sources

At this base cargo_pool.rs::resource_slot_limit uses cores and memory, then clamps to a minimum of two. slot_limit_for treats PLANGRAPH_POOL_SLOTS as an override. slot_count retains a floor of one and configured_slot_count_for can force a second slot when an existing target is present. The new admission uses measured disk and available memory bounded by the profile. It can admit zero without headroom, including for an existing empty check slot. The pinned native_writer_cargo.rs::prepare_turn_target path already has run-owned targets. Inventory only remaining primary users rather than reverting run separation. docs/host-tools.md:50–93 documents the configured host-owned cache and existing measurement.

## State and ownership

Capture comparable build target occupancy and duplicate command counts by run, target and committed head. Distinguish present target directories and existing holders from new admission. A leased target remains fenced while reducing the configured count or recovering disk. Release only a caller's own lease, including on cancellation and partial startup. Reuse warm targets only when measured incremental capacity for that operation exists. Observe native build/cache events by scoped sample and account for shared-server traffic. An unreadable cache statistic is unknown, with a reason.

## Call paths

- E1. Compute the admission decision in worker-core cargo_pool and use it consistently during native writer target allocation, native lints/policy checks and standalone fast checks. Return a typed unavailable/busy result before a build when available slots are zero.
- E2. Measure remaining primary use using cargo_pool_telemetry and serialize primary users with the existing lease or an approved separated target. Preserve per-run targets when they already isolate the operation.
- E3. Verify native local and selected remote check commands propagate the existing wrapper and cache settings. Sample sccache counters around comparable cold/warm check commands and report denominator and hit rate plus observed build duration.

## Reuse

Reuse existing Cargo pool lease, trim and measurement code, native run targets, and sccache service and stats. Read evidence-acquisition and profiling before the measured change. Keep transient failure classification in W1's stage owner.

## Tests

- X1. E1, changed. cargo target cargo_pool::slot_admission_honors_disk_memory_and_profile_cap. Asserts B1's result. Cover independently binding disk, memory, profile and zero headroom, and verify a reclaim cannot touch a live leased target when slots shrink.
- X2. E2, changed. cargo target plangraph_cli::primary_target_users_respect_the_existing_lease. Asserts B2's result. Drive native target selection and standalone fast-check admission against a held primary and zero headroom. Assert no early build, no reclaim of the held target and successful admission when eligible.
- X3. E3, changed. cargo target sccache::native_check_preserves_configured_compiler_cache. Asserts B3's result. Drive the native check command with a controlled sccache reporting endpoint, assert the configured client is used and test reporting of hit/request deltas and unavailable measurements.

## Non-goals

A new compiler cache, blanket process sweeping and changes to claim or queue limits outside build admission are outside scope.

Use Rust for behavior and tests. Apply D-7207 and use the D-7358 owner valve only to unblock a merge, limited to at most 10 changed Python lines per PR for deletions and one-line Rust calls.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-worker-core --test cargo_pool && cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --lib primary_target_users_respect_the_existing_lease && cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test sccache`.

| Row | Entry point | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Cover independently binding disk, memory, profile and zero headroom, and verify a reclaim cannot touch a live leased target when slots shrink. | X1 |
| B2 | E2 | Drive native target selection and standalone fast-check admission against a held primary and zero headroom. Assert no early build, no reclaim of the held target and successful admission when eligible. | X2 |
| B3 | E3 | Drive the native check command with a controlled sccache reporting endpoint, assert the configured client is used and test reporting of hit/request deltas and unavailable measurements. | X3 |

## Open questions

- What headroom and ramp stop thresholds should bind? Default: carry current per-slot resource estimates, add a zero headroom result, and review measured occupancy and failure before each next step. Option: approve different per-host measured thresholds before a ramp.
- How should remaining primary users be handled? Default: use the existing exclusive primary lease when sharing is intentional, with run targets for confirmed independent users. Option: isolate all remaining verified primary users if the measurement supports the storage cost.
- What signals isolate shared sccache traffic? Default: use a bounded, identified native-check sample with concurrent demand recorded. Option: use a separately approved idle control or per-command instrumentation.

Defaults are proposals for design approval. Dispatch waits for approval of choices that change scope or authority.
