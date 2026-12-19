# LE-SPAWN-CLI-STALE-CHECKOUT-ADMISSION-TIMEOUT

- plan_source. Keeper item `plangraph:LE-SPAWN-CLI-STALE-CHECKOUT-ADMISSION-TIMEOUT`; D-5864 in `plangraph-data:router/docs/decisions-log.md:1328`.
- base commit. c4fac016f53388403c4d5daf184d54ef59524558
- card SHA-256. 0207139940680b7b5d9fe84a7697d52d8b692b02ccd4e2a50e1e3965e7ca2e19
- tree SHA-256. 227af12c258b7394f0b2aa53997fa14ef047e0ec9b2752c546e965d3a724c08f
- evidence_after_deploy. Read back the installed command and its effective main checkout on all three fleet roles; replay each admission wait and retain the resulting redacted record.

## Objective

Install a supported `plangraph-spawn` entry on PATH from the configured main checkout and name the blocking phase on admission timeout. The incident reports that an old worktree lagged by 168 commits, and the writer's later host attempt hit a missing-module import. These are supplied incident observations. The pinned doc records a 180-second detached deadline at `docs/SPAWNER.md:220`, which supersedes the historical wall-time observation for design purposes.

## Decision sources

- D-5864 and the production-from-main rule use the configured main checkout's trusted path and refreshed default ref. Compare the command's actual code checkout, including independent clones and symlinks, to that verified ref. DEFAULT limit is zero commits behind for production entry; allow a positive ceiling only if the operator specifies it. Fetch or ref resolution failure yields explicit checkout-unverified rather than a synthetic lag number. The existing reviewed-work admission exception in `base_fresh.py::admit_base` applies to the target worktree, not the command checkout.
- Keep the current total 180-second admission budget and existing probe budget policy (`docs/SPAWNER.md:220`). Report elapsed monotonic time, a machine-readable wait phase and its last known redacted state. Phase choices come from the actual waits: base fetch, RAM/slot admission, or leg resolution/probe. A deadline before any phase observation uses a named initialization state.

## State and ownership

Host setup owns registration of a user-level launcher. Resolve the configured checkout and supported import/install context independently of working directory. The parent launcher owns deadline and admission receipt; the supervised child owns the last typed wait update. A timeout persists before cleanup and survives a late child exit via `rust/worker-core/src/run/lifecycle.rs`. Keep refused-worktree ownership rules, never remove a continuation, and create nothing for dry run beyond its existing behavior.

## Call paths

- Conditional source inventory starts at `rust/plangraph-cli/src/setup.rs::run_selected` and `::apply`, `rust/pg-spawnd/src/install_check.rs` and the current `tools/plangraph-spawn.py` door. Extend the existing install contract when the production launcher choice is confirmed. Correct `docs/SPAWNER.md` and `skills/plangraph-spawn/SKILL.md` examples after the owning doc PR. Sequence protected release or doc changes after PR #1449's relevant tranche and record the current owner.
- `src/plangraph/spawner/cli.py::main` routes detached CLI and `base_fresh.py::_admitted_spawn` handles the legacy acknowledgment and timeout. Port that handshake, preserving the MCP/admission API semantics. Switch its callers to the same Rust lifecycle then delete the replaced Python. Do not add a shell source file under the freeze.

## Reuse

Reuse repository source validation and preflight, the existing admission state and cleanup logic, and the monotonic lifecycle deadline. Reuse the installed binary setup, with a program entry providing the recorded checkout context, rather than requiring callers to set a Python module path.

## Tests

- `installed_spawner_uses_verified_main_checkout` drives normal setup and the resulting PATH command from a different cwd with no import env and fixtures for a current and stale command checkout. Assert the stale case exits with reason, actual lag and threshold before spawning. The base setup does not cover the named PATH door under these conditions.
- `detached_admission_timeout_reports_last_wait` drives the actual CLI and a fake adapter through each wait phase, then checks the record after a late child update. At base `base_fresh.py::_admitted_spawn` writes the undifferentiated timeout reason.

## Non-goals

Replacing the entire spawner, altering target-worktree freshness decisions, increasing admission time, and switching fleet infrastructure are outside this slice.

## Acceptance

Confirm the production lag limit and whether the existing installed Rust shim can front the legacy command until the Rust acknowledgment port. DEFAULT install a Rust entry fronting the admitted main CLI and port the handshake as a dependency-closed checkpoint. Alternative combine launcher and full native CLI switch when that port is available. Close the caller, host setup manifest and later PR ownership inventory before dispatch.
