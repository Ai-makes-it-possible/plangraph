# LE-FAST-CHECKS-PLACED-ON-LOADED-HOST-TIME-OUT

- plan_source. Keeper item `plangraph:LE-FAST-CHECKS-PLACED-ON-LOADED-HOST-TIME-OUT`, supplied spa-1090 item digest.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `ceab03ac10694ae4b2ffc6ef7ae277e3a5c47e2ed751b92bbe100f43a49ffb7b`.
- tree SHA-256. `97079f155fca59f0b48e292c3eb5a55ca8464a7eea2655d4539aba2c43d72068`.
- evidence_after_deploy. On the authorized work-host canary record admission and timeout samples, applicable threshold, identical head across attempts, busy disposition and alternate host result. Record a genuine test failure control and compare busy timeouts with the pinned baseline.

## Objective

Classify a contention-bound affected-test timeout with the same CPU admission threshold used to place and retry the check.

## Decision sources

- The digest records load 28 on 32 cores with 107 GB free and two 240-second timeouts, followed by reruns on an idle host. D-7158 and the partial landings named in the digest already added load-based placement and retry. Router rule 3.115 (D-7070) governs eligible work hosts. Keep the checked-in host profile and the worker-core default as authority, with equality counted as busy (`rust/plangraph-cli/src/fast_check_fleet.rs::candidate`, `rust/worker-core/src/host_profile.rs::placement_cpu_threshold`, `rust/worker-core/src/host_probe.rs:8`). The example 0.7 was a proposal. The base classifies timeouts at a separate fixed 0.7 even though placement uses the configured threshold (`rust/plangraph-cli/src/fast_check_dispatch.rs::host_busy_timeout`).
- A retryable affected-test timeout is a completed runner outcome containing only the existing affected-test timeout rows, with a fresh known load at or above that attempt's effective placement threshold. Keep missing/invalid load, active test failure, mixed red rows, setup errors and interrupted transport out of this timeout conversion. Preserve the independent structured preparation-busy and queue dispositions (`rust/plangraph-cli/src/fast_checks.rs:715–735`, `rust/plangraph-cli/src/fast_check_dispatch.rs::classify`, `rust/plangraph-cli/src/fast_check_readiness.rs::preparation_busy_reason`). Keep the original check budget and result file.

## State and ownership

The selected host and resolved threshold are attempt-local. `Machines::run` carries the threshold through the fixed fast-check runner invocation to the owned child, including SSH/WSL, with a strictly parsed numeric override scoped to that invocation. Resolve the profile for the local host when running directly and no dispatched value is present. An invalid supplied threshold is an input error. Probe once after a qualified timeout. Use the existing busy exit and diagnostic with load, CPU count and threshold. Finish and release the current lease before retrying. The existing dispatch attempt list excludes the first host, probes the alternatives again, and returns busy if none qualifies or the retry exhausts (`rust/plangraph-cli/src/fast_check_dispatch.rs::dispatch`). Result publication remains owned by each attempt.

## Call paths

Route affected-test completion in direct and owned `plangraph fast-checks` through the same timeout classifier. Pass the attempt threshold in `--dispatch` for the fast-check command only. Keep generic command dispatch and `--writer-state` placement using their existing interfaces (`rust/plangraph-cli/src/fast_checks.rs:718–736`, `rust/plangraph-cli/src/fast_check_fleet.rs:137–169` and `:302–349`).

## Reuse

Use `CpuHeadroom::new`, the existing profile threshold validator, and `dispatch::place`. Use the existing completed-outcome and receipt/exit adapters in the fixture. Inject samples and a completed child outcome in Rust so the test does not wait 240 seconds (`rust/worker-core/src/host_probe.rs::CpuHeadroom`, `rust/plangraph-cli/src/fast_check_dispatch_tests.rs`).

## Tests

- `timeout_between_old_cutoff_and_host_limit_keeps_the_test_failure` uses default/profile limits above the old cutoff, and exercises exact equality and an unknown sample. Base returns busy for the in-between load.
- `configured_low_limit_retries_the_same_head_once_elsewhere` drives dispatch with a first host whose admission sample is below its configured limit and whose timeout sample crosses that limit but stays below 0.7. Assert both attempts used the same head, the second host was eligible, and the first attempt had no green receipt. Also exercise no alternate and an alternate that is also busy. Base fails to retry the in-between load.
- `test_failure_and_disconnected_transport_cannot_become_timeout_busy` puts a real red test next to a timeout and supplies a disconnected transport with stale busy text. Both must stop without retry, extending the existing dispatch controls to the new path.

## Non-goals

Keep memory and disk floors, permission and placement eligibility, deploy policy, and test time limits under their existing owners. Slot retention belongs to FAST-CHECKS-REUSE-BUILDS-STABLE-SLOT-CHECKOUT.

## Acceptance

The card command runs the three named Rust cases plus the existing dispatch tests. Verify that the original incidents would be admitted elsewhere or reported busy only with observed contention and that real test failures remain terminal.

Planning estimate. 18,000 routing tokens.
