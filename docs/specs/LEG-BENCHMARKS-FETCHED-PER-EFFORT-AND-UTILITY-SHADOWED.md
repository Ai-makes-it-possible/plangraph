# Use the same benchmark evidence for serial and paired review

plan_source: Keeper digest for plangraph:LEG-BENCHMARKS-FETCHED-PER-EFFORT-AND-UTILITY-SHADOWED, Plan A3 and the 20 December workstation incident
base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a
card SHA-256: 983e591bba9b7270af749331a20ec82c585eeac60f13f5a31b1d8af075428764
tree SHA-256: 50af5aa79043a22ed4c90e90ccdc752be617a769af76d0c03e674b91dc8eaf5c
evidence_after_deploy: Retain a workstation review store record for one ordinary paired run on a current head, with both exact-head verdicts and the benchmark receipt used at admission.

## Objective

Make a workstation review complete one ordinary required pair using two eligible measured families, with the same per-effort benchmark admission in serial and parallel.

## Decision sources

- Plan A3 reported eight missing-row results in fourteen concurrent calls, followed by passing serial retries. The cause is unconfirmed. Stored workstation run rv1508 records `opencode-go-muse-ember` and `opencode-go-subq-savant` as explicitly unmeasured, 23 other legs missing benchmark rows and four agy authentication refusals. A later run on PR 1515 returned the missing-second-family diagnostic. Treat each label as an observation and retain both catalog and authentication evidence.
- First obtain real benchmark observations on two eligible legs of distinct non-writer families through the existing measurement workflow. Start with the Muse Ember and SubQ Savant review leg identities in `src/plangraph/planner/legs.py:229` and `src/plangraph/planner/legs.py:238` when both still pass the current route and repository tool requirements. Substitute another measured, authorized family if either role or quota policy excludes a candidate. Record the served identity, requested effort, harness, origin, sample count, time, score and measurement receipt. Publish through the existing catalog dataset/import path (`src/plangraph/routing_support/catalog_db.py:33` and `::export_json`). An availability probe supplies liveness only. An explicit unmeasured declaration supplies the gap label only and a valid exact row takes precedence.
- The preferred observation comes from `src/plangraph/routing_support/catalog_schema.sql:84` and `::catalog_benchmark_rows`. Resolve the bound provider-qualified model, effective effort and harness as one tuple. Only the existing compatible legacy identity and columns qualify for legacy replay. Preserve the NULL score as a gap and keep IO, schema, stale rows and authentication as distinct outcomes (`src/plangraph/planner/benchmarks.py::benchmark_for_leg`, `::benchmark_rows_from_db`, `::rank_ineligible`). D-7207 governs the bridges.

## State and ownership

The catalog importer owns observations. Read a catalog generation in one read transaction per admission and return a deterministic content identifier with the source and lookup outcomes. Resolve explicit benchmark files in given order, preserving the current last-source precedence at cell identity and the configured default when no override is supplied (`src/plangraph/spawner/bench_entry.py::benchmark_options`). A missing optional default yields an absent dataset. An unreadable selected source returns the existing benchmark data refusal. Never open a catalog for write during admission. Keep the immutable evidence for the group and each retry on its owning supervisor and pass it through the existing plan/request metadata. A forwarded execution gets the settled leg and receipt. If it replans, it must match the original evidence or return a changed-input reason. Release the read transaction before any booking. A new top-level call can observe a newly published generation.

## Call paths

1. Follow `rust/plangraph-cli/src/review_dispatch.rs::spawn_one_seat` through the supervisor and compatibility branches. The supervisor route and dispatch reach the same service by `rust/pg-spawnd/src/review_part_cli.rs::run` and `::review_parts`. The adapter and Python CLI reach `src/plangraph/spawner/service.py::_route`. Group planning at `src/plangraph/spawner/seat_spawn.py:921` also calls that method. Capture the catalog identity, delegated strictness and exact cells at those boundaries before changing the decision. A parity fixture must reproduce a real input difference or lost evidence rather than assume concurrency corrupts SQLite.
2. Route and spawn CLI option handling replace `benchmark_options` with one call to the Rust options command. Shared planner input uses one Rust call in `plan_spawn` replacing its initial benchmark normalization, gap scan and strict preflight at lines 525–536. The helper accepts the explicit replay rows or resolves the configured source when omitted, exposes the same row shape to downstream readers and returns candidate membership and structured gap rows. Base-injected inputs remain injectable. Include exclusions and role in the request. Ordinary strict paired admission may continue with its measured candidates and must refuse before allocation when fewer than two eligible canonical families survive. Unrelated unmeasured legs remain diagnostic gaps. Preserve explicit global completeness for existing non-paired strict CLI calls. Feed excluded missing candidates into the existing skipped evidence list. Preserve all later liveness, quota, credential, role, tool and writer checks, so real authentication failures remain visible. Keep transport failures distinct from no-row outcomes.
3. For the ordinary review path, use the current operator order for seat selection. Persist utility comparisons through `rust/plangraph-cli/src/route_shadow/mod.rs::compare`, joining the same exact normalized rows. Report sample count and missing coverage beside the shadow comparison. Preserve static caller overrides and tier order. The live completion check runs the installed CLI and supervisor together.

## Reuse

Share the existing Rust read-only SQLite/catalog-view reader in `rust/plangraph-cli/src/route_shadow/input.rs`. Move old argument-loading behaviour to Rust without maintaining two file-loading implementations. Keep the current paired-family allocator in `src/plangraph/planner/seats.py`, the bootstrapped ordinary review approval path and the scoped refusal envelope. The implementation carries one Python invocation line per touched Python entry, with the replaced code deleted.

## Tests

- `paired_review_and_serial_use_the_same_catalog_generation` drives CLI route and the actual pg-spawnd paired dry-run path against a temporary published catalog, with fixture transport and two eligible families. Exercise concurrent mixed requests, one binding that changes the effort, an auth-refused leg and unrelated gaps. Compare the two admission tuples and family set; a missing second family returns no bookings.
- `benchmark_generation_change_is_reported_on_replan` exercises a generation replacement after route and before launch against the same card, asserting a named generation mismatch or reuse of the frozen input and zero starts on mismatch.
- `shadow_compare_joins_exact_effort_without_reordering_review` drives `plangraph route-shadow` and verifies a wrong-harness observation stays missing and replay cannot alter live family preference.

## Non-goals

Extra publishers and activating utility ranking belong to LEG-BENCHMARKS-EXTRA-SOURCES-AND-SPAWN-RANKING-LATER. Changing auth policy, paying for additional providers or making every catalog row measured is outside this slice.

## Acceptance

Run the card checks. On the workstation after deployment, use the normal `plangraph review --seats --repo "$REPO" --base "$BASE" --head "$HEAD"` path on a current eligible head. Record one group and two actual verdicts from distinct non-writer canonical families in the workstation review store, each bound to that head and its selected leg. Store the two measurement receipts and exact-row admissions with the group reference. Dry runs, duplicate families, a missing verdict and an unjoined store record fail this done check.
