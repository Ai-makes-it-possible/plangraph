# CLOSING-PASS-KEEPS-WHAT-IT-READ-ABOUT-A-LANDING

- plan_source. Operator-supplied item plangraph:CLOSING-PASS-KEEPS-WHAT-IT-READ-ABOUT-A-LANDING in the spec-af-2 brief (priority 9, high review). SHA-256 9a67f6b290f4d4e48e5420a406d4dab56d0904a0b07dbd369a20f7a053cba008 (exact supplied title text).
- base commit. 61caf028cf076d466becc73344529453840f04ec
- card SHA-256. 996a729f09ea0516fe16ed0a04662c129bc5ec4a62238f97b768622995a84d0e
- tree SHA-256. 3033ad7f945370444abb4223a9f7eb6267683cee77a0fa2799edf75770f2dddb
- evidence_after_deploy. Compare net-diff reads on two successive closing passes requesting the same landing. Confirm the second pass reuses the complete net diff.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Reuse complete first-parent landing diffs across Keeper closing passes.

## Decision sources

observations.rs::warm_landings reaches python/delivery.rs::warm_delivery_classes before Keeper applies a close. delivery/classify.rs::Landed::read recomputes the first-parent diff every pass. claim/cache.rs::repository_cache already stores immutable data on the Git adapter.

## State and ownership

Reuse the adapter's repository cache boundary with a separate typed net-diff namespace. Key by the adapter repository identity and full landing object ID. Cache an owned copy of the successful Landed payload, including the first parent, changed paths and postimage file IDs and modes. Leave failed and partial reads absent. Bound the net-diff partition to 256 entries and 16 MiB per adapter and evict least recently used entries. Fetch only requested IDs under the interpreter lock. Compute misses in the native worker and merge complete entries into the same bounded dictionary under the lock. Entries survive fast-forwards and ref or settings changes because they describe raw Git objects. Recompute reachability, active settings, contributing commits and revert decisions against the pinned topology every pass.

## Call paths

- E1. observations.rs::warm_landings → python/delivery.rs::warm_delivery_classes → delivery/classify.rs::classify → Landed::read on a cache miss.

## Reuse

Keep claim/cache.rs::classify and its callers' signatures. Factor the adapter namespace lookup from repository_cache for both consumers. Existing claim observations still live in their repository and object-ID namespace. Sharing authored observations with delivery, prioritizing deferred work and distinguishing timeout from failed reads follow separately.

## Tests

- X1. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::scope::tests::closing_pass_reuses_complete_landing_diffs. Asserts B1's result. Call the warming harness twice with the same adapter and a real scratch landing. Assert one net-diff read, newly read objects after a new landing, no share across repositories, eviction and retry after an incomplete read, and current policy and revert results on a warm hit.

## Non-goals

Persistent storage, deferred queues and changes to close refusals are outside this slice.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The same landing avoids a second net-diff read while verdicts still use current topology and policy. | X1 |
