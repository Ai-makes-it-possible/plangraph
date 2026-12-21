# SESSION-AUTO-CLOSE

- plan_source — Supplied keeper item `plangraph:SESSION-AUTO-CLOSE`, batch sb13-1102, 2026-12-21 12.33 UTC.
- base commit — `38e38aaee`.
- card SHA-256 — `63c7a0698c2b97b9f8e744399e2e182128e88008c6b49d8fc8e7afef7e84c776`.
- tree SHA-256 — `677d1b89faf5ab03dfce1abb03c80073649107a0ecc7de0c666bb08d57ba3935`.
- evidence_after_deploy — Required. Record the workstation paired logs and per-host reaper coverage with the approved rollout evidence.

## Objective

Verify code-driven fleet stop, same-session resume and slot release as one lifecycle.

## Decision sources

D-1851 and D-2442 establish the lifecycle outcome. D-6826 establishes the separate slices. The older background-Claude reaper in docs/session-reap.md:1 and the stop-only pg-session-resume behavior in docs/SESSION-LIFECYCLE.md:1 cover subsets of this gate.

## State and ownership

The launcher owns runtime identity, the stop engine owns the resumable marker, deliver owns findings publication, and the resume engine owns receipts. Each proof row refers to the same lane and accepted launch identity. A stopped marker releases capacity while preserving the lane’s ownership.

## Call paths

E1. Combine the contracts from S1 through S5, SESSION-CLOSE-FINDINGS-CONTRACT, SESSION-CLOSE-LAUNCH-WRAPPER, SESSION-CLOSE-RESUME-ON-FINDINGS and SESSION-CLOSE-SYSTEMD-TICK-TEST. S2 owns workstation activation. Exercise DONE, fixture findings, the idle threshold and allowlisted roles, then prove feeder classification. Count exactly one stop and one resume per tested transition, with name, age, reason and RAM measurement or explicit unknown.

## Reuse

Use docs/SESSION-LIFECYCLE.md for this final evidence index and the slice owners’ tests and operational evidence. The parent closes only after its dependent end-to-end behavior is witnessed.

## Tests

Acceptance uses the existing checks and the recorded operational evidence below.

## Non-goals

Keep implementation with the slices. The attended predecessor path is already handled by rust/pg-spawnd/src/session/restart/successor.rs::run.

## Acceptance

B1. The index records the exact deployed revision, workstation stop and matching findings resume and acknowledgement, plus idle, allowlist and feeder evidence. The cited test summaries and live logs must be reproducible from their recorded source.

Run `cargo test --offline --locked --manifest-path rust/Cargo.toml -p pg-session-resume`.

## Open questions

- Q1. Which host rollout closes the fleet gate? A (default) Stage the workstation canary first and require evidence for each supported host before fleet closure. B Close on the workstation canary and explicitly transfer the per-host rollout to a separately authorized item.
