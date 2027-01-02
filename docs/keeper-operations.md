# Keeper operations

See [Keeper](KEEPER.md) for the storage model and verb contracts and
[Keeper delivery evidence](keeper-delivery-evidence.md) for merge hints and commit trailers.

## Message long polling

`GET /v1/messages?since=SEQ&wait_ms=MS` releases the Keeper request lock
while waiting. It re-reads periodically when no notification arrives. The
configured path opens a fresh committed read view on each pass. The legacy
path takes the shared request lock briefly for each read on the writer's connection.
With request timing enabled and valid clock samples, a completed authenticated poll
emits one `request_timing` record with `verb=messages` and the authenticated principal.

## Owner answers and project order

The owner's saves from the web page are keeper messages of the principal `owner-web`. Read them with
`plangraph owner answers` and `plangraph owner order`; see [owner web](owner-web.md). A session that waits
with `plangraph pass wait` is told of a saved answer by one line that names the command to read it with
([pass command](pass-command.md)).

To free items by one answer of the owner, write the list of the question, wait for the owner to
choose its option on the page, then lift with the number of that answer:

```
plangraph keeper --as router lift-list QUESTION --option ID KEY...
plangraph owner answers --key QUESTION
plangraph keeper --as router lift --answer SEQ
```

The Keeper configuration needs `lift.owner_login`; causes of a refusal and the release order are in
the [lift reference](keeper/lift.md).

## Keeper rules in Rust

`plangraph keeper-policy serve-merge-refresh` installs these rules on the Keeper it starts:
[what a question must carry](keeper/question-parts.md) and
[incidents on done items](keeper/regression-items.md).
`plangraph keeper-policy question-report` lists the open questions that lack a part.

## Registered deployment hosts

