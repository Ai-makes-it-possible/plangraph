# LAUNCHER-WRITER-COMPACTS-AT-ITS-CAP

- plan_source. keeper item plangraph:LAUNCHER-WRITER-COMPACTS-AT-ITS-CAP (owner order of 2026-12-23, D-7597). Source digest SHA-256 5b487ef46bde60b4a10d16efe4f143f0aa5b0d3eab7d09b2a24e758fe0d016eb (of the item's block in the writer brief).
- base commit. 783d0716bd82eb34d8169a8c00943527220638e7
- card SHA-256. fa9c1915a11aba26005d25937fdbd5a76483094f7b838467043b91b9e9dce078
- tree SHA-256. ba83030b5484468e0295f4a3da9caaca11ff1510abeddfecb1031c4238d4ff09
- evidence_after_deploy. One launched writer passes its handoff cap, shows a compaction boundary and goes on in the same session with no handover order.

## Dispatch prerequisites

- Held at dispatch false

## Objective

A writer session started by the Rust launcher compacts at its handoff cap (250000 tokens by policy) and goes on in the same session.

## Decision sources

What exists at the base. The Rust port of `fleet-launch` is `pg-spawnd session` (`rust/pg-spawnd/src/session/`).

- `session/settings.rs::configured_window` takes `FLEET_COMPACT_WINDOW` or 400000; `::required_window` is hard cap + 50000; `::effective_window` and `::prepare` take the larger of the two. So no role can compact below 400000.
- `session/settings.rs::prepare` writes `CLAUDE_CODE_AUTO_COMPACT_WINDOW`, `CLAUDE_CODE_IDLE_COMPACT_MIN_TOKENS` and the two guard caps into the session settings file; `session/mod.rs::local` also sets the window in the launch environment.
- Caps come from the policy file by role: `session/policy.rs::select_caps`. Worker roles come from `worker_roles` of the same file: `session/placement.rs::Placement::with_hostname`.
- The handover order is given by `tools/hooks/context_guard.py` at the handoff cap, and after any compaction boundary in a fleet session (`tools/hooks/context_compaction.py::scan`), also below the cap. The installed wrapper `tools/hooks/ctx_guard_session.py` stays silent for a session whose override file has `"off": true` (`::session_override`, `::overrides_dir`).

What is new: the window rule for worker roles and the override file.

Decisions:

1. A role in `worker_roles` gets both compaction variables equal to the handoff cap of its admitted caps (policy role cap, policy default, or an operator `--ctx-guard`). `FLEET_COMPACT_WINDOW` and the 400000 floor do not apply to it. Other roles keep today's rule: the larger of the configured window and hard cap + 50000.
2. Every worker launch writes its own settings file, `launch-settings/worker-<handoff>-<hard>.json` (or the role file when a collector needs one), so a non-worker role with equal caps never shares it. The lean profile is reused only if it already pins exactly these four values.
3. "No handover order" is reached without changing frozen Python: after the session id is known, the launcher writes `claude-hooks/ctx-guard-session/<session id>.json` with `{"off": true}` below `XDG_STATE_HOME` or `~/.local/state`. Raising the guard caps alone would not do: the compaction boundary still orders a handover.
4. The override also drops the guard's hard-cap line. Accepted: compaction keeps the session below the handoff cap, so the hard cap is not reached. The guard's ready lock is not affected.
5. A resume or respawn writes the override again for its session id. A dry run writes nothing and prints the window it would use. A failed write prints a warning and does not stop the session.
6. A remote launch. The forwarded dry run and a numbered resume run `pg-spawnd session` on the destination (`remote.rs:146-159`), but a fresh launch runs the destination's `bin/fleet-launch` (`remote.rs:33`, `:53`). So a fresh writer started from another computer gets the new window and override only where that program is already the Rust verb (the per-host swap of PLACEMENT-R9-SESSION-LAUNCH). This item changes no forwarding and makes no swap. Until a computer is swapped, its remote fresh writers keep the old window; the forwarded dry run, being Rust, shows the new one and is no evidence for them.

## State and ownership

The override file belongs to the session id and is written atomically with mode 0600. It is never removed by the launcher; a new session has a new id.

## Call paths

- E1. `pg-spawnd session` (`request.rs::launch`) -> `mod.rs::local`; after a forward to another computer the same code runs there only as decision 6 says. Restart from a handoff: `restart.rs` compares a window named in the prompt with `effective_window`, so it gets the role-aware value.

## Reuse

Extend `settings.rs`, the worker test of `placement.rs` (move it into one function used by both) and the atomic private write already imported by `settings.rs`. No second launcher, no new hook, no new policy key.

## Tests

In `rust/pg-spawnd/tests/fleet_launch/compaction.rs`, through the binary `pg-spawnd session` with the fake `claude` of the sandbox (`worker_roles` is `["writer"]` there). `fleet_launch_parity.rs` is a custom harness: an `--exact` name it does not list runs nothing and passes (`:67-91`). The writer lists the five `compaction::` names under `--list` and dispatches each before the early return, so a filtered and an unfiltered run both execute it. One existing dry-run case is a worker role, `numbered writer` in `tests/fixtures/fleet-launch/dry-run.json`, and `fleet_launch/dry_run.rs:25` builds `caps-` paths for both launchers. It expects, for the pinned legacy launcher, the old window 1000000 and `caps-900000-950000.json`, and otherwise 900000 and `worker-900000-950000.json`.

- X1. E1, changed. cargo target fleet_launch_parity::compaction::a_worker_role_compacts_at_its_handoff_cap. Asserts B1's number: policy caps 250000/300000 give 250000 in the settings file and the launch environment; fails on the base (400000).
- X2. E1, changed. cargo target fleet_launch_parity::compaction::the_number_follows_the_policy_file. Asserts B1's source: caps 180000/220000 give 180000.
- X3. E1, changed. cargo target fleet_launch_parity::compaction::a_coordinating_role_keeps_hard_cap_plus_50000. Asserts B1's unchanged rule: caps 700000/800000 give 850000.
- X4. E1, changed. cargo target fleet_launch_parity::compaction::a_worker_session_gets_no_handover_order. Asserts B2's silence: after the launch, `tools/hooks/ctx_guard_session.py` with the written state home, over a transcript above the cap with a compaction boundary, prints nothing; a control session without the override prints the order. Fails on the base.
- X5. E1, changed. cargo target fleet_launch_parity::compaction::a_dry_run_writes_no_override. Asserts B2's dry-run rule.

## Non-goals

No change of the guard's Python, of policy values, of `ctx-watchdog`, of non-worker roles or of native (non-session) writer runs.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A worker role compacts at its handoff cap; other roles keep their window. | X1 X2 X3 |
| B2 | E1 | A worker session gets no handover order from the context guard. | X4 X5 |

The card's `check_cmd` passes. Live: `evidence_after_deploy`, from a launch on a computer whose `bin/fleet-launch` is the Rust verb (decision 6), with the window read from that session's settings file. A host whose settings call `context_guard.py` directly instead of the wrapper ignores the override; check the installed hook there before the live step.
