# OVERSIGHT-ALARMS-FOR-LANDING-AND-WRITER-HEALTH

plan_source: supplied keeper digest for plangraph:OVERSIGHT-ALARMS-FOR-LANDING-AND-WRITER-HEALTH and D-7266 and the protected-main operating model
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: 5db50f1c0a7fd49c717d5c4c30e987c8313420186b45b49d50a8dc511b3cadfe
tree SHA-256: ee31848a0070a677e5b9c194ba8687a9bf7ea1997a6ce478ec38986654502f0b
evidence_after_deploy: Show both inbox roles receiving queue, writer and review findings and resolving a recovered observation.

## Objective

Detect stalled queue landings, anomalous provenance, short writer runs, overdue reviews, excessive CI attempts and stalled Keeper closures.

## Decision sources

D-7266 and `AGENTS.md::Branches and landing` retire shared integration branches for new work. The baseline already samples all six symptoms in `oversight/checks/operational.rs::evaluate`, but its first two checks require alpha and land-train receipts. Use queue-eligible exact heads to measure demand and the forge's protected-main merges and `merge_group` checks to measure current landings (`.github/workflows/tests.yml:8`, `:135`, `:1709`). Historical tranche activity remains scoped by the migration ledger. An ordinary queue landing needs the native queue proof. An explicitly authorized bypass needs the corresponding recorded authority. Branch names, commit subjects and author names cannot establish provenance.

## State and ownership

Reuse runner observation state and durable findings. Track the oldest continuously eligible head from the first complete observation and reset it when the head changes or loses eligibility. Report a stall after six hours with eligible work and neither a verified landing during that interval nor an observed recovery. Alert immediately on a confirmed main update with neither queue provenance nor an authorized documented exception. Treat forge/API gaps as incomplete and keep prior findings open. Keep `writer.early-end` at three runs per reason in one hour, each under two turns. Use the review run's recorded deadline when present and the configured one-hour default otherwise. Count distinct closed item keys and report the existing configured priority-ten close-age threshold and hourly count.

## Call paths

In `oversight run --due`, ingest the same-repository protected-main PR heads and required checks, merge-group candidate evidence and main update records. Bind findings to PR, head or run IDs. Deduplicate CI runs by workflow run ID and attempt across the same 24-hour interval and report queue and post-merge test attempts with event breakdown. Exclude draft-only preflight signals. Compare to the distinct landed item count from `throughput::items_landed`. Zero items and positive attempts produce a zero-delivery finding without division. Report a ratio above one when the denominator is positive. Existing hand-cut train findings remain interpretable for old evidence. Route current findings to both `attended-impl` and `routing` with the existing runner and inbox.

## Reuse

Use `operational_sources::forge`, `operational_sources::runs`, `operational::closures` and `throughput::items_landed`. Reuse paginated coverage checks and `inbox::Inbox::observe_with_coverage`, and use the repository's existing forge evaluation for exact queue-eligible heads. Preserve findings from writer and close checks independently of forge faults.

## Tests

Add `due_queue_stall_uses_current_ready_heads`, `due_queue_provenance_requires_structured_proof`, and `due_ci_pressure_counts_attempts_once_in_the_landing_window` through the scheduled CLI. Fixtures exercise zero delivery, unauthorized and approved bypass, a normal queue merge, replaced heads, partial coverage, recovery at threshold boundaries and both recipient views. Run the existing early-end and overdue-review routing fixtures.

## Non-goals

Queue enforcement, new time-series storage, scheduling the legacy Keeper digest, and restarting the retired integration train.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test oversight_operational` and the operational unit tests (`cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --lib oversight::checks::operational`). A pinned replay must attribute all six signals to their underlying heads, runs or item keys and retain a finding when its evidence source is temporarily incomplete.
