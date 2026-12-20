# LE-WRITERS-START-ON-ITEMS-BLOCKED-ON-OWNER-OR-EARLIER-WORK

- plan_source. Keeper item `plangraph:LE-WRITERS-START-ON-ITEMS-BLOCKED-ON-OWNER-OR-EARLIER-WORK`, supplied batch digest.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `d7d672952c221e3e5aff310111c2f6f8be7a62b0c2a48b2818823cf3cc1e8302`.
- tree SHA-256. `a06d08ab7a49f271178d538b53302e178a820e53cc10e69040e44dc9f140afe9`.
- evidence_after_deploy. Record one live feeder pass listing parked item, owner and missing input and 24 hours showing no dispatch of the parked keys.

## Objective

Park owner-blocked work before dispatch and turn a verified blocked no-diff writer reply into a park with an actionable owner and missing input.

## Decision sources

- The digest reports 61 blocked items out of 241 and 19 retry rounds across seven batches. At base selection.rs::prepare_ready filters malformed rows, selection.rs::eligible uses structured context, and batch_admission.rs::run checks size and duplicate scope. Reuse authoritative Keeper dependencies and referenced item states. Unresolved or unreadable prerequisites block the roster.
- Open prerequisite for the owner, before enabling the producer-dependent path: create and land a separate Rust Keeper contract item `FEEDER-OWNER-PREREQUISITES`. Its scoped interface adds `prerequisites_reviewed` (boolean) and `prerequisites` (array of objects with `kind`, `input_id`, `owner`, `resolution`) to Keeper snapshot and ready records. Kinds are owner_data, decision and dependency. Resolution is nullable or an authoritative record ID for the exact input. Ready and snapshot must share committed item revisions. Only a verified owner can mark a legacy description reviewed and record a resolution. Unknown or unreviewed metadata fails closed when the new gate is activated. This spec defines the reader and fixtures. It schedules no Keeper Python changes. This deployment prerequisite remains open until the owner supplies the Rust-backed producer and revision.
- Keep advisory dependency parking usable from current snapshot state while rollout is staged. Emit the owner and stable missing input ID from authoritative rows; when absent, emit a missing-authority reason, not a guessed owner. Do not parse descriptive prose to decide readiness.

## State and ownership

Keeper owns durable claimed-item parking. For a qualified blocked reply from the current claimed run, reuse POST `/v1/park` (src/plangraph/keeper/api_routes.py::worker_write, store_worker.py::_worker_park). Send `card`, `tier`, `exit_class:"needs_input"`, bounded `check_tail`, `epoch`, `workflow_id`, `run_id`, numeric `attempt` and `expected_state:"claimed"` from authoritative admission/exec records. The API returns 204 and atomically moves to `parked` and releases the claim. `needs_input` is the exit class, not a new durable feeder state. Add a route-specific 204 success path in the feeder HTTP adapter and use Keeper readback to confirm. Keep the admission receipt pending on uncertain outcomes. Replay uses the same identifiers and cannot release a newer epoch. Store the validated item/owner/input in the feeder's decision evidence since park's check_tail is not persisted by Keeper. Handle recognized parked or needs_input rows as ineligible until authorized resolution. The router uses the existing `requeue` operation (store_card_updates.py::requeue) on parked cards after reading recorded prerequisite resolution. The feeder never reopens a parked claim. Advisory pre-admission parks do not acquire claims or call worker park.

At writer no-commit, read one bounded UTF-8 JSON record from the bound writer status artifact. Schema 1 has exactly `schema_version:1`, `result:"BLOCKED"`, `run_id`, `base_sha`, `head_sha` and `items` with nonempty, unique `item_key`, `owner`, `input_id`. Use bytes beneath the run-owned artifact root and reject symlinks, stale artifacts and unknown fields. Verify run ID, roster membership, recorded session run, freshly observed base/head equality, and clean tracked/untracked source status. Confirm owner and missing input with Keeper before parking. On acceptance persist `status:"failed"`, numeric `ended`, `exit_code:7`, `result:"BLOCKED"`, `terminal_outcome:"blocked_no_diff"` and validated `blocked_inputs`. The terminal shape is separate from text-only BLOCKED, quota or stale gate failures. It triggers no resume or fix round. For a multi-item response park just the proven roster subset and release the others under existing epoch checks.

## Call paths

Use one prerequisite classifier in prepare_ready, live claim revalidation and explicit batch admission, including fix rosters. Publish advisory parked rows in feeder output. In rust/pg-spawnd/src/native_writer_flow.rs detect blocked_no_diff before idle resume, and use native_writer.rs::finish to preserve the terminal outcome and timestamps. Feeder/receipts.rs::terminal_settled recognizes only the exact terminal schema above. The feeder's authorized Keeper actor submits the park using the existing worker route and the recorded claim and exec identity. If the backend refuses or the identity is missing, keep settlement pending and report the blocker. Do not open a replacement round.

## Reuse

Reuse the existing Keeper worker park and router requeue transactions, scope and epoch checks, existing feeder snapshot/ready adapters and private writer artifact paths. The dedicated Rust schema prerequisite above supplies owner-data metadata. Existing Keeper Python stays frozen.

## Tests

- `prepare_ready_parks_owner_input_and_open_dependency` passes the required three rows to prepare_ready. Only the free item remains and the two parked records identify their exact owners and inputs. Repeat with resolved inputs and an unreadable dependency.
- `explicit_and_live_admission_refuse_a_parked_roster_member` drives explicit and live gates with a blocked member and a stale snapshot between selection and launch.
- `blocked_no_diff_parks_without_fix_round` drives the no-commit branch, then settlement, with a valid result and cases for dirty work, wrong key, stale epoch and retry after interrupted settlement. Assert the valid case opens no resume and retains the park on another feeder.

Assert the existing park request body and a 204 plus Keeper readback, lost-reply replay, stale-epoch refusal and router requeue after resolution. A park failure retains the association and cannot start another writer.

## Non-goals

Inferring pending work with prose heuristics or changing how clean, runnable items are ranked are outside scope.

## Acceptance

Run the card tests and verify an actual feeder pass plus the 24-hour no-dispatch criterion before expanding FEEDER-LIVE-ALL-HOSTS.