Keeper resolves `Deploy-Hosts:` against the host-sync roster. If the line
contains no registered host, every registered host must be covered. A registered
host with an unreadable or missing receipt still belongs to the roster and
blocks closure if the item requires it. [The deploy gate](keeper-deploy-gate.md)
says which units each host owes and what proves them. The Keeper unit asks to be [the last one killed for memory](../deploy/oom-policy.md#who-is-killed-first).

Receipts come from `plangraph host-sync run`. A `--dry-run` preview and the
handoff child that a rollout starts write no line to the site command log; the
rollout itself writes one.

The worker disk sampler sends a prolonged build-stop alarm to the `routing`
and `attended-impl` inboxes through host-link. See [the sampler](operations/worker-disks.md#build-pressure-sampler).

## Router retier of an in-review item (D-950 rule)

The router may `edit` `review_tier` / `evidence_kinds` of a `claimed` or `in_review` item (the keeper allows it; an L1
edit of a non-open item is refused). Fleet rule (routing, 2026-10-10): use it ONLY for ops/config items that produced no
code commit, and only with a D-row naming the key in `Closes:`; md-sync then closes the item on that decision. It is
audited: the hash-chained `item_defined` event records `"while": "<state>"` and the new tier
(the keeper `events` table; the activity page shows recent events), so a retier during review is visible. `withdraw_review` stays the path for items
that are decision-closable by their own definition.

## Reviewed head of an item in review

The commit that an item in review waits on is the newest `commit` or `commit+ci` evidence row of its current epoch that
holds a full commit ID (40 or 64 hex digits), read as Keeper verifies it: `ref.sha` before `ref.commit` for `commit`,
`ref.commit` for `commit+ci`. The `item.review` check and the `review_return` verb read it the same way. Without such a
row the check also takes the `Closes <key>@<sha>` of the note ([items in review](host-tools.md#items-in-review)).

## Next item for a heartbeat (PG-READY-OWNER, D-953)

`pg ready --project P --mine --agent -n 1` (HTTP `GET /v1/ready?project=P&mine=1&agent=1&n=1`, MCP `ready` with
`mine`/`agent`) returns the best item the caller can start now: state `open`, dependencies satisfied by completion or accepted train parts, owned by the caller
(`--owner NAME` for another principal), operator steps excluded (`operator` flag or kind question/decision/
operator_task), ordered by (-priority, -unblocks, estimate, key). Then `pg claim KEY --lease 2h`. Offline (keeper
unreachable) the CLI answers from the snapshot; `--mine` then cannot resolve the caller and lists all owners.

## Change log (PG-CHANGELOG-GEN)

`changelog(since)` (read verb, any authenticated principal; `GET /v1/changelog?since=...` text by default, `fmt=json` for
`{since, head_seq, entries}`; `pg changelog --since DATE|SEQ`) folds the hash-chained events into one line per change:
`created` (`item_created`), `closed` (`review_passed` = review, `closed_on_decision` = decision ids), `answered`
(`answered` + decision id), `cancelled` (reason) and `restart` (`outage_recorded`: the keeper came back after a gap; a restart
without a gap leaves no event). Decision ids carry the DECISION cell of their row in the configured decisions file (cut to
100 chars; ids stay bare when the file is unreadable). `--since` is an event seq (entries with a greater seq) or a date /
ISO datetime (entries at or after it, UTC). The text is a pure function of the events: header
`changelog since X | head #N | M entries`, `## YYYY-MM-DD` groups, `HH:MMZ #seq type key | title | detail` lines, a
`totals:` line (`no changes` when empty). Freezing the result into CHANGELOG.md is a manual step.

## Live page incident

The installed `plangraph live-page follow` command records an incident on `plangraph:PH-UI-STABLE` when the render head stays behind main or a fetch or Git failure prevents a fresh comparison for more than 24 hours. `PLANGRAPH_ALARM_ITEM` can override the incident item. See the [live-page deployment](../deploy/README.md#live-page).

The Done lines of a session's status card reach the fleet worklog through
[`handoff-check`](fleet-sync.md#handoff-check), which never writes to the Keeper.

The [Settings page](settings-page.md) lists Keeper-related settings and shows which are in force
where a running value is available. The publisher reads the repository and local configuration
files named in `configuration/settings-page.toml` and uses reports from running services, hiding
secret values before publication.

## Plan metadata audit (PG-AUDIT-META, D-1012/D-1013)

`audit_meta(principal, project=None, stale_days=3)` (`store_audit_meta.py`; the pure logic, the text render and the
skeleton writer are `audit_meta.py`) answers two questions from the keeper's own rows: which items lack the metadata a
worker needs before it can start, and which claims have gone quiet. Nothing is fetched: no git, no network, and the age
of a claim is measured against the **injected clock**, never the wall clock. Doors: CLI
`pg audit-meta [--project P] [--stale-days N] [--skeleton DIR]`, HTTP `GET /v1/audit-meta?project=&stale_days=`
(text by default, `fmt=json` for the data below), MCP read tool `audit_meta` (`project`, `stale_days`).
Roles: **router and l1 only** — any other role is `forbidden` (403), as is a run token (`run_gate`). An l1 sees only its
own projects; `--project` naming another one is refused with the same `forbidden` every other cross-project request uses,
and the message names only the project — never its keys or counts. `stale_days` is validated (whole number, 1..9999)
**before** anything is read, so a bad value costs no query. A successful read is exit 0 and one `audit_log` row like every
verb, refusal included.

### Missing metadata

Only `open` and `claimed` items are audited: an `in_review` item is with its reviewer, and `done`/`cancelled` items are
locked and cannot be edited. A text field is missing when it is NULL or whitespace-only; `estimate_h` is numeric, so it is missing when NULL or when `estimate_src` is `default`.

| field | kinds not audited | also missing when |
|---|---|---|
| `description` | none | — |
| `estimate_h` | `gate`, `question`, `decision`, `operator_task` | `estimate_src` is the `default` marker (SPEC: the plan stated no number, the stored figure is a placeholder) |
| `done_criteria` | `gate`, `question`, `decision`, `operator_task` | — |
| `owner` | none | — |

A gate is a checkpoint and an operator kind waits on an answer or a task, so neither is estimated work; every kind is
still audited for `description` and `owner`, which every item needs. Per project each field reports `{field, count,
keys}` with the keys sorted; `missing_items` counts an item once however many fields it lacks; `stubs` carries one
skeleton entry per such item (`key`, `title`, `state`, `fields`, `current` — the four audited values as cells).
`totals` repeats `{projects, audited, fields, missing_items, stale_items}` across the caller's scope.

### Stale claims

A `claimed` item whose **newest event** is older than `stale_days` days. A `heartbeat` extends the lease without
appending an event, so a claim that only keeps its lease alive still ages out here: that is what `renew` means below.
Groups are keyed by `claimed_by`, falling back to `owner` when it is empty (a legacy import claims by an owner string)
and to `(none)` when both are, sorted by holder then key; each entry is `{key, claimed_by, last_ts, age_days, action}`.
The suggested action is the first match:

| action | when | what the router does |
|---|---|---|
| `close-by-D-row` | the key carries verified `commit` or `commit+ci` evidence — exactly the snapshot's `merged` rule, read from the `evidence` table, so the audit stays cheap and read-only (no git call; an unverified or non-commit row never triggers it) | the work is on `main`: write the decision that names the key in `Closes:` and close it (or review it, if its tier is not `none`) |
| `release` | no claimant name, or a name that is not a stored principal, or the last event is older than **2×N** days | the claim is held by nobody the keeper can reach, or has been quiet twice over: `pg release` it back to the pool |
| `renew` | otherwise (known claimant, between N and 2N days quiet) | probably still live work: ask for a heartbeat, or release it if the answer does not come |

The text is a pure function of the rows and the injected `now`: header `audit-meta now <iso> | stale-days N | projects
a, b`, one `P: missing X items \| stale Y claims` block per project with a `field  count  keys` line for each audited
field (`-` when none), a `  stale HOLDER (n)` group and `    KEY  last TS  age Nd  -> action` lines, then a `totals:`
line. `--json` carries the same data, byte-for-byte equivalent.

### `pg audit-meta --skeleton DIR`

The verb only returns data; the CLI writes the files. One `<project>.BATCH.yaml` per project **that has findings** (silent projects write nothing), plus its sibling note, and the directory is created if missing; the written paths go to stderr so stdout stays the text (or `--json`, which still writes the files). The YAML is `docs/BATCH.md` shape (`batch: audit-meta-<project>`, `principal: router`, `source: <project>.BATCH.md`, `source_sha256`, `ops:`), and `source_sha256` is computed over the note's bytes as they are written, so `python3 tools/apply_batch.py DIR/P.BATCH.yaml
--dry-run` (validation and digest check, no HTTP) accepts it — which the tests prove by importing `tools/apply_batch.py`.
Project names are made filesystem-safe (`[^A-Za-z0-9._-]` → `_`).

Exactly one `op: edit` per item, listing only the missing fields, each value an empty string: `apply_batch`'s validator accepts `""` (checked), so the stub parses as-is and the emptiness is the point — nothing here proposes a value. Two YAML comments precede each op: the item's `key | title | state` + the missing fields, and its current `description=… | estimate_h=… | done_criteria=… | owner=…`. The note file explains all of that and two caveats: `principal: router` is a placeholder (an applier needs a router token of that name; an l1 has no batch door and edits with `pg define --edit`), and an item listed as `state claimed` cannot be edited until it is released, because `edit_definition` only accepts `open` items.

## Backup retention (PG-BACKUP-RETENTION)

The keeper writes no backups itself; operators leave ad-hoc copies (`backup-pre-*.db`, `keeper.db.pre-*`, `keeper.db.bak-*`, `pre-*.db`, `keeper-pre-*.db`) in the keeper data dir, and they pile up. `pg admin prune-backups` trims them. It needs no keeper config and has no default directory.

    pg admin prune-backups --dir DIR [--keep 10] [--daily-days 7] [--apply]

- Policy: keep the newest `--keep` files by mtime, plus the newest file of each of the last `--daily-days` UTC calendar days; delete the rest. Files with a future mtime are kept.
- **Dry run is the default**: it lists what would go, bytes freed and `du before` / `du after (projected)`, and deletes nothing. Only `--apply` unlinks. Exit 0 ok, 2 bad arguments or directory (`/`, empty, missing), 1 if any delete failed.
- Never touched, whatever the name: `keeper.db`, `keeper.json` (and `keeper.json.*`), `*.token`, `*-wal`, `*-shm`, `*.lock`, `*.pid`, `*.alive`, `*.log`, `plan.snapshot*`, `md-sync*`, symlinks, sub-directories (not entered; no recursion) and any name outside the explicit allow-list in `backup_retention.py`.
- Opt-in keeper hook (default off), in `keeper.json`: `"backup_prune": {"enabled": false, "dir": "<path>", "keep": 10, "daily_days": 7, "interval_s": 21600}`. When `enabled`, the daemon prunes (apply) once after startup and then every `interval_s` on a daemon thread that stops on shutdown; errors go to stderr and never stop the keeper. `enabled` without `dir` is a config error. If startup fails before the shutdown thread exists, `daemon.run()` independently attempts to stop the reaper and close the socket under `suppress(Exception)`, preserving the original startup error even if cleanup raises.
- Alternative to the hook: run `pg admin prune-backups --dir DIR --apply` from a Semaphore playbook or cron job.

For a Postgres schema advance, use the [migration-first keeper restart](keeper-postgres.md#schema-and-migrations) on the keeper host.

## Run-token write receipts

The `pg` CLI uses the native `plangraph` client for run-token heartbeat, evidence, and submit
writes. The client saves a fresh invocation ID and one file per write before sending. Set
`PG_OUTBOX` to the run's original JSONL path to use the adjacent `.d` directory and import
its entries in order. With no override, the client uses its local state directory and a queue
bound to the run credential.

The `plangraph` verbs that build or test (`fast-checks`, `ci`, `affected-test-run`, `test-vacuity`) lower themselves to [build priority](operations/run-priority.md); keeper verbs keep the caller's.
On a host whose profile states a [fleet share](operations/fleet-share.md), only those four build verbs also move into a scope under `agent-tests.slice`.

`pg replay` resumes the same queue with the original run credential. The keeper authenticates
before reading request bodies. A verified revoked run credential only permits exact receipt
readback on the receipt routes. The keeper commits the mutation and its result together, so the
same invocation can recover the result after a lost reply
even if a submit revoked its token. A submit carries its source review round and waits for
earlier evidence in the same claim to be verified, superseded by later verified evidence of
the same kind, or explicitly resolved. An imported entry with no historical
outcome stays queued for routing recovery. A router can record a disposition with
`pg replay --resolve-entry INVOCATION --decision D-ID` using the run's `PG_OUTBOX`.

For rollout, apply Postgres Migration 15 (`keeper write receipts`) with `pg admin migrate`,
restart the keeper, and deploy the matching native `plangraph` client. The migration imports
known legacy outcomes.

The landing, launch and placement adopters name the receipt model's verbs in
[external-action receipts: adopters](ext-action-receipts-adopters.md).

### Seat verdict receipts

The spawner registers the item, claim epoch, review round, verified head, and seat run before
launch. The reviewer binds its boolean verdict and reason once. Direct delivery and replay
both check the admission and the payload inside the verdict transaction. The original
reviewer run token can read its settled verdict through direct delivery or replay after
revocation. Every entry in such a replay batch must already be settled for that token.
Outside run-token replay, only reviewer principals may submit an all-verdict replay batch.
A new round requires a new seat binding even when the head SHA is unchanged. The keeper stores these records in
`op_receipts` alongside run-token write receipts.

## Placement rules migration-gates
Migration 11 requires operator GO naming the reviewed SHA and scope, verified
backup and disposable-schema rehearsal before application through the migrate role.
Verify runtime DML-only grants, approve API restart, and rehearse rollback first.
Writers have no live authority; tests use only fixture-owned temporary schemas.
Keep application writers stopped during rollback and restore: fixed tables and
indexes become `*_retired_v11` under migration and exclusive table locks.
Preserve audit rows; reapplication requires an explicit restore plan.
Mandatory ephemeral PostgreSQL CI must pass before merge; storage is not closure. `quota_alarms.py` (systemd timer, deploy/systemd) reads gateway quota snapshots (sqlite opened read-only via `QUOTA_SNAPSHOT_DB`, else `docker exec`) and sends one routing line per 50/75/90 % threshold per window, deduped in a pruned state file with poll checkpoints and last null-reset observations to recover refills across downtime; timestamp formats are normalized and read-only database paths are URI-escaped; a window with no snapshot for 3 h, or no fresh snapshot at all, sends a `quota-alarm-stale` or `quota-alarm-blind` line (daily while it lasts) instead of exiting silent. Quota alarm polls skip malformed snapshot rows independently and include their count as `malformed=N` in the stale/blind notice; healthy windows continue to alarm. Corrupt JSON state is moved to a timestamped `.corrupt-*` sibling, and the poll starts empty with a recovery notice (dry runs leave the file unchanged). Docker reads require an explicit `QUOTA_GATEWAY_CONTAINER`; prefer the read-only `--db` source. The example systemd unit requires a checkout at `%h/code/plangraph` and `/usr/bin/python3` version 3.11 or newer; override WorkingDirectory, PYTHONPATH and ExecStart for a different checkout or virtualenv.

Rule 3.26: merged-close backfill may count a passing spawner cli_reported review
record bound to the merged head, with consistent attempt provenance. Auth/secrets
cards cannot use these low-trust seats; their existing two-seat gate remains.
When reading a diff-bound seat, the keeper requires the dispatch and completion
bindings to agree on `base_sha`, `head_sha`, and `diff_sha256`. The bound head
must also match the completion and the requested head. A caller that supplies
an expected `review_binding` requires an exact match, so a legacy head-only
record can count only when the caller has requested head-based evidence.

[Per-item checkpoint and status notes](checkpoints/). Add new notes there, one file per item, rather than appending here.

`ready` projects ranked `items`, `needs_reconcile` rows with reasons,
`in_progress` rows with open PRs, `unknown` rows, `spec_blocked` lanes and `spec_notices`.
HTTP text gives spec blockers and notices their own lines. Missing, incomplete, malformed,
legacy and unavailable packets keep ordinary eligibility. `-n` caps ready rows after filtering.
Open definition updates materialize verified edges and return packet notices. An in-flight
request keeps its observation when the Git ref advances. Writer-start admission owns spec
confirmation. See [prerequisite drift](spec-tools.md#report-prerequisite-drift) and `ready --needs-reconcile`.
Untouched age, superseded-premise context and [spec landings](specs/LE-KEEPER-MERGED-HINT-TRAILER-ONLY.md#decision-sources) remain informational, matching claim.
Merged trailers, branch topology and open PR heads share a per-repository cached
index (10 seconds), refreshed from origin. All candidate rows are checked;
ready performs no per-item git/gh calls. Failed origin fetches never classify
items from stale local facts. Failed PR-head fetches, missing head commits and
unavailable PR inventories remain unknown. A single visible text WARNING line
and the JSON `warnings` list report each affected project's stale index, reason
and `age_seconds` since the last successful origin fetch (null / age unknown
if none was observed). Cached failures retain their warning and age; they are
retried after 10 seconds. Independently verified decision/merge facts can still
require reconciliation. Unconfigured or unavailable local adapters retain the
existing best-effort behavior. Ready and claim scan registered repositories because a PR in another
repository can carry the item's full key. An unavailable PR inventory in any scanned repository can
put the item in `unknown` and refuse its claim. Claim refreshes the index before enforcement.
L1 and worker claims can use the audited `force_stale` override for unverified work and decision
facts. Phase-worker and system claims require a verified PR inventory. A known open PR refuses
every claim until it closes. Ready and claim share merge PR metadata computed from the refreshed
target topology, even when local main lags origin.

`PYTHONPATH=/path/to/plangraph/src /path/to/plangraph/.venv/bin/python3 -m plangraph.keeper.cli sweep-claims` prints exactly `{"paths":[...],"branches":[...]}` for active
claimed/in_review items across every project, using a fresh snapshot and each
item's open lanes. Claim metadata paths are included when present. It requires
an unscoped `sweep` (or `router`) token (`projects=[]`) and refuses unavailable or truncated lane inventories,
malformed metadata, filtered snapshots, or a snapshot changed during collection;
there is no offline fallback. The read-only `sweep` role may call only `whoami`,
`snapshot`, and `show` (claims, runs, and PR links); all write verbs and unrelated
reads fail closed with `403 forbidden`. Hosts can set
`PG_SWEEP_CLAIMS_READER="PYTHONPATH=/path/to/plangraph/src /path/to/plangraph/.venv/bin/python3 -m plangraph.keeper.cli sweep-claims"` directly; see [pg-reap](pg-reap.md).

The sweep reader uses the real `show.run_ids` association written by `record_run`
to read local `runs/<id>/record.json` checkout/cwd/run_worktree metadata, including
completed writer runs whose item is still in review. `sweep-claims --state DIR`
overrides the local state directory; otherwise `PG_SWEEP_STATE` from the sweep is used before the HOME default. Optional direct claim metadata is also
accepted. An active claim with neither a resolved local path nor open lanes is
incomplete and refuses cleanup. Unreadable existing local records also refuse.

`sweep-claims` also lists in `branches` every `branch`/`publish_ref`/`pushed` ref a local run record names, and adds
`"unbound_runs": N` (only when N > 0) for active runs with no local record (another host's runs):
their publish ref is unknown, so `plangraph lane-cleanup` then deletes only merged heads
([lane lifetime](lane-lifetime.md)).

### Cancelled dependencies and new children

Cancelling an item removes its incoming `depends_on` edges from live gates and
goals in the same transaction, recording an `item_defined` event on each gate
with `dropped_cancelled_dependency`. Claimed/in-review gates advance epoch and
round so old evidence and verdicts cannot survive the dependency change.
Ordinary work dependencies and frozen done/cancelled gates keep their history.
An edge whose removal would leave live work without a path to a goal is kept
(cancelling a gate with live children stays legal); `kp check` reports it as
`CANCELLED-GATE-DEP` until that work is re-homed and the edge removed.

`define` / `create_items` report `refused` entries for new children whose `under`
gate still holds a cancelled dependency (for example, legacy data), while
creating the independent valid items. Each entry names the child, gate,
cancelled dependencies, and the `remove_dep` recovery. CLI text and JSON expose
these refusals and exit 2. Other validation failures still refuse atomically;
`apply_ops` always retains its atomic refusal behavior.

`kp check` prints `CANCELLED-GATE-DEP <gate> -> <dependency>` for gates and goals,
including frozen ones. JSON exposes `cancelled_gate_deps`; `--strict` exits 1.

### Batch graph reads

The native Keeper installs the batch hooks before accepting HTTP requests.
An eligible `apply_ops` reads the committed graph while the HTTP request lock
is free. The first oversight check confirms a prefetched refusal once against
current rows before recording a denial. The write transaction checks the
snapshot position before the second oversight check. When the position is
readable, the daemon compares PostgreSQL row revisions and dependency pairs
in SQL and reloads affected keys. If the position is unavailable, it reads the
graph under the lock. The batch uses the verified graph for keyed item reads and lends
definition checks the rows they inspect. Dependency replacements preserve the
pairs that stay in the list. A savepoint rollback invalidates the rows changed
by that operation so the next operation reads their restored state. Slice
creation's read-only parent lookup keeps the held graph available. Final
validation runs before commit. It reuses the prefetched findings for the before
graph if reconciliation keeps them and for the after graph if the batch also
leaves validation fields and dependency pairs unchanged. A metadata-only update
found during reconciliation also discards the prefetched findings, so final
validation computes them again.

The batch fixtures use the explicit test DSN and claim each fresh PostgreSQL
schema in its migration transaction. The oversight cases mint against an operator grant in an
isolated protected Git repository. Local mint fixtures replace the synthetic config between
preparation and rotation to verify both phases keep using the issuer's loaded authority. The
commit-race tests require one full item read when another client commits during the early read
and check the exact order of the item lookups that reconcile a commit before the lock. HTTP tests
check that committed graph reads happen outside the request lock. The 400-change
fixture requires one full item-table read. `BATCH_FIXTURE_PROFILE` sets the output
path for an optional profile of the ignored lock-budget benchmark.

The `request_timing` line for `apply_ops` includes `changes` and
`whole_item_reads`, plus `final_check_ms` for the pre-commit check. The
read count includes a discarded snapshot and any
other whole item reads during that request. An unsupported `Idempotency-Key`
is refused before the graph reader opens.

### Claude Code review witnesses

Install the Rust `pg-seat-evidence` binary alongside the keeper. Attach evidence
kind `claude-seat` through the router evidence API with `transcript`, `review_file`
and full merged part `head` fields. `claude_projects_dir` optionally configures
its trusted transcript root (default: the keeper account's Claude projects dir).
The transcript must have the project/session/subagents/agent-ID.jsonl layout.
Every assistant message must name a Sonnet model and the matching session/agent.
A successful `Write` tool call must write the exact review file contents; end the
file with `HEAD: <full head>` followed by `VERDICT: ACCEPT`. Shell write commands
are not witnesses. Missing, changed or mismatched evidence gets a named refusal.
`close-merged` rechecks current-epoch transcript evidence, including inside its
transaction, and counts it with spawner seats. Existing writer-family, high-tier,
sensitive-card and lane-specific witness requirements continue to apply.
Lanes citing D-4504 retain their witness rule; a GO row must explicitly say `Witness: claude-seat` to use this kind.

**Priority levels and aging (KEEPER-PRIORITY-LEVELS-AND-AGING).** 10 = in flight or stops all
work; 9 = operator order of the last 2 days, a lesson that happened twice, or unblocks 2+ lanes;
8 = a lesson that happened once or unblocks one lane; 7 = planned work. An `LE-` item created
without a `priority` starts at 8; a new `INCIDENT LOG` line added to an `LE-` item's description
or note raises it one level (10 at most). The reaper drops an open, unclaimed item one level when
it stood at 10 for 3 days or at 9 for 7 days since its last `priority_set`/`item_created` event
and was not claimed since; `priority KEY <same value>` re-confirms and restarts the clock. Each
change is a `priority_set` event with `was` and `reason`. `digest` carries `priority_levels` (open
items per level) and `level10_warning` when level 10 holds more open items than lanes closed in
the last 7 days.

## Snapshot cache timing

The installed Keeper serves one canonical capture per committed head and
retains up to 64 derived views and 64 MiB of view bodies for that head.
Concurrent readers share a build. HTTP followers wait up to 12 seconds for the
build in flight and receive 503 on expiry. No client repeats that 503, so the
wait ends below the CLI's 15 second request timeout. See the
[snapshot staleness contract](keeper-snapshot-staleness.md) for file
publication, idle inputs and render age.

Each configured HTTP snapshot request emits `snapshot_serve_timing`. Each
file attempt emits `snapshot_file_timing`. Both include `outcome`, `view`,
`cache`, `serve_ms`, `hold_ms`, `build_ms`, `encode_ms` and `bytes`.
On HTTP, `bytes` counts the response body in its wire encoding, named by
`encoding=gzip` or `encoding=identity`. Skipped work contributes zero.
Writer and request timings attribute capture, encoding, signing and replacement.
An isolated snapshot reader that loses its database session returns 503
and records the usual request failure line. On a file write it fails only
that attempt and Keeper stays up. A failed background write is
tried again by itself after a short wait. A failed write at startup waits for
the next change of the plan; a Keeper without a snapshot debounce tries again
on the next reaper pass.
For the controller rollout retain at least 65 minutes and
232 authenticated calls. Include misses, filtered calls, failures, timeouts
and workstation fallbacks. Require all-request p95 below 2,000 ms and no
snapshot-build lock hold of 10 seconds or longer.

A client that resets or breaks its connection writes one journal line,
`keeper: client_hangup count=N`, with the count since the Keeper started. The line
holds no address and no request text. Every other failure of a connection keeps
its Traceback.

## Decisions reads of a write request

The [Rust decision reader rules](decision-record.md#read-decision-text) apply to native writes,
including `reconfirm`. With the `log` source, verbs outside the shared reader, such as `claim`,
still use Python, which can miss live rows or treat quoted rows as live.

The native daemon reads the decisions document (`origin/main` of its repository) once per write
request. It reads before it takes the request lock when the request names a D-id or holds a
`close_on_decision` or an `add_evidence` of kind `decision` (`apply_ops` and its dry run,
`add_evidence`, `close_on_decision` with a `batch_ref`, `close_merged`, `reopen`, `reconfirm`, `answer`,
`withdraw_review`, `waive_second_family`); `submit` and any other batch read when a check first
needs the document. Batch closes and merged closes check the decision rows they consume, including
evidence discovered during the request. An unrelated quoted table can differ between readers while
those rows still agree. A row that reaches `main` after that read is not seen by the request's checks.
So before a request that used the document commits, the Keeper asks the remote for the head of
`main` once more (`git ls-remote`). That question runs under the lock and has a limit of its own,
5 seconds, whatever the read limit is; over it the request is rolled back and refused with
`the decisions could not be checked, send it again`. When the head moved, nothing is committed:
the document is read again outside the lock and the request runs again; after the third move it is
refused with `the decisions changed three times while this request ran, send it again`. Before
reading again, Keeper checks the original writer session under the request lock. A lost or
replaced writer returns 503 before another fetch. Keeper refuses an unreadable head like an
unreadable origin. Dry runs and writes that do not use the document skip the head check.
A refusal rolls back the batch's changes. Keeper still commits the record of an oversight refusal
within the cap on refusals. A row that lands
between this question and the commit itself is still not seen. A failed early read is not kept: the
verb tries once more when it needs the document, which is then under the lock. Requests never share
a document. Keep a batch to at most 20 ops; its author cuts a larger one before sending it (the
Keeper itself refuses only above 500).

## Merge refresh readback

Keeper uses `plangraph keeper-policy refresh-merged-default-ref` to fetch
the configured remote branch before indexing a repository. The daemon
refreshes all default refs first, with Plangraph first and aliases sharing
one result. The fetch phase is capped at 45 seconds. Each fetch uses at most
20 seconds, with time apportioned across remaining repositories and unspent
time carried forward. Indexing and candidate evidence use bounded windows
afterward. A default-ref failure or an exhausted index deadline skips that
repository while Keeper publishes the verified indexes for its peers.

GitHub repository identity is compared without regard to case when verifying
merge associations. Branch names and immutable commit identities must still match.

The Keeper journal records `merged_default_ref_refreshed` or
`merged_default_ref_refresh_failed` with the project, Git exit code and
bounded, scrubbed failure stderr. `scan_remaining_ms` is the caller's
sampled allowance at dispatch. `fetch_budget_ms` is the effective allowance
after applying the fetch ceiling.
`setup_ms`, `git_ms` and `elapsed_ms` time request setup, the bounded
subprocess call and the total within the Rust policy. Rows with the same
`fetch_pid` in one invocation can represent aliases of the same fetch.
A failed fetch leaves that repository unavailable to the close pass. Items
whose own or explicitly named repository failed retain the per-project refusal.

The `deploy_snapshot_ms` counter measures repository deployment history and
diff work. The `merge_refresh_release_snapshot` record reports the duration
of the fleet receipt read and coverage indexing, including unavailable hosts.
When one train part adds a binary entry point and another edits it, the
snapshot combines their `Deploy:` hosts under one key: `bin:<folder>` for
`src/main.rs` and the file's path for a `src/bin` file, so packages that share a
file name keep their own hosts. The compatibility close path sends each part's
changed paths and declared hosts to `plangraph keeper-policy deploy-part-hosts`
and uses the same scope.

Keeper parses GO rows with the installed Rust `plangraph` binary at
`~/.local/bin/plangraph`. Service deployments can set `PG_KEEPER_POLICY_BIN`
to another absolute installation path. An unavailable parser leaves the row
without a verifiable GO statement.
The same installed binary evaluates host-sync deployment proofs. An explicit
`Deploy-Hosts` list stays authoritative when a host has not reported. With no
explicit list, Keeper uses the reporting hosts.
The hosted and local affected-test runners supply the checkout-built Keeper
policy binary through `PG_KEEPER_POLICY_BIN`.

### Local check evidence

Attach a completed spawner check with `pg evidence KEY --kind local --commit SHA
--host HOST --run RUN_ID`. Keeper reads the run from its trusted spawner record
directory and verifies the item, commit, host, successful check steps and spawner
output fingerprint. The evidence records the run coordinates. The local evidence
integration test clears the executable search path and uses `PG_KEEPER_POLICY_BIN`
to exercise the Python entry point with the checkout-built policy binary.

A run of `plangraph ci writer-gates` is no such evidence: it gates a writer's head on
its own host and writes nothing to Keeper; see [Writer gates](ci-gate.md#writer-gates).

For a production readback, save the queries and their exact UTC bounds.
Collect the preceding six hours of unit receipts before the approved restart.
After restart, collect six hours of Keeper records and unit receipts during
normal work. Run the unit query with each window's bounds.

```sh
journalctl --user --utc -o json --since "$FROM_UTC" --until "$UNTIL_UTC" \
  -u pg-merge-close.service -u pg-merge-close-continue.service
journalctl --user --utc -o json --since "$FROM_UTC" --until "$UNTIL_UTC" \
  -u plangraph-keeper.service --grep '^(keeper: )?merge_index_refresh '
journalctl --user --utc -o json --since "$FROM_UTC" --until "$UNTIL_UTC" \
  -u plangraph-keeper.service --grep '"event":"merged_default_ref_(refreshed|refresh_failed)"'
```

Keep timestamps, output receipts, sample counts, workload, concurrent
rollouts and omissions. Deduplicate by Keeper invocation ID and generation.
On the native daemon, `deploy_snapshot_attempts`, `landing_warm_attempts`
and `open_lanes_attempts` count repository batches with deliveries. The deploy
batch reuses unchanged proofs and shares pinned ancestry, commit messages
and tree comparisons across candidate proofs. Explicit merge revisions and
uncertain topology still use the existing verifier under a shared short
deadline. Deferred proofs stay unavailable until a successful refresh.

The lane batch reads one ref listing and warms hosted lane checks by branch
and tip. Frozen close still checks the relevant lanes. `batch-merged-prs`
batches cold commit associations by repository and target branch. The
generation shares the exact landing and CI results, including misses.
Subsequent generations can reuse verified landing records. Forge batch time
is included in `landing_warm` and `merged_pr_for`. [GitHub commit associations](https://docs.github.com/en/graphql/reference/commits)
The same query returns when each pull request was opened and marked ready for review for the collector's time-to-merge calculation. Keeper records omit these times.
Telemetry setup uses the same forge repository identity to resolve the checkout origin before repairing a rename.

Each generation reads fleet receipts after warming the repositories. Every
candidate uses the resulting coverage from the published index. Keeper
logs missing or invalid receipts and holds the items that require them.
Match unit waits to generation intervals using the terminal timestamp minus
`elapsed_ms` for the start. Treat ambiguous or missing matches as
unclassified. Compare terminal passes, pending streaks and service failures by
reason with the baseline. Report separate sample counts, stage shares and
attempt counts for successful generations and slow generations
(`budget_exceeded` or confidently matched to a pending unit pass). Report the
nested forge counters separately and leave the residual unclassified. For
concurrent generations, use summed top-level work to calculate stage shares
and elapsed wall time to compare against the budget. Residual excludes the
union of measured stage intervals. To bound a stage's wall coverage from
below, subtract residual and the summed work of all other top-level stages
from elapsed wall time, with a floor of zero. Nested forge counters do not
enter this calculation. Name a dominant stage only when one top-level stage
accounts for at least half the comparison total across the slow group. With no slow samples,
incomplete coverage, a tie or no dominant stage, report the readback as
inconclusive.

The local review-evidence fixture uses the shared Rust PostgreSQL test setup.
The temporary database stays available while the fixture verifies Keeper's
review gate.

## Spec gate on claims

The native Keeper daemon asks, for each claim of an open lane, whether the
item's spec packet is on the project's main. Set `repos.<project>.spec_gate` in
the `--config` file of the daemon to `refuse` to refuse such a claim; the default
`notice` records it. The daemon also serves `POST /v1/spec_gate` for a claim to
write a spec and for the report. See
[the spec gate](spec-tools.md#require-a-spec-on-main-before-a-claim).

## Read-only Keeper merge refresh

On the Keeper controller, run from the checkout whose Python package matches
the policy binary. Load the daemon's PostgreSQL and forge environment when
the Keeper config relies on those variables. Include `PG_DSN`, `PG_SCHEMA`,
`PG_KEEPER_BACKEND`, and `PG_LANDING_HOSTS` when the unit sets them.

```sh
export PYTHONPATH=src
plangraph keeper-policy merge-refresh --dry-run --project plangraph
```

`--store` takes a local Keeper JSON config with mode 0600 and defaults to the
path shown. `--python` selects the running daemon's interpreter and shared
library, including the site-packages of a virtual environment. It takes
precedence over `PG_KEEPER_PYTHON`. The default when neither is supplied is
`/usr/bin/python3`.

The command runs a cold generation through the daemon's refresh builder.
It fetches into disposable Git repositories that read the registered
repositories' existing objects. It leaves source refs, the running Keeper's
refresh state, and the PostgreSQL store untouched. Candidate reads and close
previews use committed read-only transactions. Preview pages use the same
close policy with applying disabled. The project selects the output items
and the refresh indexes the configured repositories, including repositories
where an item from that project may have landed.

Add `--since "$CURSOR"` to warm and preview only active keys named by
`Plan-Item` trailers introduced after that first-parent cursor on the
project's default ref. Pass a full commit ID. Repeat
`--since "repository=$OTHER_CURSOR"` to include deliveries from another
registered repository. Supply known unresolved keys with repeated
`--retry-key KEY` flags. The preview reports each selected interval and
rejects a cursor outside the retained first-parent history or a selected tip
that differs from the completed index. Existing peer indexes still
participate in historical proof and repository ambiguity checks. Use
`--full` for a separate full diagnostic run outside the usual 180-second
generation budget.

Add `--cursor-state "$HOME/.local/state/plangraph/merge-preview.json"` to
save preview progress locally. On the first run, supply a `--since` seed for
each repository to track. Subsequent runs can use the state file alone with
the same Keeper config. The state advances atomically after the selected
tips are verified and all preview pages finish. Concurrent previews cannot
overwrite a newer state. Since a preview applies no closes, its active
keys stay in the retry set until Keeper reports them inactive. This option
writes only local cursor state. A preview without it leaves no persistent
state.

`plangraph keeper-policy merge-scope` reads JSON planning facts from stdin.
Supply `repo`, `reference`, `cursor`, and `active_keys`. An optional
`unresolved` list carries retry keys. The command returns the pinned
`tip`, original `cursor`, and scoped `keys` without changing Git or Keeper.

The report prints the refresh outcome, elapsed and budget seconds, then one
line per journal stage. The stage seconds sum worker time and may overlap.
Each `would_close` line names a PR, its merge commit, and the eligible item
keys. A PR value of `none` identifies a verified direct landing. Each
`disposition` line is JSON and gives the key, disposition and gate, with
Keeper's reason where available. A refusal's `pinned_index` association
identifies candidate landings and can name multiple repositories. A null PR
on a refusal means its PR could not be determined. A failed or over-budget
generation exits 1 and reports `within_budget=false`. A completed `--full`
diagnostic reports whether the same run would have fit 180 seconds. Python
import and scan failures include the reason and traceback on stderr, with
credential-shaped text redacted.

## Scheduled Keeper merge close

The Keeper service starts through `plangraph keeper-policy serve-merge-refresh`.
Update direct-Python unit overrides to use this launcher and retain the existing
PostgreSQL, forge and `PG_LANDING_HOSTS` settings. Set `PG_KEEPER_PYTHON` for a
virtualenv or select it with `--python`. Its Python major.minor must match the
runtime linked into the launcher. `serve-merge-refresh` and `merge-refresh`
query the selected Python's version in a subprocess. On a mismatch, both exit
before embedded startup and print
`python_version_mismatch linked=<major.minor> keeper=<major.minor>` on stderr.
The deploy smoke requires `keeper: native merge refresh installed` in the journal
for the restarted invocation. Verify that record before comparing scan counts.
For landing-train job list reuse, see the [GitHub answer store](land-queue.md#state).

`pg-merge-close.service` calls `plangraph merge-close --keeper-scope` with the Keeper system credential. A scheduled apply looks at pages for 90 seconds, stores the last key beside the cursor state and goes on there in the next pass; the report counts closed, refused and not yet looked at. A refusal for an open dependency, a missing pull request or a spec-only landing is skipped while its Keeper row and dependency states are unchanged, and evaluated again after six hours.
Its apply waits out [a merge index refresh](keeper/merged-close.md#scheduled-close-during-a-refresh)
and records [installation watch](keeper/merged-close.md#installation-watches)
evidence on the controller. The watch stays pending until the authoritative
Stage 2d landing result, revision-pinned deployment scope and controller-owned
receipt transport are available.
After a history rewrite, see
[commit ids after a history rewrite](keeper/merged-close.md#commit-ids-after-a-history-rewrite).
It warms the range, selects candidates and prepares their Git evidence on a
committed reader. The existing Store transaction borrows the writer connection
for current-item, pinned-ref and review checks and writes. It reuses the merge
proof and cited Git parts for that pinned item. The watched
`reconcile-merged --dry-run` computes the report outside the writer lock and
takes the lock briefly to record the alert observation.

`pg-merge-close` and `pg-reconcile-merged` skip a scheduled pass when the Keeper
says that a refresh or another close pass is running: `scan: "running"`, the
scoped reason `merge close pass already running` or HTTP 409
`merge_index_running`. A refresh still running at the end of the preflight wait is counted at once.
A refused request is retried once after 30 seconds (`PG_MERGE_CLOSE_BUSY_WAIT_SECS`) if the 400 s
budget has room. A skipped pass exits 0 with a `skip:` line and counts in
`skipped-passes` in the unit's state directory. The third skip in a row exits 1;
a completed pass starts the count over. Both commands measure that room from the
start of their own pass. A timed-out proposal request of
`reconcile-merged` is skipped the same way, because it applies nothing. A timed-out scoped close
fails at once: its apply may have committed, and the next tick reconciles from
the durable cursors. Every other error fails at once. A hand run has no state
directory and counts nothing. A `merge-close --keeper-scope --dry-run` leaves the
count as it is; against a busy Keeper it exits 1. A first scoped pass without a cursor state file
bootstraps from Keeper evidence, in a dry run too.

The shipped Keeper service sets `MALLOC_ARENA_MAX=2` to limit memory growth from
allocator fragmentation across its threads.
Native Keeper `request_timing` reports signed `rss_delta_kib` when both process RSS
samples are available. Other daemon work affects this process-wide metric. The
[scheduled close fixture](evidence/keeper-scheduled-close-memory.md) isolates the pass.
A first scheduled pass reads verified merge-close evidence from Keeper and
takes the newest recorded merge on each repository's first-parent history.
The pass also revisits earlier pending deliveries and initializes repositories
without a recorded merge from the verified scan.
A complete apply advances the private state directory's cursors only for
repositories whose pinned indexes were evaluated. A repo without a verified
pin or warmed index stays eligible for bootstrap on the next scheduled pass.
Applying reports expose initial seeds in `seeded_from` and retain evaluated
pending keys. The journal reports partial deliveries as `merged-part`.

Throughput uses the same bounded forge reader for first-parent commits on main.
The ledger keeps the original PR head and landed commit separately. Single-parent
attribution requires a forge-proved single-commit PR. The collector distinguishes
redirects, access errors, deadlines and invalid answers while requiring the exact repository.

`plangraph pull-requests [--json] [--out PATH]` lists every open pull request with the one reason it waits for, and
`plangraph-pull-requests.timer` writes that list every two minutes. It changes no Keeper state; see the
[spec](specs/WEB-DATA-PULL-REQUESTS-WAIT-REASON.md).

Keeper counts a landing for an item when a contributing commit carries the item's
own `Plan-Item` trailer and changes a path outside `docs/specs/`, `changelog.d/` and
the direct `.map` files in `docs-map.d/`. A deletion qualifies. In a merged PR,
Keeper reads the contributing commits introduced by the landing against their first
parents and excludes merge commits, including merges from main. A squash or direct
landing contributes its own diff. The watched report uses this same evidence.
Keeper reports `spec_only_landing` when it can verify the landing and finds no
qualifying contribution. It reports `landing_net_diff_without_item_change` when
the merged diff no longer holds a file or changed line of the item's commit, as
after a revert inside the pull request. Unavailable Git evidence has its own
refusal, `landing_diff_unavailable`, also when another landing of the item reads.
Router close applies the same rule to trailer-derived witnesses. A GO can
independently prove a merged pull request by binding the item and reviewed head.

### What the scheduled pass closes

Done means merged. `plangraph merge-close --keeper-scope` closes an open, claimed
or in-review item when a commit with its whole `Plan-Item` trailer is on the
pinned default branch. No decision row is needed. The delivery, review, check and
reviewed-head rules apply to each item, and the close releases its claim and
lease. A missing or unhealthy deployment does not hold the item open: the close
records it as a duty, which `plangraph merge-close --undeployed --json` lists.
When the host registry or the deploy manifest cannot be read, the duty has the
host and unit `unresolved`, and the next apply pass classifies it again.
A Keeper whose database has no duty tables yet keeps the deployment gate, so that
no duty is lost.

These items stay open, each with its reason:

- A commit with `Plan-Item-Part` is reported as `merged-part`.
- A sensitive item is listed for a router close.
- An item that depends on an item that is not done is listed as
  `open_dependency`. A dependency that closes earlier in the same pass no longer
  counts. A dependant whose key sorts before its dependency closes in the next
  pass.
- An item whose evidence cannot be read is listed with what was unreadable.
- A repository whose open pull request list cannot be read (a listed head that no
  fetched ref holds, a failed head fetch or list) keeps open only the items whose
  landing or parts it holds. The reason names the pull request, the listed head
  and the commit of `refs/pull/N/head`. A head that any fetched ref holds counts
  as read. A repository whose history cannot be read keeps refusing every item
  that names it.
- An item that names a `Merge-Repo` revision which is not verified on the
  default branch is listed as `merge_repo_revision_unverified`.
- A reviewed item without a review of the landed head is listed, unless
  `PG_MERGE_CLOSE_REQUIRE_SEATS` waives it.

The older per-project route, `plangraph merge-close --scheduled --state PATH`,
keeps the deployment gate.

### Check the list, then lift the marker

While `~/.config/plangraph/merge-close.off` stands on the Keeper host, the
scheduled apply closes nothing and host sync holds both merge-close timers. The
dry run still works and says in one line that the marker stands. It writes
nothing. Its standard output holds the keys an apply would close, one per line;
the reasons, the duties an apply would record and the counts go to standard
error. When a repository scan failed, the dry run exits 1: the list is incomplete.

```sh
plangraph merge-close --keeper-scope --dry-run >would-close.txt 2>reasons.txt
LC_ALL=C sort -u expected-keys.txt | diff - would-close.txt
```

`expected-keys.txt` is the overseer's own list of merged items, one qualified key
per line. Explain every difference from `reasons.txt` before going on. When the
lists agree, the overseer has the marker removed, runs host sync to restore the
timers, and compares the `closed` rows of the first apply with `would-close.txt`.
An item merged between the two runs appears only in the apply.

The oversight check `merge.open-overdue` raises one line per key that is still
open, claimed or in review 2 hours after its whole `Plan-Item` reached main; the
lines of one run reach a role as [one message](operations/oversight-inbox.md). A
commit that only adds a spec, a changelog fragment or a map line starts no clock.
It reads the `watch.json` of `pg-reconcile-merged` and the Keeper snapshot. It
reports the source as unreadable when the file is missing, more than 3 hours old
or lacks evidence for a key, or when the Keeper does not answer. A file more than
3 hours old raises no line.

### Named merge-close pass

Run `plangraph merge-close --dry-run --key project:ITEM --key project:OTHER` to
preview those items. Repeat the command with `--apply` to apply the usual
Keeper close policy. Supply exactly one mode. Repeated keys are evaluated once,
and output follows first appearance. Each row names the key and its action or
refusal reason. Use the current qualified key for rehomed items.

The Keeper host checks its service user's `~/.config/plangraph/merge-close.off`
before reading candidates. While the marker exists, add `--decision D-NNNN` to
both modes. Keeper reads the configured protected decision record and requires
that its `Closes:` tokens include every requested key. Keeper checks the marker
and grant again at apply transaction entry. The marker stays in place.

The named pass uses a fresh index and exact-key candidate and pending-reason
reads. Each accepted close commits its own evidence. A retry reports a completed
key as ineligible. Named passes leave the scheduler's cursor and watcher state
alone. Keeper records the request, mode, decision, elapsed time and outcome
in a `merge_close_named` journal entry.

The deployment scan lists a missing or stopped feeder unit as deployment pending,
with or without `feeder.off`: the marker stops live starts, not the timer. The
pairs it lists are the ones [the deploy gate](keeper-deploy-gate.md) still misses.
The scheduled pass closes the item anyway and records the duty, and `reconcile-merged`
lists the row under `deployment_pending`, not among its refusals.
A hold that a decision row records in its
`Deploy-Hold:` field has [its own form](keeper-deploy-gate.md#decision-holds) and leaves this
scan unchanged.

Run `plangraph merge-close --keeper-scope --full` to rebuild the historical
index, apply eligible items, and repair rewritten cursors. The full
generation runs outside the usual 180-second budget. A full apply retains
pending keys even when an explicit revision hint or an early refusal leaves
them without a repository index entry.

For a read-only controller check use `plangraph merge-close --keeper-scope
--dry-run`. Only previews accept `--since` with a registered name and full
commit ID joined by an equals sign. Keeper fetches
the preview into disposable refs. The command prints the keys an apply would
close on standard output, and refusal reasons, duties and counts on standard
error. The journal records its refresh stages. Preview calls leave the cursor
and item state untouched.

On a controller still using `merge-close --scheduled`, the continuation waits
up to 420 seconds for the shared state lock and reads the pending streak after
it acquires the lock. The scheduled process waits up to 150 seconds by default.
A scan that is still running can continue within Keeper's 180-second budget.
Both scheduled modes refresh the default refs before warming candidate
evidence. After repository warming, Keeper uses a reserved window for one
concurrent fleet receipt read and index publication.

The journal's `refresh_ready` and `refresh_pending` lines name the close or
refresh step and show the scan or wait budget. On a failed generation,
`generation` joins the CLI refusal to Keeper's `merge_index_refresh` record
with elapsed time by stage. A failed refresh exits nonzero.

After deploying the client and restarting Keeper through `serve-merge-refresh`,
run this once on the controller with the unit's Keeper credentials and state
directory, during a window when the scheduled unit is idle. With the default
state directory, the command is

```sh
PG_MERGE_CLOSE_REFRESH_WAIT_SECS=210 plangraph merge-close --scheduled \
  --state "${XDG_STATE_HOME:-$HOME/.local/state}/pg-merge-close/pending.json"
```

Check for a `closed` row or a nonzero exit with the Keeper's refresh failure
reason. If the scan is healthy but no item qualifies, the report lists the
remaining dispositions. Compare the installed unit's `ExecStart` with the
scoped service definition above when the controller still invokes `--scheduled`.

### Named merge close and deployment duties

A named close with a recorded grant evaluates each exact key on the pinned
default branch. Review, checks and per-item delivery evidence still apply.
Preview the approved list using `plangraph merge-close --dry-run --key PROJECT:ITEM
--decision D-NNNN`. Repeat `--key` for each approved key. Use `--apply` with the
same grant and key list after the overseer approves the report and verifies the
reaper dependency requirements.

`plangraph merge-close --undeployed --json` returns known outstanding
`project`, `key`, `host` and `unit` pairs visible to the authenticated caller.
Use `--project`, `--host` and `--unit` to narrow the report. The response includes
a distinct item count, a pair count and a holds list. Historical unknowns and
work classified as nothing to deploy are absent from the outstanding pairs.

The native Keeper reads the preceding schema during deployment rollout. The
deployment-duty endpoint becomes available once the protected migration
installs its projection. A follow-up pull request will require the migrated
schema in the Keeper unit after the live migration.
The [native migration rehearsal](keeper-postgres.md#native-deployment-schema)
verifies a backup and isolated restore on the authorized copy before reporting
the named close and readiness preview.

On Unix, `plangraph keeper --as ROLE show KEY` displays a completed item's
deployment disposition. The same launcher uses explicit deployed edges in
offline ready, blocked, critical, alerts and digest reads. For local administration,
`plangraph keeper-policy client --config FILE admin export DIR` and the
corresponding `admin import` preserve deployed edges in YAML.

The scheduled close leaves an item on an installation watch alone until its newest install
receipt is `installed` or `no_install`, then closes it with an `install_proof`; an unreadable
controller holds the last good keys. See [Close on the watch](keeper/merged-close.md#close-on-the-watch).

A close on an install proof whose watch fails later gets one `install_fault` audit row from the
scheduled pass, listed as `install_faults` until an open regression item answers it; the Keeper
files no incident. See [A watch that fails after the close](keeper/merged-close.md#a-watch-that-fails-after-the-close).

## Feeder start budget

`serve-merge-refresh` also serves `/v1/feeder_backoff`, the shared count of
feeder starts per item. Its records are Keeper journal events of the frozen
`apply_revoked` ledger type, keyed to the item and tagged in the payload as
`kind` `feeder_reserved`, `feeder_dispatched`, `feeder_settled`, `feeder_stopped`
or `feeder_released`. The count therefore holds across hosts, restarts, released
claims and item epochs. It needs no schema change, and the offline `admin verify`
command accepts the records. A journal event whose type is itself `feeder_*` is
an unreleased form: a request that would read it is refused and names the type.

- An item gets at most two starts in any rolling hour. An attempt settled as
  `capacity` uses no start.
- Failed starts in a row delay the next one by 10, 30 and 90 minutes, measured
  from the recorded outcome. The third stops the item and appends one
  `incident_appended` event to it, also when the item is done or cancelled by
  then. A success resets the streak.
- A changed item definition (title, description, done criteria, dependencies or
  card) or a new revision of its spec packet on the project's main ref opens a new
  streak. The starts of the last hour still count.
- A reservation without a recorded outcome holds the item as
  `feeder_attempt_unresolved`.
- The spec packets are read by their three file names. Each project repository's
  ref is resolved to one commit, every file is read from that commit with
  `git cat-file --batch-check`, and all of a request's reads share one deadline of
  5 seconds. A reservation records the digest with its commit; only the digest is
  compared, so a moved ref with the same files releases nothing.
- A read of the projection holds the items of a repository that gave no answer as
  `feeder_spec_unavailable` (held, spec not readable), shows their history under
  the last packet a reservation read, and answers the other projects. A `reserve`,
  `release` of a stop or `settle` that needs that repository fails.

`GET /v1/feeder_backoff?fmt=json&project=plangraph` is read-only. It returns the
limits and, per unfinished item with history, the count, streak, stop identity,
next eligible time and unresolved attempts.

`POST /v1/feeder_backoff` takes `op` `reserve`, `dispatch`, `settle` or
`release`. `reserve` and `dispatch` come from the `l1` or `worker` principal that
holds the claims, and `dispatch` names every member of the reservation. `settle`
comes from the principal that reserved the attempt, also after its claim is gone.
`success` needs a dispatch. An `abandoned` settlement may be `capacity` or
`failure`: the feeder decides from its stored state, and without a stored state it
is `capacity`. `reserve` and `dispatch` refuse control characters and backslashes
in `attempt`, `host` and `status`.
`release` comes from the router. It names `key`, a decision `reference` and
either the current `stop`, or an unresolved `attempt` with `proof` that it started
nothing and an item that is no longer claimed:

```json
{"op":"release","key":"plangraph:EXAMPLE","stop":"<stop from the read>","reference":"D-1"}
```

## Decision row read for feeder live starts

The feeder trial reads the item's card risk tags through authenticated
`GET /v1/show?fmt=json&pick_card=1&key=PROJECT:ITEM`.

`plangraph feed decision-row D-<number>` prints one active decision cell or the
reason it cannot grant a start. It reads the explicit log or the
[configured decision source](decision-record.md). A missing, ambiguous, withdrawn
or unreadable decision holds the writer. See [live starts](writer-feeder.md#live-starts).

## Split-review receipt read-back

The Rust merge-refresh service accepts a `part_review_reconciliation` config
object with `dispatcher` and `proof_root`. Use a project-scoped spawner
principal and a private absolute proof directory owned by the service account.
The service registers the part-credit endpoints when this configuration is present.
The split supervisor uses the configured `PG_PART_REVIEW_PROOF_ROOT`,
`PG_URL` and `PG_TOKEN_FILE` to bind the round and send its immutable requests.
Provision the same protected proof directory for the supervisor and the
service before enabling delivery.

Use `plangraph keeper-outbox part-credit URL BUNDLE_DIR --dry-run` to validate
request structure. Live delivery requires the matching full and compact
generation files. Retrying the same bundle preserves its per-item delivery
identities. Use an independently authenticated all-project principal to post
a bounded project window to `/v1/part_review_receipts` after restarting the
client. Match the event and stored receipt to the exact item, epoch, round,
head and source run IDs before recording the canary.

The outbox delivers each item independently and returns the persisted receipt
on exact replay. Retryable delivery failures remain pending for their item.
The native service also accepts `--ready-file PATH` and writes the bound host
and port after its authenticated routes are installed. Bind port zero to
let the operating system allocate a fixture port without a handoff race.

## Claim heartbeat

Batch claims and renewals accept l1 or worker logins. Keeper can also issue grants to a spawner for a run when issuance is enabled. The native batch watcher renews and returns its own grants using the acquiring run and epoch from the saved admission. The current claimant or a router may return the current epoch under the normal Keeper checks.
Set `PG_CLAIM_RUN_ID` to the acquiring run ID for an explicit [run-bound spawner lease request](contract/keeper-contract-v1-routes.md). The native client and `plangraph keeper --as ROLE` forward it on lease writes.
Lease writes carrying the run ID require the native client. Reads can still use the compatibility client when the configured Python lacks a compatible shared library.
The native batch watcher keeps the admission while the saved run and epoch are in review.

`plangraph claim-heartbeat --once` renews the claims that the Keeper shows under the principal of
`PG_URL` and `PG_TOKEN_FILE` in the projects of its allowlist, and only those with proof of life: a running or queued spawner run
that is not stale and not a mirror of another host's run, or a writer session of this host with a
live process, a live roster entry or a `working` job state from the last 45 minutes. An open pull
request or a branch alone is no proof. A lapsed claim is never taken again.

`PLANGRAPH_CLAIM_HEARTBEAT_CONFIG` names a TOML file whose `[projects]` table maps each Keeper
project the profile renews to its forge `owner/repo`:

```toml
[projects]
plangraph = "example/plangraph"
```

Without that file or with an empty table the command renews nothing and exits 1.

The command prints one JSON report with the time, the principal and each held key, epoch and
outcome: `renewed`, `inactive`, `unproven` (a source could not be read), `lapsed`, a Keeper refusal
code, `unknown` (the renewal got no usable reply) or `unattempted`. Renewals go in groups of 200.
The exit status is 1 when a source or a whole renewal call failed.

`plangraph-claim-heartbeat@.timer` (one instance per profile) runs it every 45 minutes with
`~/.config/plangraph/claim-heartbeat/PROFILE.env`, which sets `PG_URL`, `PG_TOKEN_FILE` and
`PLANGRAPH_CLAIM_HEARTBEAT_CONFIG`. Writer sessions are read from the host the unit
runs on. The separate [renewed-claim watchdog](keeper/crit-path-stall.md#renewed-claims) follows bounded scan pages and reports idle epochs in shadow mode by default. No heartbeat instance is enabled by host sync.

## A stopped Keeper

`plangraph-keeper.service` has `Restart=always`, so the Keeper starts again after
any exit that nobody ordered; `systemctl --user stop` still stops it. On SIGTERM
or SIGINT it writes one line to the journal before it shuts down:
`keeper: SIGTERM from pid N uid N: PROGRAM`, with the sender's program name and never
its arguments. Read it with
`journalctl --user -u plangraph-keeper.service`. `host-sync` waits up to 45 seconds
for the Keeper to answer before `keeper-whoami` fails a rollout.

While the Keeper cannot be read, `plangraph land-queue tick` queues no pull request and names the
source `keeper-items` ([land queue](land-queue.md)).
