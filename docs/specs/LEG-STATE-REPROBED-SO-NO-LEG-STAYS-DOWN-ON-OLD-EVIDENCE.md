# LEG-STATE-REPROBED-SO-NO-LEG-STAYS-DOWN-ON-OLD-EVIDENCE

plan_source: Supplied keeper digest, D-7216, and the active reset protections at the pinned base including D-3685 and D-6082.
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: 02b7eee3f4afeda53f11bcbabd3cab64ceb3a99c4e1bef14b0de8255bfcd8f99
tree SHA-256: 4845759a379a166592ec0f91fbbacbad4acf33819048fccc5243f9127049a757
evidence_after_deploy: Record one scheduled sweep covering each available harness and one stale-to-recovered route receipt. Include bounded stderr and exit evidence for a named failing probe.

## Objective

Expire stale leg observations and verify eligible legs across all supported harnesses through the scheduled and on-demand probe paths.

## Decision sources

Use the existing `leg_events` fields, leg identity, account/combo scope and timestamps (`src/plangraph/routing_support/leg_state.py::{leg_key,quota_key,LegStateStore.leg_status}`). For down observations use the earlier of a valid reset and observation time plus a configurable TTL (default 1800 seconds). For limited observations, an authoritative provider reset is the expiry and the TTL is the fallback when reset is absent. Preserve the active quota protections of D-3685 and D-6082: a probe pass cannot erase a provider cap while its booking is valid. At the deadline the disposition becomes unknown, represented to existing callers as `reprobe`. A fresh real provider response establishes a fresh quota window. Authentication-required still needs positive credential evidence to clear, and the scheduler must recheck it on the affected host. Retain existing model-specific and pooled AGY adjudication. At base explicit elapsed quota rows can fold to `ok`, an auth row can remain down indefinitely, and the sweep defers some down or limited rows without exercising those legs (`leg_state.py:375,419,425`, `src/plangraph/spawner/leg_probe.py::probe_many`).

## State and ownership

The existing SQLite database remains authoritative. In `LegStateStore.leg_status`, delete only lines 375–426 inclusive and replace them with one return line invoking `routing-policy leg-liveness`. Keep lines 356–374 and 427–428, the SQL text and its error handling, the store adapters, `_held_booking`, `_limit_end` and all compatibility wrappers that still have callers. Maximum 52 deletions and one addition in this file. Pass the ordered rows as JSON objects, `now`, `model_key`, exact AGY pool flag, model-only event keys, `account`, `combo` and the active limits/TTL inputs from the existing scope through stdin. Rust returns the existing `{state,evidence,reason?}` shape with `reprobe` on evidence expiry. Keep append history and reservation transactions. Distinguish an expired record from a healthy read and from a failed native invocation. Use a bounded single-flight reservation per host, provider quota scope and exact leg/profile, reusing pool-level reservation for shared cap recovery. A failed process or timeout releases the attempt after the current bound, with its prior evidence readable. Record a fresh failure only for a dispatched probe. Missing executable, missing credentials, budget exhaustion and transport failures keep named infrastructure diagnostics. Reuse the bounded, redacted stderr excerpt already captured in `leg_probe.py::probe` and `LegStateStore.record_probe_fail`. Dry-run stays read-only.

## Call paths

Keep the production schedule on the existing Python CLI entry. Change only its service argv selection to `python3 -m plangraph.spawner.cli --state STATE probe --all-writers --all-reviewers --timeout 120 --json`. The systemd timeout remains the overall bound. The same `probe_many` call handles every harness and continues after one failed leaf. Keep stdout, reported-outage, management-key and named leg contracts. In `probe_many`, delete the old `scheduled` assignment at line 649 and replace lines 654–659 and 661–663 with one Rust bridge line before the retained `recovery = None`. Pass the leg identity, exact harness, `state.leg_status(model)` and, for an AGY review sweep with no named IDs, `state.agy_probe_status(model)`, both sweep flags, named IDs and the time and recovery intervals. It returns `status`, `evidence`, `limited`, `reported` and `recovery_interval` used by the existing dispatch and reservation code. Treat the production pair of sweep flags with no explicit IDs as scheduled. Keep scheduled review-only calls compatible. Return an effective `reprobe` for a down leg due for its scheduled check, retaining the prior evidence for outage suppression. Hold active quota bookings and preserve the current AGY and Codex pool recovery intervals. The existing transactional reservation remains the only writer of recovery tickets. Use the existing named/probe transport end to end. The leaf is `src/plangraph/spawner/leg_probe.py::probe`, which reaches `runner.spawn` at line 291. There is no new leaf spawn boundary, alternate timer, or Python sweep.

In the scheduled sweep, the existing writer selection takes dual-role free legs before reviewer selection (`leg_probe.py:624–640`). Keep that behavior and require the Rust decision to preserve the writer profile for `opencode-deepseek-v4.1-flash-free` when `role` is unset. The leg advertises both roles at `legs.py:150–152`. Verify its exact executable, provider-qualified model and profile at the existing runner call. Supply separate review-tool proof only when required via the existing review route. Go retains its own provider-qualified ID. AGY, Codex and MiMo use their registered harness profiles.

Route selection must retain a reprobe candidate when policy admits its leg. At the prelaunch boundary use that disposition to force a fresh probe and discard older proof. Maintain current budget and dry-run behavior in `leg_probe.py::before_launch`. Limited-but-unexpired legs get only the existing approved recovery cadence and can never be placed merely because a liveness probe worked.

## Reuse

Use `probe`, `ProbeBudget`, `before_launch`, the existing scope and reservation rules, and the native probe CLI fixture. Keep the existing database and timer cadence. Use the native result fields already returned by the probe path.

## Tests

- `expired_booking_requires_fresh_evidence_at_boundary` drives the Rust fold with an injected clock, a 30-day-old 429, a real reset, missing reset, a probe failure and fresh provider response. Check one tick before/at expiry, pool isolation, ordered history, no write on read and no limit bypass on a generic PASS.
- `scheduled_reprobe_covers_every_harness_with_worker_profiles` drives the exact systemd `ExecStart` Python CLI argv with both selection flags using fake executables, a served OpenCode free leg and one failed AGY ACP probe with redacted stderr. Assert each harness runs, distinct free and Go identities, authenticator failure, and continuation past a failing leg.
- `parallel_route_reuses_one_recovery_attempt` drives two simultaneous launch admissions after expiry and one active cap. Assert timeout cleanup, one exact-leg attempt, persisted refusal reasons, and a succeeding next scheduled attempt.

## Non-goals

Quota policy changes, new provider routing priorities and a second leg-state store.

## Acceptance

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test routing_policy && cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test probe_cli
```

Coordinate the routing-policy dispatcher with the Kimi, provider-order and Muse items. A shared writer or sequential dispatch avoids concurrent edits to that dispatcher.
