# LE-WRITERS-START-ON-ITEMS-BLOCKED-ON-OWNER-OR-EARLIER-WORK

- plan_source. Keeper item `plangraph:LE-WRITERS-START-ON-ITEMS-BLOCKED-ON-OWNER-OR-EARLIER-WORK`, supplied batch digest.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `6d77fb4c1229b3fb2ab01b1267e2f6b4a0db946723cc0ab81dde2634b389e223`.
- tree SHA-256. `a74b5f2f7c338736928e903711b1380de67298d9450f271a27de6ef19fbba92f`.
- evidence_after_deploy. Record one live feeder pass listing parked item, owner and missing input and 24 hours showing no dispatch of the parked keys.

## Objective

Keep blocked work out of writer admission and report verified no-diff blocks for their owners without opening another round.

## Decision sources

- The digest reports 61 blocked items out of 241 and 19 retry rounds across seven batches. At base selection.rs::prepare_ready filters malformed rows, selection.rs::eligible uses structured context, and batch_admission.rs::run checks size and duplicate scope. Reuse authoritative Keeper dependencies and referenced item states. Unresolved or unreadable prerequisites block the roster.
- Open prerequisite for the owner, before enabling the producer-dependent path: create and land a separate Rust Keeper contract item `FEEDER-OWNER-PREREQUISITES`. Its scoped interface adds `prerequisites_reviewed` (boolean) and `prerequisites` (array of objects with `kind`, `input_id`, `owner`, `resolution`) to Keeper snapshot and ready records. Kinds are owner_data, decision and dependency. Resolution is nullable or an authoritative record ID for the exact input. Ready and snapshot must share committed item revisions. Only a verified owner can mark a legacy description reviewed and record a resolution. Unknown or unreviewed metadata fails closed when the new gate is activated. This spec defines the reader and fixtures. It schedules no Keeper Python changes. This deployment prerequisite remains open until the owner supplies the Rust-backed producer and revision.
- Keep advisory dependency parking usable from current snapshot state while rollout is staged. Emit the owner and stable missing input ID from authoritative rows; when absent, emit a missing-authority reason, not a guessed owner. Do not parse descriptive prose to decide readiness.

## State and ownership

Keeper owns durable state. Both `parked` and `needs_input` snapshot states keep an item ineligible. Publish advisory rows with the owner and missing input. Owners verify the reported input and use Keeper's existing routing and requeue procedures. An advisory row acquires no claim.

At writer no-commit, read a bounded schema-1 JSON record from the run-owned status artifact. Require `result:"BLOCKED"`, matching `run_id`, `base_sha` and `head_sha`, and an `items` array with unique `item_key` values and nonempty `owner` and `input_id` fields. Reject unknown fields, symlinks and artifacts outside the completed turn's interval. Verify the admitted base, session, roster and clean Git index and worktree, including untracked files. Publish `status:"failed"`, `ended`, `exit_code:7`, `result:"BLOCKED"`, `terminal_outcome:"blocked_no_diff"` and `blocked_inputs`. Clear the outcome and input fields before restarting a saved or resumed run.

Automatic settlement requires a Keeper contract for both feeder principals and a readback that proves which execution parked an epoch. `src/plangraph/keeper/store_worker_helpers.py::_exec_expect_state` excludes claimed from settable observations, `store_exec.py::_exec_check` restricts registering ownership to the worker principal, and `snapshot_filter.py::_full` omits the execution triple. This change leaves the claim to its normal Keeper lease and leaves durable parking with the owner.

## Call paths

Use one prerequisite classifier in `selection.rs::prepare_prerequisites` before ready selection, the fresh launch check in `adapters.rs::parked`, and `batch_admission.rs::run`, including explicit fix rosters. Publish advisory parked rows in the feeder output even when Keeper already filtered the item out of ready. In `native_writer_flow.rs::writer_attempt`, accept a structured reply before the idle resume and preserve it through `native_writer.rs::finish`. The feeder's normal terminal receipt cleanup applies. `blocked_outcome_keeps_lease_without_holding_local_scope` verifies that it performs no Keeper writes. There is no automatic park door in this change.

## Reuse

Reuse the Keeper snapshot and ready adapters, router requeue, ordinary claim leases, and the native writer Host Git runner and private artifact paths. The dedicated Rust schema prerequisite above supplies owner-data metadata. Existing Keeper Python stays frozen.

## Tests

- `prepare_ready_parks_owner_input_and_open_dependency` exercises the ready classifier with missing and resolved inputs. `needs_input` rows omitted from ready still appear in the parked output.
- `spawn_batch_admission_checks_size_and_fix_round_reason` drives the explicit command and checks ordinary and fix-roster refusals. `live_admission_reselects_a_roster_parked_between_claim_and_launch` drives the workflow's fresh gate.
- `blocked_no_diff_ends_without_fix_round` checks the feeder prompt, end record and clean reopen. `blocked_reply_checks_real_checkout_and_artifact_binding` tests a real Git worktree with clean, tracked-dirty and untracked-dirty states as well as stale and foreign artifacts.

## Non-goals

Automatic Keeper settlement, guessing prerequisites from prose, and ranking changes are outside scope.

## Acceptance

Run the card tests and verify an actual feeder pass plus the 24-hour no-dispatch criterion before expanding FEEDER-LIVE-ALL-HOSTS.
