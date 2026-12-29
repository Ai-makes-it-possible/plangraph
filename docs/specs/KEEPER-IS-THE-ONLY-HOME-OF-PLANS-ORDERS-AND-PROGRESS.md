# KEEPER-IS-THE-ONLY-HOME-OF-PLANS-ORDERS-AND-PROGRESS

- plan_source. SHA-256 1526ccac4b9e037dd1c51ca295f2b8cd8199d2d5c809c2394c0a68dd6e79c491 of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. d56eea986dac15afd732a7a6d6ea4b65c27319c952f731da2c9ada5f2206e703
- tree SHA-256. b2bf4c9332d4c1bc3f5aadd61d844697db323f7c1284b8bb9fddfa3a812b416d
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

Use the existing message fields `key` (canonical item), `to` (registered recipient role), `from` (authenticated author) and server `ts`. Encode the operation as unsigned message body `{"type":"item_message","version":1,"kind":"open","text":"original text"}`, where kind is one of `note`, `order` or `open`. The Rust binding validates the tagged body via the existing write scope and rejects unknown item or role. The three writes accept `--role ROLE`; default to the registered `overseer` role. Use the already permitted message writer roles. `plangraph open --role ROLE` lists open points and orders for that role on items in nonterminal states. For Step 1 that is the definition of pending. A terminal item removes the row from the pending view and retains it in history; reopening the item makes it visible again. Individual read/done acknowledgment is Step 2. Notes remain part of item history.

## State and ownership

Use Keeper's existing write/audit and message idempotency. The clone has no authoritative legacy Step 1 source file or format. Import a one-time operator export supplied as `plangraph open --import FILE`, staged by default as `item-messages.jsonl` in the `plangraph/import` subdirectory of the XDG state directory. The export contains one UTF-8 JSON record per original source line with `source` (stable relative logical source name), `line` (one-based original line), `kind`, `key`, `role` and lossless `text`. A multiline entry supplies separate lines or a single JSON-escaped exact text with its starting line. Derive the existing message ID from the versioned import namespace plus logical source and line, and reject changed content at the same identity. Keep unresolved rows verbatim in the input and report their source and line for attribution; reconcile input = inserted + already present + unresolved and require zero unresolved before switching the view. The operator verifies coverage of the actual state and handover sources when preparing the export. Keep writes independent of snapshot work.

## Call paths

- E1. Route `plangraph note`, `order` and `open` at `rust/plangraph-cli/src/main.rs::run` to a Rust Keeper client. Reuse `src/plangraph/keeper/store_messages.py::post_message` and the committed message reader in `api_routes.py`. At `python/daemon.rs`, add Rust validation for the tagged body and look up the authorized item and role. Use one Rust filter for the CLI and the authenticated owner page. Expose private `item_messages` JSON through the authenticated owner-web request path in `owner_web/serve.rs`, and generate its rows with the same filter as the CLI in `owner_web/progress.rs`. Render the role filter and pending rows in `ui/src/pages/ProjectProgress.tsx` using that endpoint. Keep the static `project-progress.json` free of message bodies and verify anonymous requests cannot read the private endpoint.

## Reuse

Reuse Keeper messages and their committed reader. Extend rather than duplicate the question and response channel owned by OWNER-QUESTIONS-TASKS-DECISIONS-NEVER-ONLY-IN-A-CHAT.

Add exact source mappings using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. `rust/plangraph-cli/src/keeper_item_messages.rs` maps to `docs/keeper-operations.md`. `rust/plangraph-cli/tests/keeper_item_messages.rs` maps to `docs/keeper-operations.md`.

Register the source mapping `rust/plangraph-cli/src/owner_web/progress.rs` to `docs/keeper-operations.md` in its own fragment.

Register the source mapping `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/item_messages.rs` to `docs/keeper-operations.md` in its own fragment.

## Tests

- X1. E1, changed. cargo target plangraph-cli::keeper_item_messages::item_messages_round_trip_during_a_snapshot_and_import_once. Asserts B1's notes, orders and open points preserve item, role, time and text; CLI/page parity, scope refusal, concurrent snapshot, repeated import with changed-content refusal, and item terminal/reopened visibility.

## Non-goals

Propose `KEEPER-SESSION-ORDERS-ARE-READ-AND-DONE` for step 2, including explicit read/done acknowledgment, single wake, one-time import and generated handovers. Propose `KEEPER-STATE-LOGS-ARE-GENERATED` after step 2, to import the logs and make ONE-PIPELINE-SCRIPT-GATE refuse hand edits with the replacement command. Its live test is three days without hand writes and restart from Keeper alone. Omnigraph retains knowledge.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Record and list item notes, orders and open points through Keeper commands and the same page view. | X1 |

Run the card check command and collect the evidence after deploy on the landed revision. Require green CI and review outside every writer family.

## Open questions

None.
