# SESSION-AUTO-CLOSE

- plan_source. Supplied keeper item plangraph:SESSION-AUTO-CLOSE, batch sb13-1102, 2026-12-21 12.33 UTC. Brief SHA-256 3e877a3704b3561587b0539ced6326bd282df9be537d1538e94341fe95e7c300
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. fdbcd87a92f11d58981db5e2d04f949f741d769aa9707d2195dcbcfa0e10883e
- tree SHA-256. 7cfe221d6eb0dbc328122f70a4dee316b1f7b57e5914b9e5443c95072a3058ea
- evidence_after_deploy. Required. Record the workstation paired logs and per-host reaper coverage with the approved rollout evidence.

## Objective

Verify code-driven fleet stop, same-session resume and slot release as one lifecycle.

## Decision sources

D-1851 and D-2442 establish the lifecycle outcome. D-6826 establishes the separate slices. The older background-Claude reaper in docs/session-reap.md:1 and the stop-only pg-session-resume behavior in docs/SESSION-LIFECYCLE.md:1 cover subsets of this gate.

## State and ownership

The launcher owns runtime identity, the stop engine owns the resumable marker, deliver owns findings publication, and the resume engine owns receipts. Each proof row refers to the same lane and accepted launch identity. A stopped marker releases capacity while preserving the lane’s ownership.

## Call paths

- E1. Combine the contracts from S1 through S5, SESSION-CLOSE-FINDINGS-CONTRACT, SESSION-CLOSE-LAUNCH-WRAPPER, SESSION-CLOSE-RESUME-ON-FINDINGS and SESSION-CLOSE-SYSTEMD-TICK-TEST. S2 owns workstation activation. Exercise DONE, fixture findings, the idle threshold and allowlisted roles, then prove feeder classification. Count exactly one stop and one resume per tested transition, with name, age, reason and RAM measurement or explicit unknown.

## Reuse

Use docs/SESSION-LIFECYCLE.md for this final evidence index and the slice owners’ tests and operational evidence. The parent closes only after its dependent end-to-end behavior is witnessed.

## Tests

The card checks the versioned result available to the worker. Closing the item also requires the operational evidence below.

## Non-goals

Keep implementation with the slices. The attended predecessor path is already handled by rust/pg-spawnd/src/session/restart/successor.rs::run.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The index records the exact deployed revision, workstation stop and matching findings resume and acknowledgement, plus idle, allowlist and feeder evidence. The cited test summaries and live logs must be reproducible from their recorded source. | judged: fleet proof requires staged deployment / the index binds all slice results to the accepted rollout / authorized lifecycle logs and per-host receipt references |

Run the card’s check command: `cargo test --offline --locked --manifest-path rust/Cargo.toml -p pg-session-resume`.

## Open questions

- Q1. Which host rollout closes the fleet gate? A (default) Stage the workstation canary first and require evidence for each supported host before fleet closure. B Close on the workstation canary and explicitly transfer the per-host rollout to a separately authorized item.
