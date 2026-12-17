# LE-MERGED-HEAD-SEATS-BASE-STALE

plan_source: Accepted pipeline plan v1.1, A12 (§12). Keeper key confirmed against the captured item index.

base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430 (main, D-7251)

card SHA-256: d4600c846c816c7c3e91ec7981afa884863e6fde8c56521341c975e083ec349d

tree SHA-256: a49b4eeb00efaefbf7e3fa5a513a02e5d394542f7803d1d843fcf67774bfc25d

evidence_after_deploy: Run a synthetic working-branch trial against a stationary then advanced tracking ref on the deployed writer, with separate read-back from two project checkouts.

## Objective

Base writer admission on a per-project pushed tracking ref and implement the existing ancestry gate in Rust.

## Decision sources

- Accepted plan §12 A12 and D-7251 require writer freshness against a per-project pushed tip. Main Python fetches `refs/heads/<default>` from `origin` (`src/plangraph/spawner/base_fresh.py:41`), as does native setup for main (`rust/pg-spawnd/src/native_writer_base.rs:77`). Both can read the working trial branch of an intermediate checkout. Define the optional operator-owned common-repository Git config `plangraph.writerBaseRef`, one literal canonical pushed tracking ref under `refs/remotes/origin/`. Read it from the trusted registered source checkout's local common config, ignoring system, user, environment and candidate-controlled config. Default branch comes from the registered publication checkout's symbolic tracking HEAD, with pushed main fallback when missing or a lane-only default. Invalid, duplicate or unserved explicit config refuses.
- Resolve the source by registered repository identity and verified origin topology. When a worker's origin is the registered intermediate non-bare checkout, fetch the exact tracking ref `refs/remotes/origin/<branch>` from that checkout into the worker attempt namespace. The intermediate tracks its own upstream independently of its local `refs/heads/<branch>`. For a direct clone of the registered publishing remote, fetch the corresponding branch from that verified remote into the same attempt namespace. Resolve unrecognized or contradictory topology as a refusal. A read-back includes config source, authoritative source kind/ref and full observed and compared commits. Worker placement verifies repository identity and uses the same source kind/ref and observed commit as the owner. Never request the intermediate's working ref as writer authority.
- A typed trusted purpose selects `writer`, `review` or `standalone_legacy` with explicit ref, fetch policy, head, timeout and optional native review basis/run identity. Service-selected writer admission supplies writer purpose, and review/judge or authorized review gateways supply review. Role comes from the admitted run or dispatch entry, never from card fields or an ambient override. Both same-repo review checks (`base_fresh.py:312,343`) use the review result's own default and pin. Preserve review default/source, explicit basis/bundle proof, merge-clean exception and scoped `base_decision` behavior. Existing `plangraph base-fresh REPO` stays a legacy diagnostic, and `--writer --json` exposes the configured writer authority.

## State and ownership

The shared Rust check owns bounded Git subprocesses, a per-attempt pin and an admitted receipt binding repo, purpose, source ref and exact observed tip. For fetch, use an attempt-owned ref to avoid racing read-back of a shared tracking ref. Where existing review callers need cached origin refs, preserve their legacy fetch and cached verification under their existing lock. Keep writer launch pins through worktree/launch handoff and release them on terminal success, refusal, dry run and partial failure. Use the existing per-run native cleanup for stale crash-owned pins. Old resume records without a receipt must re-admit from the verified saved worktree and source, without inheriting an old cached tip. Re-read writer authority at the final process boundary; a changed tip invalidates the old receipt. Renew admission only when exact ancestry still covers the new tip, otherwise report `base_stale` with no worker start. Keep a separate review-main witness for review and proof consumers.

## Call paths

Port the Git ancestry check in `src/plangraph/spawner/base_fresh.py::_check` and writer worktree-base selection to shared Rust. Keep the existing review-only proof validation, scoped waiver checks, persistence and worktree cleanup in the existing wrappers. In `admit_base`, pass actual dispatcher purpose on the single Rust call that replaces the check dispatch, preserving controller-pinned and explicit review inputs. Port the writer worktree base call in `git_guard.py::create` and propagate purpose from `prepare_worktree`. The current `git_guard.py:228` precedes `admit_base` and uses `fresh_worktree_base`, whose `base_fresh.py:139` refuses local main divergence. Create new writer attempts from the verified tracking pin or verified placed/continuation head that satisfies that pin. Leave any ahead/divergent local trial branch untouched. Preserve prior safe fast-forward of an ordinary clean, behind local default, and preserve protected review/legacy worktree checks. Hold the existing worktree creation/reaper lock only around local creation or mutation; retain finished dependency, continuation and cancellation behavior. Apply only the permitted compatibility call lines under `Python-Edit: D-7250`.

