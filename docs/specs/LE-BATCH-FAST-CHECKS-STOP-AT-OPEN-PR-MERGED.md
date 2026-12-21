# LE-BATCH-FAST-CHECKS-STOP-AT-OPEN-PR-MERGED

- plan_source. B2 work brief and repository evidence for `plangraph:LE-BATCH-FAST-CHECKS-STOP-AT-OPEN-PR-MERGED`.
- base commit. `08bbad8e9dde3b62bd513b1275136e465722ac7e`.
- card SHA-256. `62b36439ef8ccd1fb48ccda8b55315c28d62867d586e0e9afeab23fb66472c75`.
- tree SHA-256. `d193706536bb0b007e284c23690156b833e84a09a8bf079f84fc4dc42bf6eb44`.
- evidence_after_deploy. Retain the first hosted or installed-hook result that exercises the corrected path.

## Objective

Allow a tranche to carry merges already shared with an open PR while refusing a push that incorporates an unapproved PR parent (`rust/pg-hook/src/pre_push/ancestry.rs::Git::check`).

## Decision sources

- The checked-in lesson records the intended distinction between listed batch parts and unapproved lane merges (`lessons/catalogue.jsonl:75`). Existing exact fold receipts and main and launch ancestry remain authoritative (`rust/pg-hook/src/pre_push.rs::check`, `rust/pg-hook/src/pre_push/parts.rs`).
- A merge that is an ancestor of a foreign PR head is shared with that PR. A parent of that merge does not show that the push incorporated that PR. Continue checking other PR heads against the same merge. A landed parent stays outside the pending range. Continue refusing an actual foreign parent or a historical head of an advanced PR when the merge is outside that PR's history (`rust/pg-hook/src/pre_push/ancestry.rs::Git::pending`, `rust/plangraph-cli/tests/pre_push_open_pr/policy.rs::pre_push_writer_uses_launch_base_and_published_main`).

## State and ownership

The hook uses the existing live or supplied PR snapshot and Git object view. The writer launch boundary is independent and still refuses out-of-range parents (`rust/pg-hook/src/pre_push.rs::offline_check`).

## Call paths

Use `Git::check` for the live bridge and the offline snapshot (`rust/pg-hook/src/pre_push.rs::run_with_prior_ci`, `rust/pg-hook/src/pre_push/snapshot.rs::run`).

## Reuse

Use `Git::contains` for both ancestry directions. Cache the answer by the merge and parent if reusing it. Different merges of the same parent can have different PR ancestry.

## Tests

`stacked_tranche_shares_a_merge_without_folding_the_open_pr` creates divergent descendants of a shared merge through the live bridge. The old rule reports an `open_pr_merged` failure for this fixture. Include a directly merged live PR head among the open PRs as a refusal control.

## Non-goals

Keep the existing exact folded-part grants, writer launch rules and forge fallback (`rust/pg-hook/src/pre_push.rs::check`).

## Acceptance

`cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test pre_push_open_pr stacked_tranche_shares_a_merge_without_folding_the_open_pr` exits zero and runs the named regression.
