# OVERSIGHT-ALARMS-FOR-LANDING-AND-WRITER-HEALTH

plan_source: supplied keeper digest for plangraph:OVERSIGHT-ALARMS-FOR-LANDING-AND-WRITER-HEALTH and D-7266 and the protected-main operating model
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: b89cef63ac924ad7241208b8539a8c9bc78d2c9d28a9dbe62040f6ae16bef16d
tree SHA-256: ee31848a0070a677e5b9c194ba8687a9bf7ea1997a6ce478ec38986654502f0b
evidence_after_deploy: Show both inbox roles receiving queue, writer and review findings and resolving a recovered observation.

## Objective

Detect stalled queue landings, anomalous provenance, short writer runs, overdue reviews, excessive CI attempts and stalled Keeper closures.

## Decision sources

D-7266 and `AGENTS.md::Branches and landing` retire shared integration branches for new work. In `rust/plangraph-cli/src/oversight/checks.toml`, retire `landing.train-age` in favor of `landing.queue-stall` and `landing.train-provenance` in favor of `landing.queue-provenance`. Preserve those historical findings for readback and stop scheduling their legacy predicates for current work. Use the new IDs in configuration, emitted findings, dedup templates (`<check>:<host>:<subject>`) and CLI fixtures. Keep `writer.early-end`, `writer.review-hold`, `landing.ci-per-item` and `keeper.close-age` under their current IDs. Use the protected branch and GitHub's Tests workflow for the queue (`.github/workflows/tests.yml:8`, `:135`, `:1709`).

Review r1 muse: rejected, the pinned queue has no authorized bypass record to accept. `docs/specs/LAND-FREEZE-ON-RED-MAIN.md::Decision sources` reserves native recovery exceptions for LAND-RED-MAIN-EXCEPTION-RECEIPT-DESIGN. `rust/plangraph-cli/src/land/main_state.rs::admit` recognizes the legacy `EXCEPTION:main-red-fix` for legacy state admission only. Do not accept it, an admin actor, a label or a PR-body assertion as native queue provenance. If a separately approved exact-head exception format lands before implementation, its integration is a follow-up. This slice reports confirmed non-queue landings.

## State and ownership

Reuse runner observation state and durable findings. Track the oldest continuously eligible head from the first complete observation and reset it when the head changes or loses eligibility. Report a stall after six hours with eligible work and neither a verified landing during that interval nor an observed recovery. Alert immediately on a confirmed main update with neither queue provenance nor an authorized documented exception. Treat forge/API gaps as incomplete and keep prior findings open. Keep `writer.early-end` at three runs per reason in one hour, each under two turns. Use the review run's recorded deadline when present and the configured one-hour default otherwise. Count distinct closed item keys and report the existing configured priority-ten close-age threshold and hourly count.

## Call paths

For `landing.queue-stall`, use the existing exact-head acceptance and CI projection without its alpha-membership predicate (`oversight/checks/operational_sources.rs::ready`). Use a complete set of eligible protected-main heads. The first complete sighting starts each `(PR number, head SHA)` clock, and a verified landing within the interval resets the elapsed stall age. Emit the offending numbers and heads after six hours of continuous demand.

For `landing.queue-provenance`, establish the range using the observed previous and current `main` tips on the configured repository. For each merged PR require `merged == true`, `merged_at`, `number`, `head.sha`, `base.ref == main`, `base.repo.id` and a `merge_commit_sha` reachable on that observed first-parent path. Read `tests.yml` run and attempt objects from that same repository. Require `event == merge_group`, `repository.id == base.repo.id`, the configured `workflow_id`, `id`, positive `run_attempt`, `check_suite_id` and `head_sha`. Compare `head_sha` to the landed `merge_commit_sha`, never to the PR branch's `head.sha`. A multi-PR group may bind an earlier landed commit via the same first-parent segment ending at the landed candidate SHA only if the run's `pull_requests[]` binds each PR number and exact `head.sha` to that group unambiguously. Read that attempt's jobs (`rust/plangraph-cli/src/land/main_gh.rs::attempt` for the attempt/job API pattern) and require the exact `ci-gate` job with `status == completed` and `conclusion == success` before the landing. A later rerun cannot retroactively provide proof. Treat missing membership for a grouped candidate, incomplete forge results or an unavailable commit range as incomplete, and retain prior findings. On complete evidence, report a landed update with no qualifying queue provenance, with PR, landed SHA and run/job identifiers when available.

For `landing.ci-per-item`, start with `throughput::items_landed`'s completed half-open UTC interval `[start, end)` and distinct item keys. Fetch per-attempt metadata and jobs, with identity `(run.id, run_attempt)` and one count per identity, including reruns. Include the configured Tests workflow on `merge_group` for protected `main` and `push` to `main`, including failed or cancelled attempts that started. Exclude PR, draft-only, dispatch and unrelated workflows. For a queue run with a verified landing, charge every attempt started by the landing to that landing timestamp, including a run created before `start` whose candidate landed inside the interval. Fetch those runs by their candidate SHA independently of the in-window run listing. Attempts after landing, main push attempts and queue attempts with no verified landing use the attempt's `run_started_at` (`created_at` only for the original attempt if its start is absent and the jobs attest execution). A queue attempt associated with a known landing outside the window does not count inside it merely because it started there. Deduplicate after combining both queries. Missing attempt ranges or ambiguous binding make the observation incomplete. Report the counts by event and their ratio, report positive attempts with zero delivered items as zero delivery without division, and alert above one when the denominator is positive.

Use the existing `oversight run --due` and both configured inbox roles. Keep writer and Keeper rules independent of queue and CI source health.

## Reuse

Use `operational_sources::forge`, `operational_sources::runs`, `operational::closures` and `throughput::items_landed`. Reuse paginated coverage checks and `inbox::Inbox::observe_with_coverage`, and use the repository's existing forge evaluation for exact queue-eligible heads. Preserve findings from writer and close checks independently of forge faults.

## Tests

Add `due_queue_stall_uses_current_ready_heads`, `due_queue_provenance_requires_structured_proof` and `due_ci_pressure_counts_attempts_once_in_the_landing_window` through the scheduled CLI. Assert the new IDs and absence of legacy evaluation on the current path. Provenance cases cover exact queue success, a PR head mistakenly treated as the queue SHA, grouped coverage, wrong repository/workflow, a failed gate, a success only after landing, complete non-queue landing and incomplete evidence. Check half-open boundaries, a merge group created before the interval and landed inside, a run started inside but landed outside, an overlapping query, a rerun, zero delivery and excluded events. Retain early-end and overdue-review fixtures and assert both recipient views.

## Non-goals

Queue enforcement, new time-series storage, scheduling the legacy Keeper digest, and restarting the retired integration train.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test oversight_operational` and the operational unit tests (`cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --lib oversight::checks::operational`). A pinned replay must attribute all six signals to their underlying heads, runs or item keys and retain a finding when its evidence source is temporarily incomplete.
