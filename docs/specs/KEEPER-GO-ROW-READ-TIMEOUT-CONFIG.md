# KEEPER-GO-ROW-READ-TIMEOUT-CONFIG

- plan_source. Keeper item `plangraph:KEEPER-GO-ROW-READ-TIMEOUT-CONFIG`; D-7149 in `plangraph-data:router/docs/decisions-log.md:94`.
- base commit. c4fac016f53388403c4d5daf184d54ef59524558
- card SHA-256. 1d3db2b05ee0ce7e97b1bc521bbc0d2faae886bc2defc50a05c4fc99ab1361ad
- tree SHA-256. 227af12c258b7394f0b2aa53997fa14ef047e0ec9b2752c546e965d3a724c08f
- evidence_after_deploy. A fixture records one timeout retry and terminal elapsed time from a monotonic clock at the confirmed production entry point.

## Objective

Configure the Keeper read deadline for the real GO gate. The brief identifies `plangraph-data:router/bin/go-row-gate`, which D-7149 removed under rule 3.124(5) before the pinned data main. Data base is commit `33476bb8`.

## Decision sources

DEFAULT retire this item as written. Alternative retarget to the native post-merge recorder `rust/plangraph-cli/src/land/finish.rs::finish`. Before doing so, select exactly which idempotent read owns the remedy: `finish_resume.rs::key_done` (Keeper show) or another named observed read. The Keeper `go-row check accept` in `finish.rs:282` is a different call and needs its own idempotence proof before retrying. If retargeted, choose the env name and default per-attempt bound from the currently deployed read policy or approve a new measured default; the original item supplies neither.

## State and ownership

Use a single monotonic start before attempt one, per-attempt enforcement and exactly one retry on an actual timeout, as required by the item. Kill/reap a timed-out read before retry. Invalid bounds, normal refusals and non-timeout failures stop without a retry. Both failures produce an operation name, attempt count and measured elapsed time with units. No mutation follows a terminal read outage.

## Call paths

The historical router shell gate in data is gone. If retargeted, drive `plangraph land-train finish` through `rust/plangraph-cli/src/land/cli.rs::run`, `finish.rs::finish` and its confirmed read. Router configuration remains data-owned, `plangraph-data:router/config`; the reader and test would live in plangraph.

## Reuse

Use `finish.rs::Host` and its existing fixtures at `finish_tests.rs` for any authorized native implementation. Preserve resume semantics for records already accepted.

## Tests

Proposed `keeper_read_timeout_retries_once_and_reports_elapsed` drives the active gate with configured fixture bounds and virtual time. Test timeout then success, two timeouts and non-timeout refusal. The old command is absent on the pinned base, and the native recorder has no equivalent configurable retry on `key_done`.

## Non-goals

Reinstating the retired wrapper, changing GO authority, and retrying a write or a business refusal are outside this item.

## Acceptance

The orchestrator must retire the stale request or name the supported native read and approve its configuration contract. This draft grants no write set against the retired door.
