# Plan metadata audit (PG-AUDIT-META, D-1012/D-1013)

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

## Missing metadata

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

## Stale claims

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

## `pg audit-meta --skeleton DIR`

The verb only returns data; the CLI writes the files. One `<project>.BATCH.yaml` per project **that has findings** (silent projects write nothing), plus its sibling note, and the directory is created if missing; the written paths go to stderr so stdout stays the text (or `--json`, which still writes the files). The YAML is `docs/BATCH.md` shape (`batch: audit-meta-<project>`, `principal: router`, `source: <project>.BATCH.md`, `source_sha256`, `ops:`), and `source_sha256` is computed over the note's bytes as they are written, so `python3 tools/apply_batch.py DIR/P.BATCH.yaml
--dry-run` (validation and digest check, no HTTP) accepts it — which the tests prove by importing `tools/apply_batch.py`.
Project names are made filesystem-safe (`[^A-Za-z0-9._-]` → `_`).

Exactly one `op: edit` per item, listing only the missing fields, each value an empty string: `apply_batch`'s validator accepts `""` (checked), so the stub parses as-is and the emptiness is the point — nothing here proposes a value. Two YAML comments precede each op: the item's `key | title | state` + the missing fields, and its current `description=… | estimate_h=… | done_criteria=… | owner=…`. The note file explains all of that and two caveats: `principal: router` is a placeholder (an applier needs a router token of that name; an l1 has no batch door and edits with `pg define --edit`), and an item listed as `state claimed` cannot be edited until it is released, because `edit_definition` only accepts `open` items.
