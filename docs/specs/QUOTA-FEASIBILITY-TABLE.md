# QUOTA-FEASIBILITY-TABLE

- plan_source. Supplied sb3 order from pipeline-plan-1100 via attended-impl-1101 on 2026-12-21 at 10.33 UTC. SHA-256 75ae011f6c9cb63fb2ed9f6b67c41628622e963471bb5a98969b9c1f608d89e5 identifies the supplied order locator, key and item title.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. da574a70f1bc973d5ea3c85da669f23f1beb0519a1a9d9ad64c145a79cb9ff34
- tree SHA-256. 78e78bf771253051fcaded62df9de501962a78a5813f65572bb730bf00d0a81a
- evidence_after_deploy. Publish the dated private evidence article, retained queries, source window and input counts. Repeat the same report after each wave and keep unsupported windows in the table.

## Objective

Report per-subscription-window feasibility at 500 and 1,000 landed commits per day, with explicit unknown outcomes where observations cannot support attribution.

## Decision sources

- Start after `THROUGHPUT-TELEMETRY` (landed in `ccf0887f5`). Reuse the lossless `throughput_quota_sample` store with provider, opaque account, window key, reset, observation time, percent and conflict flag (`throughput/subscriptions.rs::store`). Use verified committed landing membership as the denominator. Use the attempt's actual served account only when a stable provider and connection are witnessed and bind to that run and attempt.
- Group ordered observations by provider, connection, window, and exact reset. Join attempt intervals by account and time, deduplicate run attempts and verified landed commit identities, and retain excluded counts. A window spanning reset, a gap or conflict, unknown overlapping traffic, attribution to more than one possible account, missing reset, a missing denominator or unsupported provenance yields unknown where it could change the result. An evidenced full pool is a different case from a missing measurement. Multiple legs on one account yield an account-level rate.
- Open question. Who supplies the authoritative connection witness? Default option is an additive owner-published witness keyed by run and attempt, carrying the actual provider connection in the same namespace as the quota feed. Project it into the Rust telemetry attempt row. The other option is a Keeper attempt-field extension only after its Rust write path and the serving connection's authoritative source are approved and scoped. At this base `throughput/subscriptions.rs::comparison_scope` explicitly reports missing attestation and `schema_pg.py` carries no connection on attempts. Do not infer an account from a model or configured default. Keep missing account rows unknown and treat approval for the witness producer as a prerequisite to measured outcomes.
- Open question. Which scenario definition should the wave use? Default option is an account-level projection using the wave's observed share of landed commits and percentage-point consumption per attributed commit, with as-of time pinned to the last valid sample and coverage limits declared. The other option is an explicit declared future account allocation, shown separately as conditional. Ask the evidence owner to approve interval and coverage criteria before grading a measured outcome. Never turn percent into token capacity.

## State and ownership

The existing exporter owns quota snapshots read-only. The Rust collector owns a nullable connection witness and reusable attempt identity in its persisted telemetry, with conflict detection and idempotent import in the existing SQLite transaction. Existing rows with no witness remain readable and unknown. No data is copied back to OmniRoute. The article owner keeps raw evidence private and uses the existing evidence-acquisition and evidence-article formats. Publish only suitably redacted method and contract in the public docs.

## Call paths

- E1. `plangraph throughput export-quota REPO_CHECKOUT` publishes original observations (`throughput/subscriptions.rs::export`).
- E2. `plangraph throughput collect` and `tick` join verified landing and attempt facts (`throughput.rs::collect`, `throughput/database.rs::Db::store`).
- E3. `plangraph throughput report` renders the data for the article (`throughput/report.rs::Db::report`).

## Reuse

Use the current export and original sample storage, attempt reader `throughput/runs.rs::Inputs::load`, landing attribution and the read-only reporting transaction. Keep consumed percentage points and observed landings traceable to source rows. Estimate days to exhaustion only with a supported positive rate. Compare exhaustion time with the reset and show days or reasoned unknown at each requested pace.

## Tests

- X1. E1, changed. cargo target throughput::quota_feasibility_reads_original_account_window_samples. Asserts B1's result that the raw sample export preserves equal-time observations for distinct accounts and exact reset partitions.
- X2. E2, changed. cargo target throughput::quota_feasibility_joins_verified_attempt_accounts_and_leaves_gaps_unknown. Asserts B2's result that the collector joins matching receipts exactly once and holds missing, conflicting and cross-account attribution unknown, including legacy rows.
- X3. E3, changed. cargo target throughput::quota_feasibility_reports_both_rates_from_pinned_observations. Asserts B3's result that the same report emits both rates per window with deterministic lasts, exhaustion-before-reset and unknown cases.

## Non-goals

No subscription automation, added budget policy, guessed token capacity, or Python schema changes.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Raw history retains identities and reset boundaries needed for the projection. | X1 |
| B2 | E2 | Only established account and landing joins contribute to measured rates. | X2 |
| B3 | E3 | Each window has two reproducible scenario outcomes with traceable inputs. | X3 |
| S1 | E3 | A private evidence article carries the table and is refreshed after each wave. | judged E3: requires actual wave observations / article contains both rates, counts, unknown reasons and repeatable queries / private evidence folder |

Run the card's check command. Record the live acceptance rows through the authorized rollout owner.
