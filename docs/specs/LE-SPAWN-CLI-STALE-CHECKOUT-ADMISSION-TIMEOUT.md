# LE-SPAWN-CLI-STALE-CHECKOUT-ADMISSION-TIMEOUT

- plan_source. Keeper item `plangraph:LE-SPAWN-CLI-STALE-CHECKOUT-ADMISSION-TIMEOUT`; D-5864 in `plangraph-data:router/docs/decisions-log.md:1328`.
- base commit. c4fac016f53388403c4d5daf184d54ef59524558
- card SHA-256. 25017c34613bcf7fece9387a3b11b75d8cdb44da0e65eec26e9caf3d3c197ee0
- tree SHA-256. c1c7d3890a1d36fba467d8cce52cb1c92f175d9c7845234e7cde500801ad185b
- evidence_after_deploy. Read back the installed command and its effective main checkout on all three fleet roles; replay each admission wait and retain the resulting redacted record.

## Objective

Install a supported `plangraph-spawn` entry on PATH from the configured main checkout and name the blocking phase on admission timeout. The incident reports that an old worktree lagged by 168 commits, and the writer's later host attempt hit a missing-module import. These are supplied incident observations. The pinned doc records a 180-second detached deadline at `docs/SPAWNER.md:220`, which supersedes the historical wall-time observation for design purposes.

## Decision sources

- D-7289 sets zero lag for the installed main entry. Resolve the actual code checkout, including independent clones and symlinks, against the refreshed default ref of the trusted configured main checkout (D-5864). Refuse a stale checkout with the measured lag and threshold. Fetch or ref resolution failure yields `checkout-unverified`. The reviewed-work exception in `base_fresh.py::admit_base` still applies to the target worktree.
- Keep the current total 180-second admission budget and existing probe budget policy (`docs/SPAWNER.md:220`). Report elapsed monotonic time, a machine-readable wait phase and its last known redacted state. Phase choices come from the actual waits: base fetch, RAM/slot admission, or leg resolution/probe. A deadline before any phase observation uses a named initialization state.

## State and ownership

Host setup owns registration of a user-level launcher. Resolve the configured checkout and supported import/install context independently of working directory. The parent launcher owns deadline and admission receipt. The supervised child owns the last typed wait update. A timeout persists before cleanup and survives a late child exit via `rust/worker-core/src/run/lifecycle.rs`. Keep refused-worktree ownership rules, never remove a continuation, and create nothing for dry run beyond its existing behavior.

## Call paths

- Extend the installed `plangraph-spawn` entry declared in `deploy/manifest.toml` and selected by `rust/pg-spawnd/src/main.rs::main` and `run_query_cli.rs::installed`. Keep its query verbs and switch documented PATH calls in `docs/SPAWNER.md` and `skills/plangraph-spawn/SKILL.md` with their current owners.
- D-7289 ports the bounded admission handshake to Rust. Both the foreground and detached spawn branches in `src/plangraph/spawner/cli.py` call `base_fresh.py::admitted_spawn`. Move both calls and the installed compatibility dispatch to the Rust lifecycle, preserve MCP/admission API semantics, and delete the replaced Python. Treat a durable writer queue receipt as a completed admission, as in `base_fresh.py::_admitted_spawn`.

## Reuse

Reuse repository source validation and preflight, the existing admission state and cleanup logic, and the monotonic lifecycle deadline. Reuse the installed binary setup, with a program entry providing the recorded checkout context, rather than requiring callers to set a Python module path.

## Tests

- `installed_spawner_uses_verified_main_checkout` drives normal setup and the resulting PATH command from a different cwd with no import env and fixtures for a current and stale command checkout. Assert the stale case exits with reason, actual lag and threshold before spawning. The base setup does not cover the named PATH door under these conditions.
- `detached_admission_timeout_reports_last_wait` drives the actual CLI and a fake adapter through each wait phase, then checks the record after a late child update. At base `base_fresh.py::_admitted_spawn` writes the undifferentiated timeout reason.

## Non-goals

Replacing the entire spawner, altering target-worktree freshness decisions, increasing admission time, and switching fleet infrastructure are outside this slice.

## Acceptance

Complete the installed entry and bounded Rust handshake together. Run both tests and read back the configured main entry and the named timeout phases after deployment. Close the legacy caller, installation and deletion inventory before making the switch.
