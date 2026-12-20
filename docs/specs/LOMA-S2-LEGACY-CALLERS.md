# LOMA-S2-LEGACY-CALLERS

plan_source: Supplied keeper digest, D-6597 and D-6618, and imported design from sol/dec4-s32-writer-admission-seal-0645 at 0ab94bec77cb546948594a252e361b32f50ae806. The import cites batch 80 design v13, D-7133 and D-7149.
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: 154771226a926849e03962e3aaf01560ee9dad99f285dfffa4fb93cc387d4f72
tree SHA-256: 289b9eaffbe39109c9fe4750127da8319afd4a55f380fceca5b48e4d5d8a8f00
evidence_after_deploy: Authority owner supplies the proof-ref receipt. After approved activation, record exact repository, PR, base and head, protected branch ancestry, GO-to-merge time and refusal evidence for each retired caller.

## Objective

Route legacy protected landing requests through the designated merge authority or refuse the caller before it can mutate a protected ref.

## Decision sources

- The imported batch 80 design v13, identified by the `12b26014c50e` digest prefix in the import, assigns protected updates to the land App (M2), binds mode at admission (M3) and requires operator-controlled cutover (M5). D-6597 removes an extra queue or manual step in that design and measures authorization-to-merge. The pinned `AGENTS.md` Branches and landing governs current main with reviewed PRs and the GitHub merge queue. Honor that current rule and repository protection for protected refs. Use compatibility modes only where still authorized by protected policy. D-7133 preserves exact train-head approval and full CI. D-6618 keeps the reviewed adapter path.
- The batch uses its frozen mode from `tools/merge_batch_land.py::cmd_land` and `tools/merge_batch_build.py::frozen_landing` (line 777). New attempts use `src/plangraph/settings.py::landing_mode` through `tools/merge_batch_build.py::landing_mode_of`. For phase finish, use the server-configured repository and checkout described below. Invalid mode fails before an effect.
- The imported client contract is checked at `c167b7227:src/plangraph/planner/github_adapter.py::_land_tested_ff`. An operator-owned absolute executable takes argv repository, positive PR number, full lowercase tested base and distinct full lowercase train head. Its successful JSON receipt binds all four fields and provides a nonnegative integer `go_to_merge_ms`. Reject malformed output, boolean timing, any mismatched field, missing executable and nonzero status. Preserve existing output for landed receipts and append validated timing. The reviewed and deployed LAND-ONE-MERGE-AUTHORITY revision and its proof-ref test are a dispatch prerequisite. Production cutover remains separately authorized.
- D-7149 reportedly retires the data-side `merge-part` at af5ca1cb. Its earlier protected data review reference is 125fda333. These objects are outside the source checkout. Supply and verify the retirement receipt at staffing. If the caller still exists, its owner must retire it for protected refs or pass a bound request through the authority before this item closes.

## State and ownership

The existing batch lease, journal and frozen attempt own exact repository, PR, base, head and selected mode. Keep them through final dependency and CI verification and dispatch (`tools/merge_batch_land.py::land_with_lease`). The merge authority alone owns the protected write. A successful reply also requires protected branch ancestry readback before accounting or cleanup. On lost reply, reconcile the same tuple against ancestry first. If ancestry proves success, settle it once. If the branch moved without the head, return a stale-base refusal. If the base is unchanged and the result is unknown, retain the saved attempt for retry only according to the authority's identical-request replay contract. A refusal or dry run creates no landed evidence. Preserve compatibility for an already merged phase whose read-back matches the requested head.

## Call paths

