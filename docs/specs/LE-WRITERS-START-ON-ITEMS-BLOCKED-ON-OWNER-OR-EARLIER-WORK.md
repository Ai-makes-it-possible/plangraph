# LE-WRITERS-START-ON-ITEMS-BLOCKED-ON-OWNER-OR-EARLIER-WORK

- plan_source. Keeper item `plangraph:LE-WRITERS-START-ON-ITEMS-BLOCKED-ON-OWNER-OR-EARLIER-WORK`, supplied batch digest.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `1340533e6b93d5a7c80307e698694b7a95e476e6841917840d6001c24f6e01a0`.
- tree SHA-256. `1a5a5d2f1acd394269af5f984aa22d57b1852543ce154c44179e655cc431dba1`.
- evidence_after_deploy. Record one live feeder pass listing parked item, owner and missing input and 24 hours showing no dispatch of the parked keys.

## Objective

Park owner-blocked work before dispatch and turn a verified blocked no-diff writer reply into a park with an actionable owner and missing input.

## Decision sources

- The digest reports 61 blocked items in a 241-item audit and 19 rounds across 7 batches spent retrying blocked work. Rust already filters malformed rows at rust/plangraph-cli/src/feeder/selection.rs::prepare_ready and uses structured context in ::eligible. The explicit batch gate in batch_admission.rs::run checks roster size and native duplicate scope. The minimum-size exception must not bypass readiness.
- Use the authoritative Keeper snapshot's dependency edges and referenced item states, plus a structured per-item prerequisite list prepared by the item owner. Define each prerequisite as a kind (owner data, decision or earlier item), a stable input ID, owning principal and resolution evidence bound to that input. Only a positively satisfied dependency or recorded evidence satisfies it. Missing reference, unconfirmed or partially migrated data parks the item. A plain historical description cannot settle prerequisites. The owner extracts prerequisites from legacy descriptions before such items are marked readiness-reviewed. Absence of prerequisites on a readiness-reviewed item means free to proceed. Never infer owner identity or permission from narrative prose.
- A writer may submit a structured BLOCKED result in its existing run status artifact, naming the exact roster key, owner and missing input. Validate the artifact against the run and accepted base, and require an unchanged head and clean tracked/untracked source state. A free-form BLOCKED sentence, another roster's key, or an ambiguous/dirty worktree does not qualify.

## State and ownership

Keeper owns durable per-item prerequisite and park state across hosts. Upsert a blocked result using item key, claim epoch, run ID and input ID as idempotence keys. Record it before releasing the claim and retain the existing admission receipt until settlement is confirmed. A retry after crash repeats the same park and cannot release a newer epoch. Parked rows include owner, missing input and source. Unpark only after the authoritative Keeper prerequisite evidence changes or an owner corrects the typed record. For a multi-item blocked reply, park only the proven affected keys, release remaining item claims normally and reselect remaining ready items in the next tick. No fix round is opened for the blocked no-diff run.

## Call paths

Use the same prerequisite classifier in prepare_ready, live claim revalidation and explicit batch admission, including native or fix-round roster input. Pass parked rows through the existing feeder decision output to shadow and live consumers. At rust/pg-spawnd/src/native_writer_flow.rs's no-commit branch, accept only an attributable blocked reply with the Git proof and terminate as a typed blocked outcome before idle resume. Handle that outcome in feeder/receipts.rs::terminal_settled. Refuse manual roster dispatch when Keeper fails to prove prerequisites.

## Reuse

Reuse normalized item keys, snapshot and ready adapters, claim epoch checks and durable admission receipts. Use the existing writer artifact roots and Git status helper. Extend the existing Keeper item metadata and epoch-checked update path, with capability detection. If it cannot store structured metadata atomically, deliver the schema support as an explicit prerequisite before enabling this gate. Keep advisory display available while that prerequisite is pending.

## Tests

- `prepare_ready_parks_owner_input_and_open_dependency` passes the required three rows to prepare_ready. Only the free item remains and the two parked records identify their exact owners and inputs. Repeat with resolved inputs and an unreadable dependency.
- `explicit_and_live_admission_refuse_a_parked_roster_member` drives explicit and live gates with a blocked member and a stale snapshot between selection and launch.
- `blocked_no_diff_parks_without_fix_round` drives the no-commit branch, then settlement, with a valid result and cases for dirty work, wrong key, stale epoch and retry after interrupted settlement. Assert the valid case opens no resume and retains the park on another feeder.

## Non-goals

Inferring pending work with prose heuristics or changing how clean, runnable items are ranked are outside scope.

## Acceptance

Run the card tests and verify an actual feeder pass plus the 24-hour no-dispatch criterion before expanding FEEDER-LIVE-ALL-HOSTS.