Cover the ordinary CLI, Python MCP, supervisor adapter and `runner.py` / `service.py` dispatch (including legacy resume). `sessions.py::_launch_inner` also calls the shared admission (`sessions.py:164`) and uses its trusted launcher purpose. The final ordinary worker process boundary revalidates the same prepared receipt. Native writer `prepare_at` uses the common writer gate before worktree creation; `native_writer.rs:432` skips prepare for landing resume, so check the saved worktree on native resume independently. Replace the hard-coded `origin/main` in normal writer retry refresh (`native_writer_host.rs:616`) with the admitted tracking pin, retaining its mutation lock and merge-conflict semantics. Check again immediately before physical start (`native_writer_session.rs:101`) and on resumed replacement turns after waits. Preserve the explicit merge-repair branch's validated older pin. Review CLI `review_git.rs` continues via Rust `check_ref` using review purpose. `git_guard.py::run_tree` retains tool/supervisor code-tree lease behavior. Affected shared launch paths E03/E06–E11/E18/E23 keep their scope and proof checks.

## Reuse

Reuse native writer `pin_ref`, the existing review-basis checks and result fields, registered source repo resolution, and the one accepted/refused return path of `admit_base`. MAP2 predates A12. The keeper key's older merged-review fix appears in `ecbdc1242` and `0d5cea532`; preserve equivalent review behavior on main and do not cherry-pick the retired Python check. This new writer-start case begins on main.

## Tests

- `writer_starts_during_working_branch_trial_on_stationary_tracking_ref` drives CLI and supervisor MCP and a native worktree. Build publisher, intermediate non-bare clone and worker whose origin is the intermediate. Put a divergent trial candidate on the intermediate's working main while its pushed tracking ref stands still. Exercise configured and default refs, ordinary fresh worktree creation, absent trial changes and a fake worker's actual HEAD. Assert the trial tip, working tree and branch are untouched.
- `advanced_authoritative_ref_refuses_writer_launch_resume_and_retry` moves the intermediate tracking ref after prepare and during resume/retry wait. Cover native landing resume, native retry refresh, the ordinary launch and the actual final start boundary. Assert `base_stale` for the now-stale proposal, no starts and no abandoned pins, and verify that an already-current proposal follows the newly verified authority.
- `writer_base_ref_readback_is_project_local_and_validated` asserts per-project JSON in two repositories including checkout subdirectory/detached contexts, verified direct publication remotes, invalid/unserved/duplicate refs and candidate-controlled config overrides.
- `writer_override_cannot_change_same_repo_review_freshness` drives both ordinary and native review entry paths with the writer override pointing at a different tip. Assert the original review default and exact reviewed proof semantics. Keep native/legacy review basis, verified bundle, placed worktree, cancellation and scoped waiver regressions.
- Replace `base_fresh_fails_closed_when_shared_gate_cannot_start` (`rust/plangraph-cli/tests/base_fresh.rs:135`) with `base_fresh_works_without_python` (real Git fixture, missing `PG_SPAWND_PYTHON`) and `base_fresh_fails_closed_when_git_is_unavailable` (no Git executable, same one-line refusal contract). Preserve existing fetch and Git failure regressions.

## Non-goals

Retain review witness, review-basis pins, authorization and landing-gate behavior. The configured freshness ref does not set the writer's Git diff base.

## Acceptance

Run the focused targets in the card, including the native writer unit cases. The release receipt must show the stationary-tracking launch, moved-tracking refusal and per-project CLI readback.

The card and tree name the complete implementation write set. Add source-to-doc mappings for the new Rust paths. The implementation uses synthetic fixtures. A protected replay bundle remains outside the repository. Any protected gate-path edit requires `Gate-Edit: D-7247`.

Ship with: none (this P10 writer-start repair precedes the batch placement changes)
