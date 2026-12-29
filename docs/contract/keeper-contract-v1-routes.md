# Keeper contract 1.0 - route reference

Part of `keeper-contract-v1.md` (read its sections 1-5 first: transport, error
codes, roles, state machine). Schema names in brackets, e.g. [Claim], are
`$defs` in `keeper-contract-v1.json`. Every route needs
`Authorization: Bearer <token>` except `GET /v1/health`; a missing or bad
token is `401 forbidden`. "Errors" lists the refusals beyond the common ones:
`400 validation` (bad or missing field), `403 forbidden` (role/scope),
`404 not_found` (unknown key). `key` is always `project:ID`; a key that was
rehomed resolves to its new key on every route.

Query parameters common to reads: `fmt=json|text`, `project=<name>`.

The native daemon answers with `Connection: close` when request bytes may remain:
a `POST` whose `Content-Length` bytes it did not all read (an unknown route, a
wrong method, a failed authentication, a health probe, a missing or unreadable
length, a body cut short) and any request with `Transfer-Encoding`. A client
opens a new connection for its next request. It never reads a body sent with
`Transfer-Encoding`: a `POST` that needs one answers `400 validation` at once.

## Reads (GET)

### `GET /v1/health`
Open. `200 {"status":"ok","claim_preflight_s":N}` [Health]; `claim_preflight_s` is the claim budget in seconds.

### `GET /v1/whoami`
Any role. `200 {name, role, projects[], family|null}` [WhoAmI]. The native daemon
adds `project_rights` and `legacy_read_mode` for ordinary L1, worker and reader
identities. The legacy report lists each project's sorted rights and provenance.
`route_policy` means each route retains its existing visibility checks.
If the identity or rights lookup loses its database connection, the route returns
`503 unavailable`.

### `GET /v1/write_context`
Active writer run token. Query `key=K` defaults to the item bound to the token.
`200 {key, epoch, source_round}` gives the claim and round to include in a submit.

### `GET /v1/events`
JSON page `{rows, next_cursor, more}` of the event log. Pass `since` (exclusive
sequence, default 0) and `limit` (scanned sequences, 1–500, default 100). Each
visible row includes its sequence, timestamp, actor, role, model, key, type and
payload. Resume at `next_cursor` even for an empty page. `more` describes the
committed snapshot at the time of the request. Recipient membership is captured
when an event is written, and the token must still have project access. Events
from before the audience migration lack recipient membership.

### `GET /v1/ready`
Any role. Query: `n` (default 10), `all` (any value: no limit), `project`,
`owner`, `mine` (`1`/`true`: items whose `owner` is the caller), `agent`
(`1`/`true`: drop operator items). Default text. `fmt=json` gives
`{items: [Item], needs_reconcile: [Item], spec_blocked: [{key, reasons}], spec_notices: [{key, code}], merged_count: count, unblocks: {key: count}}`
[Ready]. `items` contains graph-eligible work, ordered by priority desc, `unblocks`
desc, `estimate_h`, and key. For JSON, `include_merged=1` includes work already
merged on the default branch in `needs_reconcile`. Merged work stays out of
`items`. `merged_count` counts merged rows among the selected candidates before applying `n`
and is independent of `include_merged`. A non-integer `n` returns `400`. The native
server filters spec-blocked lanes before applying `n`. The reason codes are
`missing_edge`, `unmet_prerequisite`, `open_question`, `held_at_dispatch`. Edge reasons include
`prerequisite` and `state`. Question reasons include the spec-local `id`.
Missing, incomplete, malformed, legacy and unavailable packets keep ordinary eligibility.
Each receives one of `needs_spec`, `unverified_packet`, `legacy_classification_needed` or `spec_preflight_unavailable`.
HTTP text uses `Spec blocked KEY` and `Spec notice KEY` lines.
If concurrent definition changes keep adding candidates while spec prerequisites
are verified, ready returns a retryable `409` conflict.

### `GET /v1/close_pending`
Any role. Optional `project` filter. Returns JSON
`{items: [{key, reason, command, merged_on_default: true}]}` [ClosePending].
Each entry is active work with a delivery on the default branch, its most
recent automatic close refusal or pending evaluation, and a suggested command.

