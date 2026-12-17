# SCCACHE-INSTALLED-AND-USED-ON-EVERY-HOST

plan_source: PLAN-pipeline-2026-12-17.v1.1.md, V4, §§2, 4, 7, 11 and 12; MAP2-plan-to-keeper.md, V4.
base commit: main 9b942c361cfe597f91bce5c4d73be8ab06c5d430; named readiness and live dependencies apply.
card SHA-256: 58bc259f0a30acefb0297d0cfb5aef09918546d4ed7fc0e46c4303505fb84e3e
tree SHA-256: 4ab3bb3979fbf31bff18eef6aefa59d4807796ffd6119df5ddc683db206a7d43
evidence_after_deploy: Supply the private evidence bundle by argument, independently replay its bound inputs, and attach a scrubbed summary with data completeness and any refusals.

## Objective

Decide per host whether sccache improves isolated warm builds across worktrees using paired 10+10 trials.

## Decision sources

- Accepted plan §4 V4 and §7 and MAP2 S3695. Start from main after V1 measurements. Host policy owns the wrapper setting. Fix compatible rustc and sccache versions, profile, package, job count, base and follow-up revisions per pair. Checkout paths remain private. Compare one host at a time from the same representative edit on separate worktrees and isolated compatible Cargo targets. W3 §§1–3's isolation and shared compiler-object model are confirmed by `cargo_run_target.rs::seed` and `docs/host-tools.md:45–59`.

## State and ownership

- The attended host owner starts each pair after ordinary build-resource admission. Resolve the production build environment first via `host_ready.py::_cargo_cache_env`: lines 94–110 discover sccache and overwrite its cache directory. Capture the effective Cargo argv, cwd, executable identities and allowlisted environment privately. From that resolved command use the Rust setup trial capture to build the final per-arm invocation directly, without running wrapper discovery again. Neutralize repo, user and nested Cargo wrapper settings for both arms. In the on arm set the verified sccache binary as the only wrapper and a fresh private cache directory and unique daemon endpoint for that pair. Start that daemon and record PID/start identity, endpoint and cache-root digest. Use the same on-arm daemon for its cross-worktree warm step, then stop only that daemon. In the off arm require empty effective `RUSTC_WRAPPER` and `RUSTC_WORKSPACE_WRAPPER`, no configured wrapper and direct rustc execution verified by the fixture's compiler-invocation receipt. Validate the final launch environment, daemon and actual compiler path after resolution on both arms.
- The capture records pair/arm identity, host, per-arm target digest, compiler/executable and effective-env digests, daemon/cache identity or direct-rustc witness, command intervals and outcomes, initial/final daemon counters and clean-reference test results. Reject shared or repeated daemon/cache identity across pairs, on/off contamination, external or negative stat deltas, indeterminate wrapper routing and missing controls. Existing Cargo owner releases leases on all exits. Interrupted local artifacts remain trial-scoped. The replay command reads only the trial bundle and never installs a wrapper or takes a slot.

## Call paths and reuse

- Use `plangraph setup check --component sccache` and the existing per-host wrapper path. Add the attended capture to `plangraph setup sccache-trial --capture DIR`, using the fully resolved build invocation supplied by the attended owner in the private capture manifest. `plangraph setup sccache-trial --bundle DIR` replays without builds. Alternate arm order by pair. Each arm starts from a matched cold Cargo target, records first build, primes the intended compiler state, then measures a second worktree with a clean Cargo target. Capture warm-cache and hit rate across worktrees separately from no-op incremental build time. For each arm rebuild after a controlled source edit, assert new behavior through the same test and compare with clean reference results. Use the existing checksummed installer in `setup_artifact.rs`, pool code and incremental policy.

## Tests

- `sccache_trial_pairs_worktrees_and_checks_incremental_edit` drives the setup capture and replay with synthetic worktrees and a recording compiler. Verify stale output fails, off-arm compiler calls reach rustc directly after production-like wrapper auto-discovery, isolated daemon counters do not bleed and no-op Cargo work is excluded from hits. `sccache_trial_replay_refuses_incomplete_pairs_and_shared_stats` drives saved replay with a shared default cache or shared daemon, invalid stats and miss/hit cases. Run the existing Linux binary control `native_writer_host::tests::policy_gate::native_class_search_uses_the_pinned_range_under_the_policy_lease` once and require it to execute (`native_writer_host_tests.rs:823–824`, `native_writer_policy_tests.rs:59`). That control already passes. The capture and replay assertions fail on the base.

## Acceptance

- Run 10 cache-on and 10 cache-off matched builds per host in five business days, with the first-build and follow-up correctness controls per pair. Adopt the host only if median cross-worktree warm build wall time improves at least 15%, eligible compiler-request hit rate is at least 50%, median first-build wall time grows at most 5%, p90 first-build time grows at most 10% and zero incremental output/test differences or new build failures. Take wall time from matched command intervals, hits and misses from dedicated `sccache --show-stats` deltas, correctness from repeated production tests and clean-reference runs. Drop on harm or absent benefit with complete data. Inconclusive on fewer than 10 complete pairs or invalid isolation, preserving existing wrapper policy. The card tests and independently replayed scrubbed host summaries both gate acceptance.

## Non-goals

- Per-host conclusions preserve target isolation, existing host installation ownership and rollout scope.

### Command and scope handoff

The card and tree name the allowed writer paths, including regression tests carried from listed candidates. If the accepted S1/DUP-GATES registry has not landed, hand its owner the documented command and its entry point for the single future registry. Once deployed, use the S1 schema for registration.

Ship with: none (per-host cache trial uses setup and compiler-wrapper controls)
