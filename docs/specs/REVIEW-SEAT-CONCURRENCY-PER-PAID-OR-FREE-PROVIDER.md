# REVIEW-SEAT-CONCURRENCY-PER-PAID-OR-FREE-PROVIDER

- plan_source. Operator item Review seat concurrency is set per provider and plan from measured rate limits, and paid opencode-go legs are not capped by the free-tier rule SHA-256 a841a2c992c5597798757e24c0436d530ffe9bf1cd0c44c528fb216773f4f353
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. f32cb6da244c05402c4ad2ad29a032475dbddf2164d77df6e8f62ae23df2809e
- tree SHA-256. f4e09cfec83708ba411e38f608a49d2cfdd7a3e3c76119a2ee55dba1c521686f
- evidence_after_deploy. Read placed-host terminal run records for 24 hours. Publish provider-plan occupancy, review count, capacity fallback count, and zero terminal seat_queue_timeout outcomes. Include a period with concurrent demand.

## Objective

Admit concurrent review seats using measured provider-plan budgets and select an eligible alternate when a budget fills.

## Decision sources

- The source title in the sb2 handoff of 2026-12-21 at 10.33 UTC is “Review seat concurrency is set per provider and plan from measured rate limits, and paid opencode-go legs are not capped by the free-tier rule”. The header digest covers the UTF-8 title with its trailing newline. The supplied Why, How and Done govern the scope.
- `catalog/ai-registry.json:2025` records the free-account 429 evidence for three concurrent Muse workers on 2026-09-27. Retain the conservative free cap of one per model until measurements justify a different value. Catalog budget rows bind canonical provider and plan to positive limits and dated probe evidence. A free row additionally binds the canonical model. Resolve aliases before computing the key.
- `tools/autoos-agent.py` from the item is absent at the pinned base. Runtime ownership is the Rust path in `rust/pg-spawnd/src/seat_admission.rs::admit`; the Python route policy is an adapter input.
- Use actual `opencode-go` account-plan evidence for Muse, SubQ, DeepSeek and Kimi. Report attempted concurrency, successes and 429s per tested group and date. Fixture counts demonstrate allocation only.

## State and ownership

- Serialize capacity count and reservations on the same pool key. Count in-flight reservations and live owners once each, including different paid models in the same pool. Charge retries to the replacement pool, releasing the previous grant only when process ownership is settled. Preserve stale-reservation reclaim and handle mixed old and new run records without double counting.
- Persist the chosen pool key on the reservation and run record. Compute provider-level occupancy from the same snapshot used for admission. No eligible capacity returns a structured capacity reason with counts and elapsed wait.

## Call paths

- E1. `rust/pg-spawnd/src/placement.rs::route` projects catalog-backed policy onto an automatically placed review. `rust/pg-spawnd/src/seat_admission.rs::admit` and `::reserve_now` enforce it for initial, split, selected and retry seats.
- Try a legal alternate pool or family before waiting behind a full pool. Same harness is viable when its pool differs and existing distinct-family and explicit pin rules permit it. Serialize shared catalog edits with Hydrogen order and the max-leg item.

## Reuse

- Keep `rust/pg-spawnd/src/seat_occupancy.rs::occupied` and the `Reservation` lifecycle. Inspect the off-main commit `1491ac83e` for reusable Rust capacity work and revalidate against this base. Use `rust/pg-spawnd/src/seat_fallback.rs::start_seats` for coverage-preserving fallback.

## Tests

- X1. E1, changed. cargo target review_seat_capacity::six_concurrent_reviews_share_paid_budget_and_fall_through. Asserts B1's six live fixture reviews across providers without seat_queue_timeout, contention within the Go plan, independent free-model limits, and reported occupation
- X2. E1, changed. cargo target review_seat_capacity::review_capacity_releases_after_refusal_finish_and_retry. Asserts B2's accurate counts and no leak or double-charge on refusal, finish, and replacement

## Non-goals

- Keep explicit pinned-seat refusal and eligibility rules. Require Rust tests and keep Python frozen.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The fixture verifies six live fixture reviews across providers without seat_queue_timeout, contention within the Go plan, independent free-model limits, and reported occupation. | X1 |
| B2 | E1 | The fixture verifies accurate counts and no leak or double-charge on refusal, finish, and replacement. | X2 |

`cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test review_seat_capacity`

Update the affected entry-point documentation in `docs/SPAWNER.md` as required by the committed documentation map.

Map the new Rust sources and tests to the corresponding guide with the source-keyed fragments in the write set, using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`.

## Open questions

- What cap is sustainable on the placed Go account? Options are a positive conservative limit from bounded probes or leaving the row unavailable pending measurements. Default to the latter until measured. Is the same account shared across hosts? Options are proven host-local budgets or account-wide coordination. Default to requiring account-scope evidence before choosing the scope.
