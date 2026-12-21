# COMMIT-GATE-RUNS-DOCS-MAP-CHECK

- plan_source. B2 work brief and repository evidence for `plangraph:COMMIT-GATE-RUNS-DOCS-MAP-CHECK`.
- base commit. `08bbad8e9dde3b62bd513b1275136e465722ac7e`.
- card SHA-256. `06b967d70d1a658047d0be9e99b754b2fc3f7bb10291bcac79386c10971eb0c8`.
- tree SHA-256. `20358b65f9be858078686ad3e4491c0732ebc59adea0f08116fa40a90a8de981`.
- evidence_after_deploy. Retain the first hosted or installed-hook result that exercises the corrected path.

## Objective

Refuse commits whose staged tree fails the same Rust docs-map policy as hosted CI (`rust/worker-core/src/changelog_docs.rs::check`).

## Decision sources

The proposed index supplies all source and documentation content. HEAD supplies the comparison base. Detect policy at either endpoint so removing a staged map cannot waive enforcement. Use the existing Rust report's documentation errors for ordinary commits and preserve the writer's combined changelog and docs checks (`rust/pg-hook/src/writer_commit.rs::check_docs`).

## State and ownership

Use `write-tree` and the existing unreferenced `staged_tip` commit. The hook does not change the index or any ref. Use an empty parent tree for an initial commit with staged policy. For merge commits apply documentation policy independently of the trailer exemption (`rust/pg-hook/src/commit_msg.rs::run`, `rust/pg-hook/src/writer_commit.rs::staged_tip`).

## Call paths

Run from the installed `commit-msg` hook for ordinary commits as well as commits with writer scope (`rust/pg-hook/src/commit_msg.rs::install`, `::run`).

## Reuse

Use the shared `check_docs` reporter and `changelog_docs::check` evaluator. Preserve trailer and language policy, and use the actual cleaned message for the writer's range checks (`rust/pg-hook/src/writer_commit.rs::check`).

## Tests

`commit_refuses_missing_staged_docs_mapping` installs the hook and commits through Git without writer scope. It stages new Rust with a changelog entry and lacks its required mapping, even when a valid mapping exists in the working tree. The base accepts it. Stage the mapping and documentation and verify that a retry commits successfully.

## Non-goals

Keep CI, merge queue and writer policy on the existing evaluator (`rust/pg-policy/src/changelog_docs.rs::run_inner`).

## Acceptance

`cargo test --locked --manifest-path rust/Cargo.toml -p pg-hook --test git_install commit_refuses_missing_staged_docs_mapping` exits zero and runs the named regression.
