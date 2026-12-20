# LE-TRAIN-PUSH-NO-VERIFY-WITHOUT-GRANT

- plan_source. Keeper item `plangraph:LE-TRAIN-PUSH-NO-VERIFY-WITHOUT-GRANT`, supplied batch digest.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `caa6ad295bb37a969f26f53fe28e3cad5f52dae3c5c610a9ae0fe12bbfb2d1fb`.
- tree SHA-256. `42d081b85624b710e5ccfd03a08b06d3468c12470c266181a1c6a13766cc38be`.
- evidence_after_deploy. Record guard refusals and allowed ordinary pushes against a local bare test remote, plus the supported active-grant fixture if routing confirms it.

## Objective

Refuse hook-suppressing pushes to protected lane destinations at the Bash tool boundary unless routing has granted that exact scope.

## Decision sources

- D-6623 and rule 3.55 motivate the guard. LE-TRAIN-PUSH-GUARD-VALIDATES-355-GRANT owns the evaluator and committed row contract. D-7266/D-7267 make queue work the current route, where the evaluator denies bypass. Protected remote branches are `land/*`, `batch/*`, `lane/*`, `train/*` and `codex/batch-*`. See skills/batch-writer/SKILL.md:90.
- Git's `push -h` identifies `--no-verify` as hook bypass and `-n` as dry-run. The item additionally requires screening `-n` and `--dry-run` for protected refs through the same grant policy. Record dry-run screening distinctly from hook suppression. Treat an effective noncanonical `core.hooksPath` as suppression from Git's `-c`, `--config-env`, effective repository/worktree/global configuration, or command-scoped Git configuration including `GIT_CONFIG_COUNT` plus indexed key/value entries, `GIT_CONFIG_PARAMETERS`, `GIT_CONFIG_GLOBAL` and `GIT_CONFIG_SYSTEM`. Reuse the scanner's wrapper handling for `env`, `command`, `builtin`, `exec`, `sudo` and `timeout`, with its existing cwd tracking for repository and worktree overrides. An unresolved wrapper, alias, directory or dynamic option that could change push or hook semantics fails closed. Quoted data and arguments after the option terminator do not become options.
- Use hook event fields `session_id` and `cwd` for trusted binding lookup and `tool_input.command` solely for inspection. Introduce a host-owned `/etc/plangraph/push-guard-sessions.toml` file (schema version 1, records `session_id`, `cwd`, `item`, `expires_unix`) under the ownership and path checks of the grant config. The launching host service populates it from the trusted session ID and single-item roster. Host::writer_command already derives the roster when setting `PG_WRITER_PLAN_ITEMS` (native_writer_host.rs:232). A command-supplied value cannot prove the binding. Missing, expired, mixed-item or mismatched bindings deny suppressed protected pushes. Open for deployment: the launch owner must provision this binding for any authorized legacy sessions. This guard needs no launcher change to enforce denial.

## State and ownership

The Bash guard owns the tool decision. The Rust checker accepts the original tool payload and effective workspace from the hook ingress. Use the existing refusal channel and preserve its exit convention. No new mutable policy state. A force push, mixed destination or unresolved protected destination is denied on the bypass path. Failure to start the evaluator or read authoritative scope denies. Ordinary pushes retain Git's normal pre-push checks.

## Call paths

Run the Rust checker in rust/pg-hook/src/guard_hook.rs::bash_input before replaying the hook payload to tools/hooks/bash_guard.py::main. Use the guarded hook runner and leave frozen Python unchanged. Resolve the repository with `git rev-parse --show-toplevel` and the local branch with `git symbolic-ref --quiet HEAD`. Resolve the configured hook path and origin endpoint using trusted Git, without executing the inspected command.

Read effective config via `git config --get` or `--get-all` for `core.hooksPath`, `remote.pushDefault`, `branch.<branch>.pushRemote`, `branch.<branch>.remote`, `branch.<branch>.merge`, `push.default`, `remote.<remote>.push` and `remote.<remote>.mirror`. Resolve the destination remote from an explicit argument first, then branch pushRemote, remote.pushDefault, branch remote and Git's default selection. Verify the effective endpoint using `git remote get-url --push --all <remote>`. Resolve explicitly supplied refspecs before configured push refspecs and use push.default only when neither supplies one. Support current/upstream/simple when their symbolic source and one exact branch destination can be proved. A missing or ambiguous default, matching, wildcard, mirror, multiple endpoints or mixed refs deny when protected scope cannot be excluded.

Validate each literal destination with `git check-ref-format`. A bypass can consult the grant evaluator only for one positive branch ref on the governed endpoint. Check its current tip with `git ls-remote --refs <remote> <full-ref>` and require a proven fast-forward using local commit resolution and `git merge-base --is-ancestor`, or a successfully proved absent branch. Suppressed protected deletions, force or bulk operations deny. Tags-only operations are disjoint only when their complete destination set is proved to be tags. A URL/path argument is eligible only when its endpoint resolves uniquely to the configured governed endpoint. A suppressed ambiguous push denies. Ordinary pushes retain Git's native hook and existing guard decisions. Any external plan-order template removal stays with its owner.

## Reuse

Call the grant evaluator directly in Rust. Reuse Git's ref/config inspection and the existing hook input and refusal contract. Use a local bare repository to validate which destinations the fixture Git command resolves without contacting production.

## Tests

- `push_guard_refuses_ungranted_protected_destinations` drives the real hook ingress with the suppression cases across all protected prefixes, ordinary allowed pushes, and unprotected scoped pushes. Include nested commands, configured destinations and a mixed refspec.
- `push_guard_requires_trusted_scope_and_propagates_refusal` covers mismatched session/ref, unreadable authority, a force request and the routing fixture's valid ordinary scoped grant. Assert a rule 3.55 refusal and a routing direction.

Add guard cases for effective hook path from Git configuration and wrapper scope, protected deletion and bulk refusal, exact tags-only scope, named-remote selection, current/upstream/simple, matching, and unknown URL destination. Include invalid, missing, expired and wrong-item host session bindings.

Assert that Git's dry-run flags are logged as dry-run screening and that script data containing the same strings does not trigger a push decision.

## Non-goals

Changing the pre-push checks, minting grants, changing Git configuration and reviving train pushes are outside scope.

## Acceptance

Run the Rust guard tests after the evaluator dependency lands. Verify that an external plan-order template, if still live, directs refusals to routing.
