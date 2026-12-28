# KEEPER-IS-THE-ONLY-HOME-OF-PLANS-ORDERS-AND-PROGRESS

- plan_source. SHA-256 1526ccac4b9e037dd1c51ca295f2b8cd8199d2d5c809c2394c0a68dd6e79c491 of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. 4a248ab0afad174c4d714211c06f5d13404044773da42a9b62219111ab53d329
- tree SHA-256. 316f6cf99e21b6f7441a7d8aae4345b3395c55410f920317f3d023adcaa6dde9
- evidence_after_deploy. On the controller, at least 95 of 100 calls across the three commands finish under one second during snapshot activity. Read the migrated source and Keeper totals and verify exact text, counts and role-filtered page parity.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Record and list item notes, orders and open points through Keeper commands and the same page view.

Serves. WISH-PIPELINE-RUNS-BY-ITSELF.

Chain. Sessions write item messages through Keeper and read the same rows in the operator page.

Takes in. Role, item, text and prior Step 1 records.

Gives. Typed committed rows and a role-filtered view.

Replaces. Hand-maintained storage for notes and open points.

## Decision sources

Source summary. Pipeline-plan-1307 O16 on December 26. Step 1 makes notes, orders and open points immediately available in Keeper.

Use typed message kinds `note`, `order` and `open` on the existing Keeper message stream, with canonical item, recipient role, author, server UTC time and original text. Validate the role against the existing role registry, defaulting to the item's assigned role when unambiguous. `plangraph open --role ROLE` uses the authenticated committed read view and lists pending open points and assigned orders. Notes remain part of the item's history.

## State and ownership

Use Keeper's existing write/audit and message idempotency. Persist legacy Step 1 rows with stable source-and-line identity and preserve exact text, including unresolved ownership flagged for manual attribution. On retry, report existing rows and count them toward reconciliation. Compare input, imported, already-present and unresolved counts before switching the view. Keep the insert short and independent of snapshot work.

## Call paths

- E1. Route `plangraph note`, `order` and `open` at `rust/plangraph-cli/src/main.rs::run` to a Rust Keeper client. Use `src/plangraph/keeper/store_messages.py::post_message` and `api_routes.py::send_messages` via `python/daemon.rs` binding for the typed fields. Expose the same role-filtered read through `rust/plangraph-cli/src/owner_web/progress.rs::publish` on the authenticated owner page and CLI. Include a Rust-rendered page view where the existing snapshot consumer cannot surface the rows.

## Reuse

Reuse Keeper messages and their committed reader. Extend rather than duplicate the question and response channel owned by OWNER-QUESTIONS-TASKS-DECISIONS-NEVER-ONLY-IN-A-CHAT.

Add exact source mappings using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. `rust/plangraph-cli/src/keeper_item_messages.rs` maps to `docs/keeper-operations.md`. `rust/plangraph-cli/tests/keeper_item_messages.rs` maps to `docs/keeper-operations.md`.

## Tests

- X1. E1, changed. cargo target plangraph-cli::keeper_item_messages::item_messages_round_trip_during_a_snapshot_and_import_once. Asserts B1's notes, orders and open points preserve item, role, time and text; CLI/page parity, scope refusal, concurrent snapshot, and repeatable import counts.

## Non-goals

Propose `KEEPER-SESSION-ORDERS-ARE-READ-AND-DONE` for step 2, including explicit read/done acknowledgment, single wake, one-time import and generated handovers. Propose `KEEPER-STATE-LOGS-ARE-GENERATED` after step 2, to import the logs and make ONE-PIPELINE-SCRIPT-GATE refuse hand edits with the replacement command. Its live test is three days without hand writes and restart from Keeper alone. Omnigraph retains knowledge.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Record and list item notes, orders and open points through Keeper commands and the same page view. | X1 |

Run the card check command and collect the evidence after deploy on the landed revision. Require green CI and review outside every writer family.

## Open questions

None.
