# LE-DOCS-CHECK-CANNOT-SEE-UNCOMMITTED-WORK

- plan_source. Supplied item plangraph:LE-DOCS-CHECK-CANNOT-SEE-UNCOMMITTED-WORK, priority 8, review tier standard. SHA-256 86d7e2c60f0f493374a70fb7dde39a5c9e456f64d82292b3c35d438dcaa6ce6c of the Markdown from Objective through Open questions.
- base commit. 36a2a4fd6ea058e297043422407a084dab7cc8c3
- card SHA-256. ac5b5937cf38aa40d558008cd4fbbb69597592520b447603ebf3787d8d5415b1
- tree SHA-256. 89f7be8fc4de5be367471eb91ef8fbb287bd6608951fba11c42e235458d48fc0
- evidence_after_deploy. After merge, green CI and independent review, the authorized host owner removes the temporary doc-check helper on each of the three hosts. The writer-brief owner removes all references and records the replacement command plus per-host removal receipts, without recording home paths.

## Objective

The existing docs, changelog and capability rule checks the working tree without changing the checkout’s index or object store.

## Decision sources

`pg-policy/src/changelog_docs.rs::run_inner` calls `worker-core/src/changelog_docs.rs::check` and `capability_registry::check`. `workspace_resolver.rs::git_command` clears inherited GIT_* settings. Use a scratch repository with real Git metadata so those calls retain access to the synthetic objects.

Fetched main 43b11372 keeps the check and resolver unchanged. Its CI fixture selector changes do not affect the pg-policy integration target.

## State and ownership

Add mutually exclusive `--worktree` and `--head`. Before creating scratch state, pin source HEAD and explicit base as full object IDs and inspect the real index with `git ls-files -u -z`; any conflict refuses. Initialize a temporary repository with matching object format and on-disk `objects/info/alternates` pointing to the source objects. Seed its own refs, index and HEAD from the pinned inputs. Enumerate real tracked paths including staged adds/deletes and excluded-by-standard-rules untracked paths using NUL-delimited Git output. Stage the effective working bytes, modes, symlinks and deletions into the scratch index, using the source checkout ignore semantics and preserving tracked files that became ignored. A staged deletion followed by an ignored recreation stays deleted. Build a synthetic child of pinned HEAD entirely in scratch. Refuse unsupported nested repository or unresolved submodule state explicitly, and never invoke repository-supplied hooks or filters in scratch. Before publishing a result, recheck source HEAD, the real index fingerprint and candidate tree content from a second observation; fail on any drift.

## Call paths

Use `--cwd` to point the existing committed-rule invocation at the scratch Git repository with pinned base and synthetic head. Use the same docs-map and capability checks, warn-only semantics, and simulated merge path. Keep temporary refs, objects, index, worktree and cleanup inside scratch. Update the writer checklist and the brief command source to call working-tree mode.

- E1. Direct pg-policy committed and worktree paths in a disposable Git checkout.

## Reuse

Reuse the committed rule and Git’s isolated scratch repo, not environment overrides that the resolver removes. Keep the docs and capability evaluation single-source.

## Tests

- X1. E1, changed. cargo target changelog_docs::worktree_check_matches_committed_check_without_writing_git_state. Asserts B1's observable result. Drive binary in a repo with staged, unstaged, untracked, ignored, deleted and conflict cases. Show missing docs rejection before commit, repaired pass, parity after committing identical tree, and unchanged real index/objects. Include a base requiring simulated merge and fixture-induced input drift.

Use the card command in the implementation checkout. Record the selected test count, red on the base, and green on the implementation. Offline fixtures use synthetic inputs.

## Non-goals

The committed invocation and production rule remain the existing interface for CI.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Uncommitted changes and new files are checked, committed parity holds, and real Git state is unchanged. | X1 |

## Dispatch prerequisites

- Held at dispatch false

## Open questions

None.
