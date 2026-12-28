# CHECKS-THAT-ALWAYS-FAIL-OPEN-AN-INCIDENT

- plan_source. SHA-256 8ac5179d5cc5dbec12c26f5ec925ea24ad8ceaab635b89bd17c8923084bc72fc of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. b5618b27003d54ec8cb5fe7e5b25ea56c96248833fedb8790c799b9b9eb852aa
- tree SHA-256. 03d5bf758af1bfdd8dfa191114861ce0fc1b7007aaa4e2c8792374cb69636530
- evidence_after_deploy. On one authorized host verify one synthetic cause opens and ends its incident. For both role inboxes, compare open rows to distinct causes and verify each red check has an owner and item.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Show one open inbox row per cause with its count, first time, owner and Keeper item.

Serves. WISH-PIPELINE-RUNS-BY-ITSELF.

Chain. Oversight checks produce covered observations. The inbox groups causes for operators.

Takes in. Check observations and existing incident ownership.

Gives. One open row per cause and a deletion candidate list.

Replaces. Per-recipient duplication in the open view.

## Decision sources

Source summary. R5 and O12 of pipeline-plan-1307. PR 1701 landed the 24-hour detector. O12 adds cause rollups and ownership.

Use the dedup key in `rust/plangraph-cli/src/oversight/inbox.rs::Inbox::observe_with_known_absences` across recipients. Keep the check and subject dimensions of that key. Fold duplicate recipient copies without inflating counts. Roll up distinct findings using their count and earliest first-seen time. Read owner role and item from explicit check registry fields or an existing owning incident. A delivery recipient is a subscription. Report a continuously red unowned check as a deletion candidate after 24 hours of covered observations.

## State and ownership

`inbox.rs::Store` retains all constituent findings and acknowledgments. Project rollups at read time with stable cause IDs. Clear recovered children as today and preserve state across unreadable observations. Resolve each deletion candidate through an audited registry edit that assigns ownership or removes the check.

## Call paths

- E1. Share the rollup across the inbox CLI and `rust/plangraph-cli/src/oversight/mod.rs::open_inbox`. Add ownership to `oversight/config.rs::Check` and validate the registry mappings.

## Reuse

`oversight/checks/always_failing.rs` and `always_failing/delivery.rs` supply the merged detector and incident lifecycle. Keep its minimum four runs, semantic failures, stopped-unit exclusion and recovery behavior.

## Tests

- X1. E1, changed. cargo target plangraph-cli::oversight::inbox_tests::open_inbox_groups_cause_copies_and_reports_ownership. Asserts B1's single rollup, earliest time, accurate count and owner/item; separate causes stay separate.
- X2. E1, changed. cargo target plangraph-cli::oversight::inbox_tests::only_covered_unowned_red_checks_are_deletion_candidates. Asserts B1's 24-hour boundary, missing observations and recovery or assignment.

## Non-goals

Keep the existing incident opener and receipt protocol.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Show one open inbox row per cause with its count, first time, owner and Keeper item. | X1 X2 |

Run the card check command and collect the evidence after deploy on the landed revision. Require green CI and review outside every writer family.

## Open questions

None.
