# LE-HOST-READY-FIRST-SWEEP-DELL-AND-CODING-VM-NOT-READY

- plan_source — Supplied keeper digest for `plangraph:LE-HOST-READY-FIRST-SWEEP-DELL-AND-CODING-VM-NOT-READY`. Router decisions checked in the data ledger at `fd59ea8b`.
- base commit — `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256 — `de1586a6350551b548c22611ec250673e3baf5ea374508d7463a9baf874faa08`.
- tree SHA-256 — `4119d04d7efb5c5d53206759ae4f6d17610601277d7ae286e4641583417bebd1`.
- evidence_after_deploy — Attach the refreshed, sanitized readiness matrix, eligibility readback, and the router grant or separate fix item for each host-owned defect.

## Objective

Classify every failed first-sweep readiness check with reproducible evidence and publish accurate readiness for eligible work hosts.

## Decision sources

- D-7012 authorized the timer install and D-7013 recorded the first sweep, not the present state of the machines. D-7045 was a scoped disk incident grant. Use `router/docs/decisions-log.md:195`, `:227`, `:228` and the keeper digest as incident history. Obtain fresh read-only samples through the registry's configured account, transport, checkout and service unit before choosing a host change.
- Follow rule 3.99 (D-6967) and the base's typed host policy. An orchestration-only host is eligible for exceptional placement when its registry declares a compatible placement role and capacity. It is not opted into the work-host checks by being the local host. Build the sweep roster from the configured roles, placement flags and capacity, preserving explicitly eligible fallback hosts. Emit a typed `not_candidate` diagnostic without publishing an `ok` record for hosts outside that roster. Canonicalize aliases and require a registry entry. See `router/DECISIONS.md:162`, `rust/worker-core/src/hosts.rs::HostEntry`, `src/plangraph/spawner/overflow.py::placement_config`, `src/plangraph/spawner/host_ready.py::main` and `rust/pg-spawnd/src/placement_admission.rs::measure`.
- For tools, capture each version command's result under the deployed PATH. For trust, run `pg-host-readiness --project REPO --json` under the deployed identity and distinguish exit/transport, response shape, trusted-project findings, and sandbox readiness. For pytest and xdist, sample the same interpreter the hook would select. For umask, compare the probe shell and effective worker service mask. Use the worker's effective mask for unit-launched work and the actual launcher mask for shell work. An absent unit mask is unknown for a unit-backed launch. Identify doctor failures by the typed check names and preserve the aggregate and Keeper status. See `src/plangraph/spawner/host_ready_source.py::probe_host`, `::python_test_tools`, `src/plangraph/spawner/host_ready.py::pre_push_report` and `rust/worker-core/src/bin/pg-host-readiness.rs`.
  Record only the login-status outcome.

## State and ownership

The timer account owns one atomic JSON record per eligible host under the existing host-ready directory. Preserve canonical `host`, `ok`, `checked_at`, `failures` and the capacity, session, checkout and served-leg fields consumed by placement and telemetry. Add typed diagnostic details with sanitized phase, check, source and failure category. Keep the existing 600-second freshness rule and last-good served-leg retry semantics. Pin roster and configuration per sweep and serialize publication so a prior sweep cannot overtake a newer one. A failed check remains a named failure. A malformed or timed-out source never makes a host ready. When an existing record becomes ineligible, publish an explicit ineligible tombstone with `ok: false` so old consumers cannot admit it within the freshness window. Preserve independent progress on the other hosts (`src/plangraph/spawner/host_ready.py::fresh`, `src/plangraph/spawner/host_ready_source.py::settle_served_legs`, `rust/pg-spawnd/src/placement_admission.rs::measure`).

## Call paths

- Build the Rust sweep in the existing pg-spawnd host command surface. Switch `deploy/host-ready/host-ready.service` to `pg-spawnd host ready`. Implement `--host ID`, `--json` and `--test-tools REPO [--unit UNIT]` through the same probe selection. Provide read-only `--diagnose` for an ID with bounded probes and no cache writes or checkout fetch. In normal sweep mode preserve the current comparison to freshly fetched main. Keep existing doctor and served-leg producer contracts as subprocess boundaries.
- D-7207 supersedes the Python edit allowance in rule 9.14. Move the sweep, check-source helpers and test-tool inspection paths from the two Python modules into Rust. Delete those Python bodies and moved test cases once Rust coverage preserves them. Keep the unrelated cargo and served-leg modes. At the old CLI's sweep and test-tools entry, retain a one-line delegation to Rust for compatibility. Preserve literal argv, WSL per-host transport, distinct timeouts, stdout envelopes and diagnostic failure isolation (`deploy/host-ready/host-ready.service:10`, `src/plangraph/spawner/host_ready.py::main`, `src/plangraph/spawner/host_ready_source.py::probe_host`).

## Reuse

Use the typed host registry from `rust/worker-core/src/hosts.rs`, host tool dispatch in `rust/pg-spawnd/src/host_tools.rs`, the bounded command transport used by `rust/pg-spawnd/src/worker_liveness.rs`, the existing readiness JSON checks and the existing build-target and startup-writability verbs. Preserve the provider-specific served-leg command and its measurement policy. Match the interpreter precedence and relative path handling in `src/plangraph/spawner/host_ready.py::pre_push_report`.

## Tests

- `readiness_reports_effective_service_mask_and_named_doctor_checks` exercises the host-ready CLI with a permissive SSH shell, restrictive worker mask, and two structured failures from doctor. Assert shell work gets the shell finding, service work gets the service result, unknown service mask remains unknown, and both doctor names survive with the aggregate failure.
- `readiness_distinguishes_tools_trust_credentials_and_test_dependencies` maps command absence, nonzero status, malformed JSON, trust rejection, failed login status, and absent pytest or xdist to distinct findings. Assert no credentials enter the record. Assert a healthy peer still publishes.
- `readiness_roster_follows_roles_and_capacity` exercises canonical aliases, an orchestration-only coordinator with no placement capacity, a configured exceptional fallback and a healthy worker. Assert ineligible state shadows any previously healthy cache row, and use the placement reader contract to check that a fresh eligible row still admits. Include timeout, WSL argv and served-leg retention coverage when translating `tests/test_host_ready.py`. The base unit still invokes the Python roster, which can add a local host without a placement role.

## Non-goals

Keep role/capacity policy in the registry and preserve existing readiness failure thresholds. Host remediation follows a scoped router grant, with a separate keeper item for each confirmed defect outside this code scope.

## Acceptance

Run the host-ready and placement admission integration tests. Attach a per-check matrix for both incident hosts with source, observed result, classification, and a fresh healthy record, explicit roster exclusion, or a named defect and owner. For confirmed host defects record an authorized remediation and fresh readback or the separate fix item. A stale or ineligible record cannot act as a passing build-host record.