### `GET /v1/show`
Any role. Query `key=K`, or the path form `GET /v1/show/K`. Default text. `fmt=json`: the item with `depends_on:[{key,state}]`,
`unblocks[]`, `evidence[{kind,verified,at,detail,ref}]`, `reviews[{reviewer,
family}]`, `fixed_by[]`, `run_ids[]`, `created_at`, `done_at`, `reviewed`,
`merged`, `waits_on_operator` and `note` (the text view prints the first line and
length of a nonempty note) [Show]. `brief=1`: the short brief [Brief]
(`key,title,state,kind,owner,review_tier,evidence_kinds,priority,depends_on,
description,done_criteria,note?`). The native full item response includes
`claim_run_id` when Keeper recorded a readable run binding for the displayed
claim epoch, including during review. A stored binding that cannot establish
the run at that epoch is reported as `null`. Legacy claims omit the field.
A supplied epoch can hand off a legacy claim. A run-bound claim starts through
its saved admission, which identifies the acquiring run and epoch. A different
run or an unreadable binding stops the start. Errors: `404`.

Keeper reads these verbs in a committed PostgreSQL view. Show resolves deployment
history for the requested item. JSON ready shares the current deployment rows
between eligibility and completion counts.

Ready and show may serve Git-backed decision text up to 60 seconds old.
`Keeper-Decisions-Commit` identifies the pinned commit, and
`Keeper-Decisions-Status` gives `origin_age_seconds` from the start of the
check that supplied the text. `current` means the request received a new origin
check. Cached reads say `checked N seconds ago`. At 15 seconds, a read can
start a background check. The first read after startup or once the text
reaches 60 seconds waits for a shared origin check within its own read budget.
If a joined check produces no text, the reader tries once within the time
remaining. Ready reports unavailable decision facts on each row. JSON rows
carry `decisions_status` with `status: unknown` and a typed `cause`. Text rows
name that cause. Rows otherwise classified as ready move to `unknown`.
Claims, closes, and other decision-backed writes always check the fresh authority.

`Keeper-Work-Index` indicates a repository's first complete work index is pending.
Ready marks potentially delivered rows `unknown` and names the pending
sources and their refresh failures, including sources outside the item's own project. Finished-snapshot
integration for show and the hourly figures remain open under
`KEEPER-SHOW-READS-THE-FINISHED-SNAPSHOT`.

### `GET /v1/blocked`
Any role. Default text. `fmt=json`: `{key: [unmet dependency keys]}` for open
and claimed items that have unmet dependencies [Blocked].

### `GET /v1/waves`
Any role. `[[keys]]`: topological layers of non-terminal items, wave 0 is
ready now [Waves].

### `GET /v1/critical_path`
Any role. `{keys[], hours}`: longest remaining path by `estimate_h` [CriticalPath].

### `GET /v1/percent`
Any role. `by=estimate|count` (default `estimate`). A JSON number 0..100
[Percent]. Errors: `400` for another `by`.

### `GET /v1/alerts`
Any role. Default text. `fmt=json`: `{lease_expiring[], review_overdue[],
findings[{ts,key,code,msg}], refusals[{key,count}], stalled, warnings[{code,
key,msg}]}` [Alerts]. Findings include `changes_requested_twice` and
`review_overdue`.

### `GET /v1/digest`
Router only. `{projects: {name: {open,claimed,in_review,done,cancelled,
stalled}}, done[last 10], waivers[{key,decision_id[,state]}]}` [Digest].

### `GET /v1/snapshot`
Any role. [Snapshot]: `{generated, head, head_seq, items[], aliases{}, activity[],
decision_text{}, progress{}}`. `head` is the 64-hex hash of the newest event
(`null` if none), `head_seq` its `seq`. See contract section 8.

