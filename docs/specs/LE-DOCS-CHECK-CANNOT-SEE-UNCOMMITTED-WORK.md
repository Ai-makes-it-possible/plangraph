# LE-DOCS-CHECK-CANNOT-SEE-UNCOMMITTED-WORK

- plan_source. Supplied item plangraph:LE-DOCS-CHECK-CANNOT-SEE-UNCOMMITTED-WORK, priority 8, review tier standard. SHA-256 61e7aad278e7b65b871ec27fcbe342d74fccf43bffd33f683d8594944c56758c of the Markdown from Objective through Open questions.
- base commit. 36a2a4fd6ea058e297043422407a084dab7cc8c3
- card SHA-256. 7f5ea7eaad19dd279263df47eda71004b0b37202ff8eab8b08df8b77cbdc389f
- tree SHA-256. 82a470b5f4d3b65e693693147c8c06af707647b1dccf9988d29a50321dca3076
- evidence_after_deploy. The fixture verifies the writer-side command without deployment. Host script retirement has separate rollout evidence.

## Objective

The changelog, docs map and capability checks can validate the working tree before commit.

## Decision sources

`pg-policy/src/changelog_docs.rs::run_inner` currently passes a committed head to both checks. Define `--worktree` as the final working tree checked with exactly the same base-side mapping and merge rules as a proposed commit. Reject a simultaneous explicit `--head`.

## State and ownership

Create a scratch object directory with the clone’s object store as a read-only alternate and use a private index seeded from HEAD. Stage final tracked worktree bytes and non-ignored new files into that index. Refuse unresolved index conflicts first. Build a scratch tree and synthetic commit with HEAD as parent and no refs, hooks or worktree writes. Scope Git environment overrides to child commands only. An RAII temporary directory owns the scratch index and every generated object, including the existing rule’s simulated merge objects. No live index bytes or clone objects are created or changed.

## Call paths

In `run_inner`, invoke the same compiled check in a child with the temporary commit as its head and the supplied base. Pass through today, cwd and warn-only normally. Batch writers use the documented mode from their checkout.

- E1. pg-policy --check-changelog-docs through its existing Git fixture.

## Reuse

Reuse the complete existing `changelog_docs::check` and `capability_registry::check` through the same command. `writer_docs_map_snapshot.rs::load` still reads the exact tree judged by the existing evaluator.

## Tests

- X1. E1, changed. cargo target changelog_docs::validates_targets_and_hashes_at_the_committed_revision. Asserts B1's observable result. A staged source and an unstaged or new source both require docs. Adding the docs and eligible metadata without committing fixes the check. The subsequent commit gives the same verdict. Index and object database contents are byte-identical across the working-tree check.

## Non-goals

Proposed follow-up DOCS-WORKTREE-RETIRE-HOST-SCRIPTS replaces deployed hand scripts and any externally stored brief templates.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A staged source and an unstaged or new source both require docs. Adding the docs and eligible metadata without committing fixes the check. The subsequent commit gives the same verdict. Index and object database contents are byte-identical across the working-tree check. | X1 |

Mechanical check runs the exact existing cases listed in the card. Extend the changed cases before implementation and record their failing and passing results.

## Dispatch prerequisites

- Held at dispatch false

## Open questions

None.