- `tools/merge_batch.py land` reaches `tools/merge_batch_land.py::push_tested` after the base, CI and lease checks. Delete the direct protected push and use one call line to a Rust caller for that operation. The native caller validates the request, dispatches a bounded invocation, reads ancestry via the existing Git process helpers and returns the bound receipt. Keep the existing settlement and dependency/CI checks through their original call paths. Other modes remain selectable where approved, with existing exact-head CI and queue/protection gates. A missing authority fails closed in its selected mode.
- `pg-spawnd land-go` delegates through `rust/pg-spawnd/src/land_go_shell.rs::Shell::land`. `plangraph land-train` GO dispatch also invokes the batch land command (`rust/plangraph-cli/src/land/go_land.rs:211`). Both must use the same native adapter indirectly, and both retain success reporting only after its outcome is confirmed.
- `src/plangraph/planner/phase_finish.py::_finish_locked` can recognize a same-head prior merge. For a new protected tested-fast-forward phase action, its request lacks a frozen tested train. Immediately after the prior-merge check and before `github.push_branch`, one native call line supplies `{"door":"phase_finish","repo":PG_PHASE_GITHUB_REPO,"root":str(root),"base_ref":base,"head":head,"settings_file":PLANGRAPH_SETTINGS}`. `PG_PHASE_GITHUB_REPO` comes from the same server environment used by `RestGitHub.from_env` (`github_adapter.py:281–283`). `root` is `PG_PHASE_REPO_ROOT` from the keeper door (`src/plangraph/keeper/api_routes.py:318–325`), already passed to `_finish_locked`. No `GitHub` protocol repository property is required. A missing or invalid repository fails closed. The direct `RestGitHub.merge_pr` preflight line sends the same shape with door `phase_merge`, `repo=self.repo`, `root=PG_PHASE_REPO_ROOT`, the actual PR `base.ref` from an existing authenticated GET through `self._request`, and the requested `head`. Pass the direct PR number in `pr` and require the returned PR's `head.sha` to match before authorizing a write. Resolve relative `PLANGRAPH_SETTINGS` exactly as `settings.py::_policy_data` does, using the supplied root or `PLANGRAPH_REPO_ROOT` and the existing ceiling semantics. Absolute paths are used directly. Unset settings use the existing mode default. Use the repository override before the global mode. The protected canonical `main` follows the merge-queue rule in `AGENTS.md`. Any other target requires positive forge protection/readback authority before selecting compatibility. A protected request lacking approved authority or an unresolvable target fails before branch publication, PR creation, merge or evidence. Preserve permitted compatibility and phase role checks.

## Reuse

Keep one batch publish path. Reuse `main_tip`, `in_history`, existing lease and attempt settlement, and shared Rust Git process helpers. Translate the bound client contract from the candidate into Rust under `land`. Preserve the reviewed parallel-train contract, particularly its exact-base and replay conditions. Coordinate dispatch with `LAND-PARALLEL-TRAINS-EXPERIMENT` if its implementation still owns an overlapping batch path.

## Tests

- `batch_tested_ff_uses_exact_authority_receipt` drives the batch CLI with a Rust fixture client and a private bare ref. Assert the exact tuple, one write by the authority, verified ancestry and timing. Make direct pushes or protected PR merges from the driver fail the test.
- `batch_refuses_unbound_or_unobserved_authority_success` covers absent and relative client, tuple and timing mismatch, failure, a stale base and success output with no branch advance. Assert nonzero exit and no settlement or direct fallback.
- `batch_lost_reply_reconciles_exact_ancestry_once` covers an applied effect followed by a lost reply, an unchanged base and a moved base. Assert re-entry keeps the frozen tuple and no duplicate effects or cleanup.
- `landing_journal_cli::spawnd_land_go_uses_the_batch_authority` uses `CARGO_BIN_EXE_pg-spawnd` in the `pg-spawnd` test crate and drives the actual compiled wrapper with a fixture approval and verifies the same tuple and single invocation. No MERGED result for refusal.
- `phase_and_direct_adapter_refuse_protected_new_merge` covers phase and direct adapter on a fresh request without a tested train, same-head already merged readback and permitted PR-mode controls. Assert zero protected writes on refusal and unchanged timing/settlement for compatibility.

## Non-goals

Authority internals, cutover, GitHub rulesets, App credentials, new merge modes, train combination and changes in the separate router data checkout.

## Acceptance

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test landing_legacy_callers --test landing_settlement && cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test landing_journal_cli
```

The Rust integration fixtures invoke normal caller entry points with a local forge or exact command recorder and use isolated refs. Verify the external merge-part retirement in the deployment evidence. The imported spec carried no inline review verdict. Its authority prerequisite, compatibility controls, private merge fixtures and exact tuple checks remain part of this revision.
