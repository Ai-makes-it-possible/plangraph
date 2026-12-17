# SCCACHE-INSTALLED-AND-USED-ON-EVERY-HOST

plan_source: PLAN-pipeline-2026-12-17.v1.1.md, V4, §§2, 4, 7, 11 and 12; MAP2-plan-to-keeper.md, V4.
base commit: main 9b942c361cfe597f91bce5c4d73be8ab06c5d430; named readiness and live dependencies apply.
card SHA-256: fd2331f03cd8f1d75fbdfdcfcceca00fff98ae2f190f865108a94a51271ab0e8
tree SHA-256: 8e7e7445001254e243a2bc9c2c6a866b744ef5e0d4a806b370b66262dc76640d
evidence_after_deploy: Supply the private evidence bundle by argument, independently replay its bound inputs, and attach a scrubbed summary with data completeness and any refusals.

## Objective

Decide per host whether sccache improves isolated warm builds across worktrees using paired 10+10 trials.

## Decision sources

- Accepted plan §4 V4 and §7 and MAP2 S3695. Start from main after V1 measurements. Host policy owns the wrapper setting. Fix compatible rustc and sccache versions, profile, package, job count, base and follow-up revisions per pair. Checkout paths remain private. Compare one host at a time from the same representative edit on separate worktrees and isolated compatible Cargo targets. W3 §§1–3's isolation and shared compiler-object model are confirmed by `cargo_run_target.rs::seed` and `docs/host-tools.md:45–59`.

## State and ownership

- An attended host owner captures the one local trial only after ordinary build-resource admission. Use dedicated private cache/state distinct from shared daemon counters. Do not clear the host cache or mutate shared targets. The bundle records exact commands, target type, cache statistics deltas, source and compiler/environment digests, exit/checks and timestamps. Built-in fallback, missing wrapper, negative/external stat deltas or lost arm isolate that pair as incomplete. Existing Cargo owner releases leases on all exits. Interrupted local artifacts remain trial-scoped. The replay command reads only the trial bundle and never installs a wrapper or takes a slot.

## Call paths and reuse

- Use `plangraph setup check --component sccache`, the existing per-host wrapper path, and the same affected checks production uses. `plangraph setup sccache-trial --bundle DIR` is read-only replay. Alternate which arm runs first by pair. Each arm starts from a matched cold Cargo target, records first build, primes the intended compiler state, then measures a second worktree with a clean Cargo target. Capture warm-cache and hit rate across worktrees separately from no-op incremental build time. For each arm rebuild after a controlled source edit, assert the new behavior with the same test and compare with clean reference results. Use the existing checksummed installer in `setup_artifact.rs`, pool code and incremental policy. Preserve the existing wrapper-unavailable and explicitly set incremental handling tests.

## Tests

- `sccache_trial_pairs_worktrees_and_checks_incremental_edit` drives the setup trial command on a synthetic Cargo project using isolated worktrees and deterministic test behavior. Verify stale output fails, arm counters do not bleed and no-op Cargo work is not counted as a cache hit. `sccache_trial_replay_refuses_incomplete_pairs_and_shared_stats` drives the same replay with synthetic saved stats, invalid data and miss/hit cases. Old base lacks the paired replay.

## Acceptance

- Run 10 cache-on and 10 cache-off matched builds per host in five business days, with the first-build and follow-up correctness controls per pair. Adopt the host only if median cross-worktree warm build wall time improves at least 15%, eligible compiler-request hit rate is at least 50%, median first-build wall time grows at most 5%, p90 first-build time grows at most 10% and zero incremental output/test differences or new build failures. Take wall time from matched command intervals, hits and misses from dedicated `sccache --show-stats` deltas, correctness from repeated production tests and clean-reference runs. Drop on harm or absent benefit with complete data. Inconclusive on fewer than 10 complete pairs or invalid isolation, preserving existing wrapper policy. The card tests and independently replayed scrubbed host summaries both gate acceptance.

## Non-goals

- Per-host conclusions preserve target isolation, existing host installation ownership and rollout scope.

### Command and scope handoff

The card and tree name the allowed writer paths, including regression tests carried from listed candidates. If the accepted S1/DUP-GATES registry has not landed, hand its owner the documented command and its entry point for the single future registry. Once deployed, use the S1 schema for registration.

Ship with: none (per-host cache trial uses setup and compiler-wrapper controls)