Use `open=1` for nonterminal items or `closed=1` for done and cancelled
items. `since` is an inclusive UTC timestamp ending in `Z` that selects by
item update or completion time and cuts the captured activity at that time.
`fields` is a comma-separated list of item fields and always retains `key`.
`blocks` selects among `items,aliases,activity,decision_text,progress`.
Aliases and progress describe the full graph. Decision text covers the
selected evidence. The [FilteredSnapshot] response echoes the selectors, the
selected item total and the returned count.

`fields` also accepts `deployment`, `effective_state` and `depends_on_deployed`
(see Deployment projection). `effective_counts` summarizes the returned items and
is absent when `blocks` leaves out `items`. A deployment row change is served on
the next read, although `head_seq` stays the same without an event.

`max_age` (whole seconds, 1 to 600) accepts a kept generation whose reader started at most that long ago.
Successful replies vary on `Accept-Encoding` and use `Content-Encoding: gzip` when allowed. Errors are plain.
See [snapshot staleness and HTTP compression](../keeper-snapshot-staleness.md#http-compression).

Blank or unknown arguments are ignored. Repeating a nonblank known argument,
combining `open` and `closed`, providing an invalid selector, or combining
a selector with `fmt=text` returns HTTP 400 and names the affected parameter.
Without filters, `fmt=text` uses the existing text formatter and any other
format value uses JSON.

### `GET /v1/aliases`
Any role. Default text. `fmt=json`: `[{old,new,ts,actor,reason}]` left by
`rehome` [Aliases].

### `GET /v1/needs_you`
Any role. Non-terminal operator items (`operator` flag or kind `question`/
`decision`/`operator_task`), most blocking first: `[{key,project,title,kind,
state,wait,priority,unblocks,choices}]` [NeedsYou]. `project` filter.

### `GET /v1/answers`
Any role. Answered question/decision items, newest first: `[{key,project,
title,kind,answer,decision_id,done_at[,superseded_by]}]` [Answers].

### `GET /v1/progress`
Any role. `{projects:[{project,total,done,hours_*,pct_*,states{},phases[]}],
total{}}` [Progress]. `project` filter.

### `GET /v1/changelog`
Any role. Required `since` = an event `seq` (entries with a greater seq) or a
date / ISO datetime (entries at or after it, UTC). Default text. `fmt=json`:
`{since, head_seq, entries:[{seq,ts,type,key,title,by,...}]}` with `type` one
of `created`, `closed` (`via` review|decision), `answered`, `cancelled`,
`restart` [Changelog]. Errors: `400` when `since` is missing or malformed.

### `GET /v1/audit-meta`
Router (all projects) or l1 (own projects; another project is `403`). Query
`project`, `stale_days` (positive integer, default 3). Default text.
`fmt=json`: `{now, stale_days, projects:[{project, missing[], stale_groups[],
stubs[],...}], totals{}}` [AuditMeta]. Errors: `400` for a bad `stale_days`.

### `GET /v1/review_receipts`

`GET /v1/review_receipts` reads admitted seat outcomes and exact head acceptances
for a bounded UTC interval (`since` and `until` in Unix seconds). All-project
`router`, `spawner`, and `system` credentials may read it. The first passing
seat of a two-seat round appears as a seat outcome. The head appears when its
round closes or a prepared train verifies a passing seat for every item on the
part head. A response that reaches its receipt limit reports incomplete coverage.

## Writes (POST, JSON object body)

Common write errors: `404` unknown key, `409 locked` on a DONE/cancelled item,
`409 epoch_stale` when a fenced verb carries an old `epoch`. Fenced verbs
(`heartbeat`, `release`, `submit`, `add_evidence`) require the current `epoch`.

### `POST /v1/create_items`
Router, or l1 for its own projects. Body `{items:[ItemDef]}` or a bare array
[CreateItems]. ItemDef: `project`, `id` required; `kind`, `title`, `description`,
`depends_on[]` (bare ids mean same project), `evidence_kinds[]`, `review_tier`,
`done_criteria`, `owner`, `track`, `estimate_h`, `priority`, `operator`, `host`,
`wait`, `note`, `owner_family`, `choices`, `kg_refs`, `fixes`, `corrects`,
`layer`, `role`, `agent_id`, `phase_kind`; other fields fold into `note`.
`200 {created:[keys][, warnings:[...]]}` [Created]; `warnings` appears when a
description is missing. Successful lane definitions can also return
`spec_notices: [{key, code}]`. State starts `open`. Errors: `400 validation|cycle`,
`403` (project scope, cross-project dependency, tier), `409 conflict|locked`
(key exists). Atomic: any failure creates nothing.

Native definition creates and edits of open lanes union canonical item prerequisites
from the verified spec into `depends_on`. Edits preserve caller edges and use
the same rule in `apply_ops`. Removing a mandatory edge returns a validation
refusal such as `demo:WORK: cannot remove mandatory spec prerequisite
demo:PREDECESSOR`. A ref advance leaves the in-flight observation in effect.
The next request reads the new tip. Missing, incomplete, malformed, legacy and
unavailable packets use ordinary definition rules and add `spec_notices` on success.

Set `check: true` in the object body to validate a create batch with the same
authorisation and graph checks. Success returns `{checked:[keys]}` and any
`spec_notices`. Independent row errors are reported together. A check does
not create definitions, events,
or write receipts. The check is a preview of the current graph, so a later
create runs the validators again.

Run `plangraph keeper define --check --file FILE`
before submitting a definition file. The command sends an intentionally invalid
`Idempotency-Key: define preview` header. Keeper releases with preview support
route checks directly to validation. Earlier releases with idempotency support
reject the header before dispatching the create. Sync the Keeper server and the
CLI to the same release before enabling definition previews.

### `POST /v1/import_items`
Router. Same body; honours `state` = `open|claimed|in_review` (claimed items get
epoch 1 and `claimed_by = owner`). `done`/`cancelled` are `400`. [Created].

### `POST /v1/edit_definition`
Router or l1 of the project. The body `{key, fields:{...}}` requires a string `key`.
Editable fields include `title,
description, host, wait, layer, role, agent_id, phase_kind, fixes, choices,
kg_refs, estimate_h, estimate_src, done_criteria, evidence_kinds, depends_on,
track, owner, note, review_tier`, and `priority` (router only). `estimate_src`
must be a non-empty string (≤ 64 chars) and needs a non-null `estimate_h`; an
`estimate_h` edit without `estimate_src` stores the editing principal's name
there. `200 {key[, spec_notices]}` [EditResult]
(`{key, priority}` when only `priority` was sent). Only `open` items are
editable (`400 bad_state`); the router may change `review_tier`/`evidence_kinds`
of a `claimed`/`in_review` item (this voids earlier verdicts). Lowering a tier
is router only. A `note` that drops a stored non-empty line (lines counted each
time, LF and CRLF alike) is refused with the count unless `replace_note: true`;
`append_note` (never with `note` or `replace_note`) adds text after the stored
note, which stays byte for byte. The batch `edit` op follows the same rule.
Errors: `400 validation|cycle|note_would_be_replaced`, `409 conflict`.

### `POST /v1/set_priority`
Router. `{key, n}` (integer, `priority` accepted as an alias of `n`).
`200 {key, priority}` [Priority].

### Claim and lease rules

The native Keeper reads `spawner_claims_enabled` from `keeper.json` at daemon
startup. The boolean defaults to `false`. Turning it on requires the owner's
approval. Restart Keeper to apply a change.
The setting controls new claims. After a restart with issuance disabled,
the same login and run can still renew or return an existing claim by
presenting its current epoch.
The native batch launcher requires a saved admission to resume a run-bound
claim. Fleet sessions and ordinary writer cards use their existing claim flow.
The batch watcher uses the acquiring run ID acknowledged by Keeper. Fresh claims
under ordinary logins use the configured `pg` client. The PostgreSQL fixture
verifies that the watcher extends the saved epoch's lease after a restart with
issuance disabled and then returns it.

For `claim`, `claim_batch`, `heartbeat`, `heartbeat_batch` and `release`,
the spawner sends a top-level `run_id`. Keeper applies the ordinary project,
spec, predecessor and staleness checks on acquisition. It records the run
in the acquisition event and echoes `run_id` with the epoch in each successful
spawner grant and renewal.
The run ID prevents accidental mix-ups between runs. Anyone with the spawner
login can present another run's ID.
A review return at the same epoch preserves the binding. A router reopen
at a new epoch leaves the claim to the reaper. Once a claim is returned or
reaped, the same run can acquire a new epoch. An exact retry with the
original idempotency key returns its saved reply.

Keeper audits refused spawner lease requests by actor and verb and includes
the item key when the request supplies a valid single key. A missing,
non-string or invalid `run_id` on a request that requires it returns `403 forbidden`.
A spawner heartbeat or release with a missing or non-integer epoch returns
`400 validation`.

The stored claim grants only lease rights. Keeper refuses delegation,
claimant evidence, submission and decision closes on that basis.
Merge locks, landing stage telemetry and other established writes continue
through their existing authorization checks.

### `POST /v1/claim`
`l1`, `worker`, or `phase-worker` scoped to the project. When `spawner_claims_enabled`
is on, a scoped spawner can also claim with a valid `run_id`.
`{key[, lease_s]}`; `lease_s` is clamped to
60..86400. `200 {key, epoch, lease_until}` [Claim]. Errors: `400 bad_state`
(not open, or dependencies unfinished), `409 conflict` (already claimed;
exactly one of concurrent claimers wins), `403`.

### `POST /v1/claim_batch`
l1 or worker scoped to the project. When `spawner_claims_enabled` is on, a
scoped spawner can also claim with a valid `run_id`.
`{keys: [key][, lease_s, force_stale]}` accepts up to 200 keys in one
transaction. `200 {results: [...]}` contains a grant or `{key, error, msg}`
for each key in request order.

### `POST /v1/delegate`
The claimant. `{key, worker}` where `worker` is a worker principal scoped to the
project (`400 validation` otherwise). `200 {key, delegate}` [Delegate].
Errors: `400 bad_state` (not claimed), `403`.

### `POST /v1/heartbeat`
Claimant, delegate, or the item's writer run token. `{key, epoch}`.
The spawner claimant must include its stored `run_id` and current `epoch`.
`200 {key, epoch, lease_until[, idle_hours, run_id]}` [Heartbeat]. The lease
only grows. Keeper includes `run_id` after matching the stored run binding.
A renewal of a legacy claim has no `run_id` in its response.
`400 bad_state` unless `claimed`.

### `POST /v1/heartbeat_batch`
l1 or worker, subject to the existing holder checks on each item. The spawner
can renew only its own claims with the stored `run_id` and current epoch for
each item, including when new spawner claims are disabled.
`{claims: [{key, epoch}]}` returns `200 {results: [...]}` in request order. Each successful row uses
[Heartbeat]. A refused row contains `{key, error, msg}`.
The native Keeper includes `idle_hours` on successful renewals after two hours
without observed work in the current claim window.

### `POST /v1/claim_watchdog`
Native Keeper only. `{shadow?, after?}` [ClaimWatchdogRequest] returns `200 {idle_claims, next_after?}` [ClaimWatchdogPage].
Pass `next_after` as `after` to continue. Shadow suppresses alerts and releases. Incomplete observations get their own rows.
Enabled effects require the configured routing principal. Delivery requests use the default scan options.
`{delivery: {pending_after: id}}` returns `200 {pending: [{id, notice}]}` [ClaimWatchdogPending]. Start at `0` and advance to the last returned ID.
Once both recipients accept, `{delivery: {accepted: id}}` records an idempotent acknowledgement and returns `200 {accepted: id}` [ClaimWatchdogAccepted].

### `POST /v1/release`
Claimant or router. `{key, epoch}`. `200 {key}` [KeyOnly]; the item is `open`.
The spawner claimant must include its stored `run_id` and current `epoch`.

### `POST /v1/add_evidence`
Claimant, delegate or writer run token. `{key, epoch, kind, ref}` (`kind`
`commit` is `403`). `200 {key, kind, verified, detail, ref}` [Evidence]; an
unverified row is still `200`. `400 bad_state` unless `claimed`, except kind
`deploy` on an `open` item whose Plan-Item commit trailer is on the default branch (of
any scanned repository; a decision-only delivery or a merge-body mention does not count):
an l1 or worker scoped to the project may attach it without a claim; `403` for any other
principal or a run token; the event carries `merged_open`. The router endpoint and the
granted batch path keep their own rules and need no trailer.

### `POST /v1/add_evidence_router`
Router. `{key, kind, ref}`; item must be `claimed` or `in_review`, except kind `deploy`, which
an `open` item also takes with no Plan-Item trailer check and no `merged_open` audit field. The
granted batch op `add_evidence` runs the same code and has the same exception. [Evidence].

### `POST /v1/submit`
Claimant, delegate or writer run token. `{key, epoch[, source_round]}`. A writer
run token must supply the source round, available from `write_context`. A stale
round is `409 round_stale`.
`200 {key, epoch, round, state:"in_review"}` [Submit]. Errors:
`400 evidence_missing|evidence_unverified|bad_state`.

### `POST /v1/verdict`
Reviewer (or reviewer run token). `{key, ok: true|false[, reason, binding]}`.
`ok` must be a JSON boolean. A seat must supply its admission binding and
first bind its decision through `bind_seat_verdict`.
`200 {key, state, reviews_passed}` [Verdict]. The state is
`done`, `in_review` (first `high` verdict), `claimed` (changes requested) or
`open` (second consecutive change request). Errors: `400 bad_state|
family_unknown|evidence_*`, `409 same_principal|same_family|conflict|round_stale`.

### `POST /v1/cancel`
Router, or l1 of the project (`409 conflict` while an active item depends on
it). `{key[, reason]}`. `200 {key, state:"cancelled"}` [Cancel]. Allowed from
`open`, `claimed`, `in_review`; otherwise `400 bad_state`.

### `POST /v1/reap`
System role only; every HTTP token of another role gets `403`. Expires lapsed
leases. `200 {expired[], overdue[]}` [Reap].

### `POST /v1/waive_second_family`
Router. `{key, decision_id}`: the decision row must name the key in `Waives:`.
Only `high` items (`400 bad_state` otherwise). `200 {key, state,
review_waiver}` [Waive]. `400 evidence_unverified` for an unknown decision or
one that does not name the key.

### `POST /v1/close_on_decision`
Router. `{key, batch_ref: "<path>@<sha256>"}`. The item must be `claimed` or
`in_review` with tier `none`, carry verified `decision` evidence (and commit
evidence if listed) whose `Closes:` tokens name the key, and the batch file must
lie in a configured batch root with a matching digest. `200 {key,
state:"done", decision_ids[], sha256}` [Close]. Errors: `400 validation|
bad_state|evidence_missing|evidence_unverified`, `403` (outside batch roots).

### `POST /v1/set_legacy_state`
Router. `{key, state: "claimed"|"in_review"[, note]}` on an `open` item; epoch
+1, `claimed_by` = the item's `owner`, no lease. `200 {key, state, claimed_by}`
[Legacy]. `400 bad_state` unless open.

### `POST /v1/apply_ops`
Router. `{ops:[Op], batch_ref?, base_seq?, dry_run?}`, 1..500 ops, all or nothing (contract section
7). `base_seq?` (non-negative int), `dry_run?` (bool). `200 {applied: N, results:[...]}` [ApplyOps];
dry_run reply `{applied, results, dry_run:true}`. `409 conflict` for stale base_seq. A refusal returns the failing
op's status and code with `msg` = `op <n> <op> <key>: <code> <message>`.
A native single router `add_dep` or `remove_dep` with a whole D-id as
`batch_ref` carries `decision_id` in the resulting `item_defined` event when
the edge changes.

### `POST /v1/migrate_descriptions`
Router. No fields. `200 {migrated:[keys], skipped:[{key,reason}]}` [Migrate];
moves folded `description:` note lines into the column of active items.

### `POST /v1/rehome`
Router. `{key, new_project[, host]}` on an `open` item. `200 {old, new, host,
repointed[]}` [Rehome]. The old key is cancelled and aliased to the new one;
unlocked dependents are re-pointed. `400 validation|bad_state`, `409 conflict`.

### `POST /v1/record_run`
Spawner. `{key, run:{run_id, phase:"started"|"finished"[, rc, writer:{model,
family,source}, seats:[{model,verdict,run_id}], native_launch_refusal]}}` on a
`claimed` or `in_review` item.

When the spawner login holds the item and Keeper has stored a run binding,
Keeper classifies the normalized report. A report carrying any writer fact must
name the bound run at the current epoch, even if it also reports review seats.
The `writer` block and `native_launch_refusal` carry writer facts. Unknown run
fields also require the bound run. A foreign writer report or a binding that
cannot establish ownership at the current epoch returns an audited
`409 conflict`. The completion sink treats that conflict as final.

A report with only run metadata and optional seat results follows the existing
journal behavior for other runs. The run ID, phase, return code and item key
are metadata, and an empty seat list is accepted. These reports can add run
citations and update seat models while preserving the claim state, holder,
epoch, lease, bound run and writer facts. The spawner login can still submit
review facts from an unrelated run.
That behavior has its own plan item. The existing authorization applies to claims
without a stored binding and to calls by a spawner login other than the holder,
regardless of the issuance setting.
`200 {key, run_id, phase, writer_model, seat_models, run_ids}` [RecordRun].
An authorized repeat of the same `(run_id, phase)` returns `{..., duplicate:
true}` and appends nothing.

### `POST /v1/answer`
Router. `{key, text, decision_id}` for a `question`/`decision` item that is
`open`, `claimed` or `in_review`; the decision row must name the key in
`Closes:`. `200 {key, state:"done", decision_id}` [Answer].

### `POST /v1/mint_run_token`
Router, or l1 of the project. `{key, role:"writer"|"reviewer", run_id}`.
`200 {key, role, run_id, epoch, expires_at, token}` [MintToken]; the token is
shown once. Errors: `400 bad_state|evidence_unverified|validation`.

### `POST /v1/admit_seat_verdict`
Router or spawner scoped to the project. Body and `200` reply are the binding
`{key, epoch, round, head, seat_run}`. The item must be in review at that
epoch and round, and `head` must be its current verified commit. A seat run
can repeat the same admission.

### `POST /v1/bind_seat_verdict`
Reviewer or reviewer run token. `{key, ok, reason, binding}` pins the boolean
decision and reason to the admitted seat before delivery. A reviewer run
token must match `binding.seat_run`. `200 {binding}`. A different payload
for an already bound seat is `409 conflict`.

### `POST /v1/write_receipt`
`{id, verb, body[, legacy]}`, where `id` is a 32-character lowercase hex
invocation ID assigned before the first send. An active writer run token
can execute `heartbeat`, `add_evidence` or `submit`. The submit body must
include `source_round`. The keeper stores the mutation and outcome in one
transaction. A reviewer or reviewer run token can deliver a bound seat
verdict with `verb: "verdict"` and the same body as on the direct verdict route.

A successful write or settled seat verdict returns `200 {id, result:"ok", reply}`.
A recorded refusal has `result` set to its refusal code and includes `msg`.
Repeating an invocation with a stored writer outcome returns
`{id, result:"duplicate", first[, reply, msg, legacy]}` with its original result
code in `first`. Legacy receipts carry `legacy:true` and only the historical code.
A request marked `legacy:true` with no known outcome returns
`{id, result:"recovery_required"}`. A revoked run token can recover its own
stored writer receipt or exact settled seat verdict.

### `POST /v1/replay`
A run token, or a reviewer principal submitting an all-verdict batch.
`{entries:[{id, verb, body[, legacy]}]}` takes 1–100 entries with the same ID
and body format as `write_receipt`. For writer verbs this route looks up
stored outcomes only. An unknown historical invocation requires recovery
and performs no write. Send fresh writer invocations through `write_receipt`.

An active reviewer can deliver a previously bound seat verdict through
this route. A revoked reviewer run token can use replay only when every entry
matches a settled verdict for that token. A missing binding is refused.

`200 {results, recovery}` [Replay]. Results contain `{id, result}` and may
include `reply` for a verdict or a stored writer reply, `first` for a duplicate,
or `legacy:true` for a historical receipt. Invalid entries carry a refusal
code and may have a null `id`. Unknown historical writer requests appear in
`recovery` as `{id, result:"recovery_required"}`.

### `POST /v1/withdraw_review`
Router. `{key, decision_id: "D-<n>"}` for an `in_review` item whose evidence
kinds include `decision` (or whose done-criteria ask for no commit); the
decision must name the key in `Closes:`. `200 {key, state:"claimed", epoch,
lease_until}` [Withdraw]. Same epoch, fresh lease, reviewer cleared.

### `POST /v1/reopen`
Router. `{key, reason: "<=500 chars", decision_id: "D-<n>"}` for an `in_review`
item; the decision only has to be recorded (no `Closes:` naming).
`200 {key, state:"claimed", epoch, claimed_by, lease_until}` [Reopen]. Same
claimant at epoch+1 (round reset, reviewer and waiver cleared, fresh lease,
live run tokens revoked); it never closes the item. `400 validation|
evidence_unverified|bad_state`.

### `POST /v1/set_kind`
Router. `{key, kind:"question"|"operator_task"}` for an `open` `lane`; sets
`operator` true and the kind's default `wait`. `200 {key, kind, was:"lane"}`
[SetKind]. `400 validation|bad_state`.

### `POST /v1/spec_gate`
One of two bodies. `{claim_for_spec: key}` (l1, worker) claims an item to write
its spec, replies like `claim` and asks for no packet. `{report_hours: N}` (l1,
worker, spawner, router) returns `200 {project: {needs_spec|unknown: {starts,
keys}}}`, the recorded claims of the caller's projects (router: all).
Phase-worker tokens get `403`. A claim that the gate refuses replies
`409 needs_spec` or `409 unknown`. Served by the native daemon; see
[the spec gate](../spec-tools.md#require-a-spec-on-main-before-a-claim).

### Deployment projection

Show, ready and snapshot JSON may include `effective_state` and
`depends_on_deployed`. Completed rows include versioned `deployment` metadata.
The persisted lifecycle state remains `done`. An explicit deployed dependency
names a key in the final ordinary dependency list and requires that key's
effective state to be `deployed`.

A close whose deployment scope cannot be read keeps the duty as `unresolved` with
the inputs of its classification. A later scheduled close pass classifies it again
and replaces the row once the scope reads; until then the duty stays owed.

The native daemon implements `GET /v1/undeployed`. The contract lists it
in `native_routes`, and the Rust contract suite checks its authentication,
method and result. It accepts optional `project`, `host` and `unit` filters.
Router and system roles see all projects. L1, worker and reviewer roles see
their scoped projects. Returns `{items, pair_count, pairs, holds}`, with
`items` counting distinct keys after filtering.

### `POST /v1/part_review_context`

The configured split-review dispatcher submits `{key}` for its own project.
The route returns `{key, epoch, round, head}` for the item's current review
round and verified submitted head. Capture this binding before assigning the
review seats.

### `POST /v1/part_review_reconcile`

The scoped dispatcher submits the version 1 item binding, manifest, membership
and roster digests, with sorted family rows and their delivery and source
proofs. The Keeper native ready hook verifies the matching protected dispatcher
publication and the binding under the existing item write lock. A scoped
negative takes precedence. Keeper stores the outcome and exact receipt
atomically. An identical retry returns that receipt. A different payload for
the same delivery identity is refused as a conflict.

The response includes the item binding, each canonical family's delivery ID,
persisted run contributors and disposition. Positive acceptance includes its
head, timestamp and contributing run IDs.

### `POST /v1/part_review_receipts`

An all-project router, spawner or system principal submits `{project, since,
until}` with an exclusive upper bound and a window of at most 31 days. The
response includes the versioned window, source revision, completeness, count
and durable receipt references, plus a digest of the window. A bounded window
containing legacy outcomes whose family proof is unavailable is marked
incomplete. The legacy receipt read retains its existing response shape.
