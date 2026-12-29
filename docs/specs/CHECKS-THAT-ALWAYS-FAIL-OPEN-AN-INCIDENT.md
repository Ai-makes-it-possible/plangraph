# CHECKS-THAT-ALWAYS-FAIL-OPEN-AN-INCIDENT

- plan_source. SHA-256 8ac5179d5cc5dbec12c26f5ec925ea24ad8ceaab635b89bd17c8923084bc72fc of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. 00e976ab3578750ad0fccff4372264c01b03a3b2b7d26456b516106aa60206dc
- tree SHA-256. f38f0142d0fc6d6c2a7c58622738ed165b271bb5bf33b018832188c7eda33a79
- evidence_after_deploy. On one authorized host verify one synthetic cause opens and ends its incident. For both role inboxes, compare open rows to distinct causes and verify each red check has an owner and item.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Show one open inbox row per cause with its count, first time, owner and Keeper item.

Serves. WISH-PIPELINE-RUNS-BY-ITSELF.

Chain. Oversight checks produce covered observations. The inbox groups causes for operators.

Takes in. Check observations and existing incident ownership.

Gives. One open row per cause and a deletion candidate list.

Replaces. Separate open display rows for findings with the same cause.

## Decision sources

Source summary. R5 and O12 of pipeline-plan-1307. PR 1701 landed the 24-hour detector. O12 adds cause rollups and ownership.

Use the cause tuple `(check ID, emitting host, signal key)` from `oversight/inbox.rs::Inbox::observe_with_known_absences`. Hosts remain distinct, including when an explicit signal key omits the host. A Finding is already one row with all recipients, so the same Finding ID contributes once even when encountered in multiple source views. After filtering by role and open state, merge distinct Finding IDs with the same tuple, sum their counts and take the earliest first-seen time. Read owner role and item from explicit check registry fields or an existing owning incident. A delivery recipient is a subscription.

## State and ownership

`inbox.rs::Store` retains all constituent findings and acknowledgments. Project rollups at read time after local and fleet rows are combined. Display the newest visible open constituent ID (breaking ties by ID), and list constituent IDs on the detail line. `ack ID` keeps its existing single-finding meaning, including remote ack. Human-readable inbox summaries and resume digest use rollups. `inbox --json` keeps the existing raw `Vec<Finding>` shape consumed in `collect.rs`. Store coverage in the existing per-host per-check `runner.rs::CheckState` checkpoint as last complete red timestamp and contiguous covered seconds. Count an interval only between consecutive complete red evaluations at most one configured period plus one runner tick apart, crediting no more than one period. The first red sample starts at zero. Reset on green, incomplete, failed or late scheduled observation, period change or clock reversal. Forced diagnostics never add coverage. A stopped check accrues nothing and a restarted checkpoint starts at the first complete red sample if coverage is absent. List an unowned check for deletion only at 86400 covered seconds and while its last complete red observation is within one period plus one runner tick. Resolve each deletion candidate through an audited registry edit that assigns ownership or removes the check.

## Call paths

- E1. Share the rollup across the inbox CLI and `rust/plangraph-cli/src/oversight/mod.rs::open_inbox`. Add ownership to `oversight/config.rs::Check` and validate the registry mappings. Publish the deletion candidates from the runner checkpoint and keep the raw fleet collect path available for ack.

## Reuse

`oversight/checks/always_failing.rs` and `always_failing/delivery.rs` supply the merged detector and incident lifecycle. Keep its minimum four runs, semantic failures, stopped-unit exclusion and recovery behavior.

## Tests

- X1. E1, changed. cargo target plangraph-cli::oversight::inbox_tests::open_inbox_groups_cause_copies_and_reports_ownership. Asserts B1's single rollup, earliest time, accurate count and owner/item; separate keys and same keys on different hosts stay separate. Exercise role filters, unchanged raw JSON decoding and routing ack by the displayed constituent ID.
- X2. E1, changed. cargo target plangraph-cli::oversight::inbox_tests::only_covered_unowned_red_checks_are_deletion_candidates. Asserts B1's 24-hour boundary, missed, incomplete and late evaluations, restart, clear, and ownership assignment.

## Non-goals

Keep the existing incident opener and receipt protocol.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Show one open inbox row per cause with its count, first time, owner and Keeper item. | X1 X2 |

Run the card check command and collect the evidence after deploy on the landed revision. Require green CI and review outside every writer family.

## Open questions

None.
