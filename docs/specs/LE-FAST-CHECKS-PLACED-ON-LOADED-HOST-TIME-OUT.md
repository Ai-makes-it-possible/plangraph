# LE-FAST-CHECKS-PLACED-ON-LOADED-HOST-TIME-OUT

- plan_source. Keeper item `plangraph:LE-FAST-CHECKS-PLACED-ON-LOADED-HOST-TIME-OUT`, supplied spa-1090 item digest.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `5322dc395e64f398c0114657201ce7a42a9d5127d52922e7d65c40a0dec11d19`.
- tree SHA-256. `bf74d99acb7c5d2b83504e85f71c04080849f4cf61deb5e1b51ca932a1af72e8`.
- evidence_after_deploy. On the authorized work-host canary record admission and timeout samples, applicable threshold, identical head across attempts, busy disposition and alternate host result. Record a genuine test failure control and compare busy timeouts with the pinned baseline.

## Objective

Classify a contention-bound affected-test timeout with the same CPU admission threshold used to place and retry the check.

## Decision sources

- The digest records load 28 on 32 cores with 107 GB free and two 240-second timeouts, followed by reruns on an idle host. D-7158 and the partial landings named in the digest already added load-based placement and retry. Router rule 3.115 (D-7070) governs eligible work hosts. Keep the checked-in host profile and the worker-core default as authority, with equality counted as busy (`rust/plangraph-cli/src/fast_check_fleet.rs::candidate`, `rust/worker-core/src/host_profile.rs::placement_cpu_threshold`, `rust/worker-core/src/host_probe.rs:8`). The example 0.7 was a proposal. The base classifies timeouts at a separate fixed 0.7 even though placement uses the configured threshold (`rust/plangraph-cli/src/fast_check_dispatch.rs::host_busy_timeout`).
- A direct check without an explicit threshold reads `plangraph/hosts.json` under nonempty `XDG_CONFIG_HOME` or the user's `.config` directory, following `rust/worker-core/src/cargo_build_profile.rs::BuildConfig::local`. Load it through `HostRegistry::load` and use the canonical `self_host().id`. Like fleet placement, resolve the profile from that host's registered plangraph checkout, or from the current checkout when the registry has no plangraph repo entry. Use `DEFAULT_CPU_LOAD_THRESHOLD` if there is no usable config directory or registry, or if the profile has no valid threshold. A failed registry read may be reported once with the check diagnostics. Do not derive a host ID from the candidate checkout, a shell hostname or a route alias (`rust/worker-core/src/hosts.rs::HostRegistry::self_host`, `rust/plangraph-cli/src/fast_check_fleet.rs::candidates`).
- A retryable affected-test timeout is a completed runner outcome containing only the existing affected-test timeout rows, with a fresh known load at or above that attempt's effective placement threshold. Keep missing/invalid load, active test failure, mixed red rows, setup errors and interrupted transport out of this timeout conversion. Preserve the independent structured preparation-busy and queue dispositions (`rust/plangraph-cli/src/fast_checks.rs:715–735`, `rust/plangraph-cli/src/fast_check_dispatch.rs::classify`, `rust/plangraph-cli/src/fast_check_readiness.rs::preparation_busy_reason`). Keep the original check budget and result file.

## State and ownership

The selected host and resolved threshold are attempt-local. Carry the numeric value as `--attempt-cpu-load-threshold VALUE`. In `fast_checks::execute` parse it in the normal execution argument loop before the terminal `--files` argument. Accept a single finite positive number, rejecting missing, duplicate, zero, negative and nonfinite values. If absent, use the direct-check resolver above. The existing owned-worktree argv forwarding carries the option to the child (`rust/plangraph-cli/src/fast_check_worktree.rs:224–227`). Probe once after a qualified timeout. Use the existing busy exit and diagnostic with load, CPU count and threshold. Finish and release the current lease before retrying. The existing dispatch attempt list excludes the first host, probes the alternatives again, and returns busy if none qualifies or the retry exhausts (`rust/plangraph-cli/src/fast_check_dispatch.rs::dispatch`). Result publication remains owned by each attempt.

## Call paths

Route direct and owned affected-test completion through the same timeout classifier. In `Machines::run`, clone the dispatch command for each attempt. Inject the option only when the executable basename is exactly `plangraph` or `plangraph.exe`, the next argument is exactly `fast-checks`, and the request is normal check execution. Leave its early command modes, plan and Rust plan requests, generic commands (including `land-train joined-tree`) and `--writer-state` untouched. Recognize plan flags only before `--files`. Reject a caller-provided copy of the attempt option before `--files` in a dispatch-owned check, so it cannot conflict with the dispatch value. Insert the two args immediately after `fast-checks` and before all existing check args. Format the number as ASCII decimal and send that argv through the existing local `Command` or `remote_command` quoting path, including `windows_word` over WSL. Do not append to the tail or interpolate a new shell fragment (`rust/plangraph-cli/src/fast_checks.rs::execute`, `rust/plangraph-cli/src/fast_check_fleet.rs::Machines::run`, `::remote_command` and `rust/plangraph-cli/src/land/join_check.rs::dispatch`).

## Reuse

Use `CpuHeadroom::new`, the existing profile threshold validator, and `dispatch::place`. Split pure evaluation of a completed affected-test outcome and supplied load sample from the production probe. Call that same evaluation from `fast_checks::execute` after the timeout-only guard. Keep probes and fixtures in Rust. The fixture supplies a controlled `HostProbe` or an absent sample and uses the dispatch fixture's completed child outcome and receipt adapters. No public sample override or wall-clock wait is needed (`rust/worker-core/src/host_probe.rs::CpuHeadroom`, `rust/plangraph-cli/src/fast_check_dispatch_tests.rs`).

## Tests

- In `fast_check_dispatch_tests.rs`, `timeout_between_old_cutoff_and_host_limit_keeps_the_test_failure` drives the shared evaluation with a threshold above the old cutoff, exact equality and an unknown sample. Base returns busy for the in-between load.
- In the same fixture, `configured_low_limit_retries_the_same_head_once_elsewhere` drives dispatch with a first host whose admission sample is below its configured limit and whose timeout sample crosses that limit but stays below 0.7. Its scripted child builds the first outcome through the shared evaluation seam. Assert both attempts use the same head, the second host is eligible, and the first attempt has no green receipt. Exercise no alternate and an alternate that is also busy. Base fails to retry the in-between load.
- In the same fixture, `test_failure_and_disconnected_transport_cannot_become_timeout_busy` puts a real red test next to a timeout and supplies a disconnected transport with stale busy text. Both stop without retry.
- In `fast_check_fleet_tests.rs`, `attempt_threshold_argv_preserves_files_and_generic_dispatch` checks placement before trailing `--files` in local, SSH and WSL argv, preserving literal file arguments and generic joined-tree commands. Add `direct_threshold_uses_the_registry_self_or_default` and `execute_rejects_invalid_attempt_threshold` to the tests in `fast_checks.rs`, with a temporary registry and host profile, missing registry, explicit option and duplicate/malformed values.

## Non-goals

Keep memory and disk floors, permission and placement eligibility, deploy policy, and test time limits under their existing owners. Slot retention belongs to FAST-CHECKS-REUSE-BUILDS-STABLE-SLOT-CHECKOUT.

## Acceptance

The card command runs the named dispatch, argv, registry and parser cases plus the existing dispatch tests. Verify that the original incidents would be admitted elsewhere or reported busy only with observed contention and that real test failures remain terminal.

Planning estimate. 18,000 routing tokens.
