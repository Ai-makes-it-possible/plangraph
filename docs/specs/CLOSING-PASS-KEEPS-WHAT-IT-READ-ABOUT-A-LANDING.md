# CLOSING-PASS-KEEPS-WHAT-IT-READ-ABOUT-A-LANDING

- plan_source. Operator-supplied item plangraph:CLOSING-PASS-KEEPS-WHAT-IT-READ-ABOUT-A-LANDING in the spec-af-2 brief (priority 9, high review). SHA-256 9a67f6b290f4d4e48e5420a406d4dab56d0904a0b07dbd369a20f7a053cba008 (exact supplied title text).
- base commit. 61caf028cf076d466becc73344529453840f04ec
- card SHA-256. 525f35b6cd6b114afb959eaa3ebcdbbdc9f4b82ebe5aa35262cfdef1299d37f0
- tree SHA-256. b3d255a83b6122e40296db9d9c895a209fe0eb9bc62dbbe697a9c95580fd1366
- evidence_after_deploy. For 24 hours, time comparable passes with the same project and candidate mix. No timeout should surface as landing_diff_unavailable. Measure landing_warm_ms at no more than one quarter of the previous baseline.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Reuse complete immutable landing evidence across Keeper closing passes and retry landings whose read was deferred.

## Decision sources

`rust/plangraph-cli/src/keeper_policy/refresh_preview/observations.rs::warm_landings` warms all selected SHAs each generation. `python/delivery/classify.rs::classify` drops failures through `filter_map`. The per-project movement guard landed in `e459604bb`.

## State and ownership

Own a process-local cache in the Rust Keeper refresh path, partitioned by project, repository identity, default ref and effective classification settings. Cache complete commit-local observations and net diffs by full object ID. Retain completed entries across fast-forward passes, invalidate a partition on a settings change or a non-fast-forward tip, and bound it to 4,096 entries and 64 MiB total with least recently used eviction. Recompute reachability, history filters, fixed-revision policy and later reverts from the pinned tip. Publish complete rows only. Distinguish `landing_not_read_yet` for exhausted budget from `landing_diff_unavailable` for an attempted read that failed independently of the budget. Service previously deferred SHAs oldest first within their project, then new work, and drop deferred SHAs no longer requested. A partially warmed candidate with a relevant pending landing stays pending, including when forge lookup yields no PR.

## Call paths

- E1. `observations.rs::warm` → `python/delivery.rs::warm_delivery_classes` → `python/delivery/classify.rs::classify` → automatic close proof and refusal.

## Reuse

Use the existing pinned topology, object reader, generation timing and per-project hold. Build a temporary Git history through the existing delivery harness.

Add the source-to-document mapping named in each new docs-map tree row.

## Tests

- X1. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::scope::tests::warming::closing_pass_reuses_complete_immutable_landings. Asserts B1's result. Count reads across an unchanged tip, a new merge, a revert, a configuration change and a rewritten tip.
- X2. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::scope::tests::warming::deferred_landing_is_first_next_pass_and_partial_reads_are_never_cached. Asserts B2's result. Force a zero budget and a partial Git read. Assert distinct refusal codes and correct next-pass recovery.

## Non-goals

Disk persistence and manual closes belong outside this repair.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A repeated pass reads zero immutable landings, a new merge reads only new objects, and invalidation and revert checks work. | X1 |
| B2 | E1 | Deferred work resumes first and incomplete or failed reads never grant proof. | X2 |

The card's check command passes.
