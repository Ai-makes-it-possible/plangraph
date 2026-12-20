# LEG-STATE-REPROBED-SO-NO-LEG-STAYS-DOWN-ON-OLD-EVIDENCE

plan_source: Supplied keeper digest, D-7216, and the active reset protections at the pinned base including D-3685 and D-6082.
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: 7b1cdbb808f495a64c6d050c6b020e4903fa14ff67679d0280c1e49520e0d0d5
tree SHA-256: 2577c183ea05446f930d4837a81f20de33e46d33420faa7f172996cb59e18658
evidence_after_deploy: Record one scheduled sweep covering each available harness and one stale-to-recovered route receipt. Include bounded stderr and exit evidence for a named failing probe.

## Objective

Expire stale leg observations and verify eligible legs across all supported harnesses through the scheduled and on-demand probe paths.

## Decision sources

Use the existing `leg_events` fields, leg identity, account/combo scope and timestamps (`src/plangraph/routing_support/leg_state.py::{leg_key,quota_key,LegStateStore.leg_status}`). For down observations use the earlier of a valid reset and observation time plus a configurable TTL (default 1800 seconds). For limited observations, an authoritative provider reset is the expiry and the TTL is the fallback when reset is absent. Preserve the active quota protections of D-3685 and D-6082: a probe pass cannot erase a provider cap while its booking is valid. At the deadline the disposition becomes unknown, represented to existing callers as `reprobe`. A fresh real provider response establishes a fresh quota window. Authentication-required still needs positive credential evidence to clear, and the scheduler must recheck it on the affected host. Retain existing model-specific and pooled AGY adjudication. At base explicit elapsed quota rows can fold to `ok`, an auth row can remain down indefinitely, and the sweep defers some down or limited rows without exercising those legs (`leg_state.py:375,419,425`, `src/plangraph/spawner/leg_probe.py::probe_many`).

## State and ownership

The existing SQLite database remains authoritative. Port deterministic state folding through one Python call line, passing the existing ordered rows, clock, scope and model context. Keep append history and reservation transactions. Distinguish an expired record from a healthy read and from storage failure. Use a bounded single-flight reservation per host, provider quota scope and exact leg/profile, reusing pool-level reservation for shared cap recovery. A failed process or timeout releases the attempt after the current bound, with its prior evidence readable. Record a fresh failure only for a dispatched probe. Missing executable, missing credentials, budget exhaustion and transport failures keep named infrastructure diagnostics. Reuse the bounded, redacted stderr excerpt already captured in `leg_probe.py::probe` and `LegStateStore.record_probe_fail`. Dry-run stays read-only.

## Call paths

The timer runs a bounded native sweep of active route-eligible review and writer profiles from the catalog, independent of cached down state. Include AGY via the same ACP adapter used on launch, OpenCode free and Go through their correct provider model IDs, Codex and MiMo through their own launch profiles. Use a single overall sweep deadline and per-probe budget. Continue after one failure and preserve the existing reported-outage and management-key reporting semantics. Keep operator named leg probes and the existing `--all-writers` and `--all-reviewers` filters. Replace the scheduled selection and dispatch body of `probe_many` with a single bridge call. Expose the existing leaf spawn path to the Rust planner as a private request boundary so probe execution reuses the same launch tools, host initialization and cleanup. For OpenCode free, use the exact worker executable, provider-qualified model and profile setup from the writer path when checking model serving, plus the existing review tool check where the leg advertises review tools. Keep separate reasons for provider liveness and review tool failure.

Route selection must retain a reprobe candidate when policy admits its leg. At the prelaunch boundary use that disposition to force a fresh probe and discard older proof. Maintain current budget and dry-run behavior in `leg_probe.py::before_launch`. Limited-but-unexpired legs get only the existing approved recovery cadence and can never be placed merely because a liveness probe worked.

## Reuse

Use `probe`, `ProbeBudget`, `before_launch`, the existing scope and reservation rules, and the native probe CLI fixture. Keep the existing database and timer cadence. Use the native result fields already returned by the probe path.

## Tests

- `expired_booking_requires_fresh_evidence_at_boundary` drives the Rust fold with an injected clock, a 30-day-old 429, a real reset, missing reset, a probe failure and fresh provider response. Check one tick before/at expiry, pool isolation, ordered history, no write on read and no limit bypass on a generic PASS.
- `scheduled_reprobe_covers_every_harness_with_worker_profiles` drives the production scheduled entry using fake executables, a served OpenCode free leg and one failed AGY ACP probe with redacted stderr. Assert each harness runs, distinct free and Go identities, authenticator failure, and continuation past a failing leg.
- `parallel_route_reuses_one_recovery_attempt` drives two simultaneous launch admissions after expiry and one active cap. Assert timeout cleanup, one exact-leg attempt, persisted refusal reasons, and a succeeding next scheduled attempt.

## Non-goals

Quota policy changes, new provider routing priorities and a second leg-state store.

## Acceptance

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test routing_policy && cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test probe_cli
```

Coordinate the routing-policy dispatcher with the Kimi, provider-order and Muse items. A shared writer or sequential dispatch avoids concurrent edits to that dispatcher.
