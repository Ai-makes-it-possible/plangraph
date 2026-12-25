# Writer feeder

The shipped `deploy/systemd/pg-feeder.service` and `.timer` run
`plangraph feed --once --dry-run --record-shadow --live-facts` every two minutes after host setup.
The shipped unit starts no writer; see [live starts](#live-starts) for what a start needs.
The CLI does not install these example units. For hosts approved for live
operation, `KillMode=process` lets detached supervisors and writers outlive the
oneshot tick. Launches disable cross-host overflow so admission and writer caps
apply to the host that will execute them. The spawner can still queue/refuse if its
local checks are stricter than the feeder policy. The service runs from the main
repository checkout. It needs the
built Rust `plangraph` binary at `~/.local/bin/plangraph`, Python's existing
`plangraph.spawner.cli` and quota reader, and `curl` on PATH. When the selected
checkout contains `src/plangraph`, that source is prepended to the child module
path so an older editable installation cannot silently change adapter contracts;
additional caller module paths are preserved.

`--dry-run` prints one JSON decision without claiming work, spawning writers,
writing prompts or appending live events. `--record-shadow` persists the
shadow decision. Live ticks append one JSON line to
`~/.local/state/plangraph/feeder/events.jsonl`, including refusals and adapter
errors. Decisions are `idle`, `refused`, `would_spawn`, `pending` or `spawned`.
Each row lists admission refusals in check order in `refusals`. A tick that
starts a writer and then hits a capacity limit reports the final refusal list.
Routine admission refusals exit 0 so the timer stays healthy; adapter/envelope/
start errors before the first launch carry `error: true` and exit 2.
A ready item needs a specification, `docs/specs/<KEY>.md`, and a spec card with a nonempty write set. If any entry is blank or is not a string, the feeder reports the item as `no_spec` before claiming it.
When the feeder checks another live claim for overlap, it checks both its recorded files and its spec write set.
Write sets use repository-relative paths. The feeder collapses redundant slash and dot components, rejects parent components in specs, and treats invalid recorded paths as conflicting.
Each batch consumes one slot and one run's RAM. The next batch avoids all files
held by earlier batches in the tick. A dry run lists each batch, card and brief
under `would_start`. A live tick lists accepted launches under `started`.
Both lists report `slots` and the `stopped` reason. The feeder stops claiming
and starting launches after 60 seconds from service entry. A launch already
started can return a receipt through second 80. Compensation shares the time
through second 100 among held claims. If the launch receipt is unreadable and
time remains in the launch window, the feeder uses `plangraph-spawn ps --local`
to adopt a unique admission that names the status file reserved for that attempt. If the listing is
empty, unavailable or ambiguous, the result is unknown and the claims are kept; see
[one decision](#one-decision-and-what-is-read-before-each-start). A later refusal preserves the
successful decision and its earlier launches.
Set `PLANGRAPH_PYTHON` to choose the adapter interpreter. The default is `python3`.
There is no LLM in scheduling. Claims never update priority.

## Activity boundaries

The CLI crate exports `feeder::pick`, `admit`, `brief`, and `spawn`. The first
three functions are pure. `spawn` necessarily performs effects through the
`Launch` trait: claim, start, and on failure release using the returned claim
epoch. These boundaries can become Temporal activities without changing the
selection algorithm. Rust fixture tests exercise the trait without network or
external processes. `dispatch` makes dry-run stop before the first trait call.

Selection consumes keeper `/v1/ready?fmt=json&all=1&agent=1&project=plangraph`
and current spawner `ps` JSON. It never uses a cached keeper snapshot. The current
slice targets the plangraph repository; `--repo` requires an absolute checkout path and changes that path,
not the keeper project. The ready response's optional `needs_reconcile` and
`in_progress` arrays may contain item objects or key strings. The feeder excludes
these keys even if they also appear in `items`. Item context can also exclude
candidates with newer decisions, superseded premises or contracts, or merged
commits without open lanes. An old "untouched" timestamp alone does not
exclude work. Explicit `in_merge_batch`/`merge_batch` metadata also excludes it.
Non-open item states are excluded.
Any nonterminal spawner run excludes its identical `item_key`, regardless of role.
Known terminal states include `stalled`, `terminated_after_answer`, `timeout` and review `timed_out`; queued, unknown, and
waiting-for-merge-batch statuses remain active. Review/research runs do not block
other items by overlap or consume writer capacity.

Order is: explicit PR metadata (`pr`, `pr_url`, `pr_number`, `pull_request` or
`open_pr`), then `ci_fix`, kind `ci-fix`/`ci_fix`, or a key containing `CI-FIX`,
then descending numeric priority, then oldest RFC3339 `created_at`, then key.
Missing/invalid ages sort last. A PR waiting in a merge batch belongs in
`in_progress` or an active run; the feeder leaves it alone and considers other
work. Keeper reconciliation groups are authoritative; the feeder never edits
state or derives completion from a claim, an idle process, or a PR mention in prose.

Current keeper metadata uses its existing unknown-field fold. Creating an item
with `files`, `pr_url` or `ci_fix` preserves those fields as labeled `note` lines:

```json
{"note": "ci_fix: true\nfiles: [\"src/example.rs\"]\npr_url: https://example.invalid/pulls/123"}
```

The feeder decodes only these explicit labels (JSON for lists/booleans/numbers,
plain values for strings; `files: src/a.rs` is also a single named path).
No PR or file inference is made from prose. Later
note labels win; future top-level fields take precedence. Zero/empty PR values
and explicitly closed/merged PRs are not promoted; negative words such as `no`
and `none` do not promote, and `CI-FIX` must be separate hyphen-delimited key
components. Malformed candidate items are isolated in `skipped` with their key
and diagnostic so others can start. Malformed running-writer scope still refuses
the tick. The fixtures use this actual keeper wire shape.

Overlap is deliberately conservative: project plus the first hyphen-delimited
key component is a subsystem family (`plangraph:KEEPER-ONE` and
`plangraph:KEEPER-TWO` conflict). Families always conflict, even when files are
specified. Additionally, identical named repo-relative files or directory/child
paths conflict across families. Use canonical repo-relative paths with `/`
separators. Projects with hyphens retain their complete project prefix, and
repo-relative files in different projects do not conflict. The adapter obtains
running-writer scope through the live keeper `snapshot` API (which includes full
notes for claimed items). It does not use an on-disk snapshot. The reads that only
choose or count work take `max_age=60`; the inventory read stays without it while a
granted start waits for its run record, as a reconcile may then release a claim.
Errors refuse the tick. When a run lacks `item_key`, the adapter uses its card
`item_key`, then its feeder receipt if available. A writer still lacking identity
consumes one slot on its own host and has no inferred item/file overlap; it does
not refuse the whole tick or block selection on other hosts.
A host-local advisory lock covers live reads through spawn; concurrent non-dry
invocations refuse. Keeper claim conflict prevents two hosts launching one item.
The updated remote PS endpoint and privacy projection retain `item_key`, and
admission queue records carry their card identity, host, role and start time.
Deploy this compatibility fix on every queried host. Host-health diagnostic rows
without a run ID are not running writers and do not block selection; actual
anonymous writers consume their host slot. Remote scope uses observed run records;
unreachable-host diagnostics do not prove a writer exists.
Fleet-launch writers also consume a slot on their host and hold every plangraph
item key on their card. The feeder matches launcher records to spawner rows by
run ID and counts each run once. A recent working job record, an active Claude
roster entry or a live PID establishes liveness for sessions absent from ps.
Whole item-key tokens in fleet-session rows carry the same scope before the
launcher's session record appears.
An item-level claim refusal records its key/reason in `skipped` and tries the next
eligible item in the same tick, at most once per item. Authentication, unavailable
keeper/decisions, and start/compensation errors stop the tick. A lost claim response
stops immediately and is audited with its item key: without an acknowledged
owned epoch the feeder cannot safely issue a release. The claim lease bounds
that uncertainty; no further items are claimed in that tick. The item-refusal
loop is bounded to one attempt per ready key. This avoids a stale
head item monopolizing every timer tick without overriding the keeper guard.
A refusal of the spec gate (`needs_spec`, or `unknown` when main could not be read) is such a
refusal; its row keeps the text of the Keeper, so it names what is missing.

## Run records a tick reads

A tick reads the run records of its own computer itself. It gives the spawner's `ps` listing an
empty state folder, so that the listing answers for the other computers only: the listing of its own
records reads and prints every run ever made.

A record whose status releases its ownership (ended, and not `limited`, `needs_input` or
`orphaned`) holds no writer place, no item and no file. It is read once and then known by the inode,
size and both times of its file, stored in `~/.local/state/plangraph/feeder/ended-runs.json`. A
record that changes is read again, and so is an ended one that a launch receipt, an unsettled start,
a continuation or another computer's listing names. An absent or damaged index only means that every
record is read. A tick that records nothing (`--dry-run` without `--record-shadow`) does not write
the index, so the first tick after an install reads every record once.

Before a tick that may start a writer counts the places, it asks `pg-spawnd reconcile-supervisors`
for each record that says `running` and has no end, as the listing did: a run whose supervisor has
exited ends there. The program is `PLANGRAPH_LIFECYCLE_PUBLISHER`, else `pg-spawnd` on `PATH`, else
`~/.local/bin/pg-spawnd`.

Two readers of a tick still read every record: the landing backlog (`plangraph land-train waiting`,
used when `landing_backlog_max` is set), and the listing that adopts a start whose receipt is
unreadable.

## Configuration and facts

The CLI reads the same `PG_URL` and `PG_TOKEN_FILE` as the keeper CLI, from the
process or `~/.config/plangraph/plangraph.env` (`PLANGRAPH_ENV_FILE` selects another
file). Use a dedicated feeder L1/worker principal token with access to plangraph;
the HTTP API authenticates the principal from that token. A dry tick with
`--record-shadow`, held ticks included, also accepts a `spawner` token with that
access and lists its batches; a live tick and a readback refuse it. A computer that starts writers
has [two logins](#two-logins). The feeder never mints tokens and never prints their contents. HTTP
headers travel to curl on stdin.

`--policy PATH` defaults to `deploy/feeder/policy.toml`. Defaults are 3 writers on
`coding-vm`, 5 on `dell-build`, 8 on `ws-build`, 2 on `tower-1`,
4 GB available RAM per additional run, a 10 GB disk floor,
and provider quota strictly above 10%. Byte units are decimal. Existing writers
started before the sample are already reflected in free RAM. Reserve one run's
estimate for the next launch, plus a full estimate for each local writer whose
start is at/after the sample (or unknown). This prevents repeated two-minute ticks
from reusing a pre-launch measurement to over-admit.
Unknown hosts refuse. The facts host must be the spawner's configured host name.
Policy lookup tries that full name, then the computer's id, then the first DNS
label ([computer names](#one-name-per-computer)). Keep private full-name overrides
in a local policy file. Counting uses the same case-insensitive DNS/alias identity
as admission. Registry IDs/aliases from `~/.config/plangraph/hosts.json` and optional
policy `[host_aliases]` mappings resolve host names; explicit policy aliases win.
A facts host inconsistent with registry `self` or `PLANGRAPH_HOST_NAME` refuses;
active writers with no host refuse instead of silently counting zero.

`--live-facts` samples available memory, one-minute load, and free disk on the
run-state and existing Cargo target filesystems. Linux and WSL count host CPUs
from `/proc/stat`, independent of service affinity and CPU quota. The identity
comes from `PLANGRAPH_HOST_NAME` or the host registry.

On WSL, Windows free physical memory above its floor caps `MemAvailable`. The
15-second probe prefers PowerShell in `PATH` and falls back to the stock
executable under `/mnt/c/Windows/System32`. Either executable uses the newest
listening socket in `/run/WSL` when `WSL_INTEROP` is absent. A failed probe emits `windows_ram_live_probe` and uses
WSL memory above its normal floor. Fresh cached Windows RAM stays visible in readback.

Live hosts admit by free RAM above `ram_floor_bytes`, divided by
`ram_per_run_bytes` to measure `slots_by_ram`. The host profile's
`writer_places` or `max_writers` caps the resulting writer limit, with the
feeder's configured limit as the fallback. Low work disk or a build queue with
at least one waiting writer per pool slot pauses new writers. Active builds
consume pool slots. Parked writers count toward the queue while their run
is still active and their writer place has been released for the build lease.
The native writer supervisor publishes the affected build host and the start
of the wait during backoff, then clears the wait before retrying.
The decision records the queue depth and limit, writer ceiling and the
binding `no_writer_place` reason.
CPU pressure above `cpu_pressure_max_percent` (50% by
default) refuses new writers and reports the measured `some avg300` and the threshold.
Facts files can supply `cpu_pressure_avg300`. Where the kernel has no
`/proc/pressure/cpu` file (only a missing file counts; an unreadable or malformed one
still belongs to a PSI kernel) and load1 is at or above the cpu count, the host gets
one new writer per tick (`load_paced`). If the load average is unreadable, the
RAM budget sets the slots. The decision records `psi`, `psi_unreadable` or
`load_fallback` as its CPU pressure source.
Every decision with an available sample, including an idle tick, records its capacity
line: host, cpus, `load1` (null when unavailable), running writers, free RAM, floor,
RAM per writer, `slots_by_ram`, `new_writers_allowed`, `load_paced`, `writer_limit`
(null for a host the policy does not list), disk and quota. It also records both
RAM views and the Windows reading's source on WSL.

The policy lists the hosts that run writers under `[max_writers]` (`coding-vm`,
`dell-build`, `ws-build`, `tower-1`). A host it does not list refuses as `unknown_host:<name>` under both
`--live-facts` and `--facts`; the live budget never writes a limit for it. Under
`--facts` the configured cap is the limit.

`--facts PATH` defaults to `~/.config/plangraph/feeder-facts.json` when live facts
are disabled. Supply current
host measurements through your host facts collector at least every two minutes
(write by atomic replacement):

```json
{
  "host": "dell-build",
  "free_ram_bytes": 12000000000,
  "free_disk_bytes": 30000000000,
  "quota_remaining_percent": 75.0,
  "observed_at": 1794700000
}
```

Replace `observed_at` with the current Unix seconds, not the example timestamp.
Facts older than 300 seconds, future timestamps, missing measurements, or malformed
JSON refuse. Runtime overwrites `now`, `running_writers` and `kill_switch` from
the actual clock, live runs and `~/.config/plangraph/feeder.off`. The feeder checks
the marker before reconciling receipts. A present marker or a filesystem error
checking it stops admission and preserves pending receipts and their claim epochs.
While the marker is present, a tick that fails to gather its required facts still
refuses with `kill_switch` and exits 0, with the error in `detail`. Capacity uses active writers on
the facts host. Overlap and duplicate detection use all runs.

Quota prefers the existing read-only
`plangraph.routing_support.quota_snapshots.fetch_snapshot_rows` reader, including
`QUOTA_SNAPSHOT_DB` and its gateway configuration discovery. Latest codex
account/window observations are combined by the lowest remaining window per
account, then the best account. Numeric/ISO timestamps, `remainingPct`,
`provider:connection` identities and bool/numeric/string exhaustion flags match the
existing reader's formats. Reader observations older than `quota_max_age_seconds`
(default 10800 seconds, matching the store's hourly cadence), future observations,
and malformed windows are unusable. Fresh windows on the same account still
contribute to its minimum. Exhausted windows contribute zero.
Hosts with their own Codex observations keep the local reader. A live host without
those observations reads the center's `quota-facts.json` in its plangraph config
directory. Set `PLANGRAPH_QUOTA_FACTS` to use another path. The file holds an
`observed_at` Unix timestamp in seconds and a `rows` array in the quota reader's
format. The worker applies its own `quota_facts_max_age_seconds` (default 900) to
the envelope and `quota_max_age_seconds` to observations. Missing, unreadable or
stale quota adds a counted `quota_stale` notice. A fresh window at or below the
floor excludes its account. Neither age setting may exceed 21600 seconds (six hours);
a larger one is `invalid_policy`. The tick refuses as `provider_quota` when every
account with fresh evidence is below the floor or booked. Explicit quota facts
remain a fallback when no account has a fresh reading.

An active Codex 429 or 402 booking no older than `quota_max_age_seconds` (at most six hours)
limits its own account or leg; an older booking is unknown, whatever reset it names. Combo-specific
bookings apply to their combo. An active unscoped limit on the native writer leg
stops that leg. Codex harness limits cover all the aliases written for the same
credential scope. A real success or a verified quota reprobe can clear older
harness alias bookings in that scope. An unreadable booking store adds
`quota_booking_unreadable` (D-7462).

For manual planning, run `plangraph batch form [--repo PATH] [--reviews PATH] [--policy PATH]`.
It reads Keeper ready items and the feeder's live writer inventory, then prints JSON spawn
cards in priority order. Each proposed batch contains five to twenty related items. The command
loads `deploy/feeder/policy.toml` from the selected checkout by default and uses the configured
token estimate and batch limit, with the limit bounded to five through twenty.
The command uses the spec write set when present and otherwise uses the Keeper item's file metadata.
Groups below five appear under `unbatched` and invalid metadata appears under `skipped`.
The command makes no claims or launches and runs while the feeder is off.

Spawn checks explicit writer batch cards (cards with `item_keys`) before placement. A card with
one to four items can carry `batch_reason: "fix-round: <reason>"` for an earlier run or
`batch_reason: "no-related-ready-item"` when no related item is ready. The second exception
checks Keeper directly using the batch members' key areas and write sets.
Cards with more than twenty items are refused.

Policy `batch_max_items` defaults to 6 in both the shipped policy loaded by the feeder service
and the built-in policy. The range is 1..=20. Set it to 1 for single-item runs. A value outside
the range refuses the tick as `invalid_policy`. A batch holds the
first eligible item in launch order plus later eligible items of its family or sharing its
files, in launch order. Every item is claimed on its own, then checked against the claimed
items of every host (the keeper snapshot, queued runs included): a claim whose files overlap
another live claim outside the batch is released by its own epoch and skipped as
`files_reserved_by:<key>`, so two hosts that claim at once never both keep overlapping files
(both may yield; the next tick retries). A failed launch releases only its own batch's claims.
Multi-item cards list every key as `item_keys` and carry the union of the files.
For a roster below five items, the feeder requests the `no-related-ready-item`
exception and Keeper checks the relationship against its current ready set.
When the configured cap would split a related set into a short roster, the
feeder emits a single-item card using `item_key`. Its
`PLANGRAPH-BATCH-INPUT-V1` brief gives the batch-writer one `Plan-Item` trailer per key.
Each live launch reserves its own status file in the review directory. The batch brief's
`STATUS_FILE` and the recorded `writer_status_path` name that same file, so review briefs read
only the DONE lines of their own run.

`--house-rules PATH` defaults to `deploy/feeder/house-rules.md`. Brief generation
preserves the keeper title, description (including Why/How), done criteria and
files and notes/PR/CI metadata, rendering string done criteria as plain text and appending that template with `{{item_key}}` substituted. The card fixes
`run_kind` to `native-codex` and `base_ref` to `refs/heads/main`; it also includes
repo, item key, review directory, files and the policy token estimate. Successful prompts
and cards remain in private `launch-*` directories beside the event log for the
asynchronous spawner. The card names the epochs the feeder holds in `claim_epochs`, so the
[lane guard](native-writer-progress-admission.md#claim-before-start) starts under them. If the launcher never starts, or returns a definitive
refusal or final failure, the feeder releases only the epochs this attempt
claimed. Failed compensation is recorded in the event.
Receipts are parsed before exit codes. Valid queued (exit 5) and unknown (exit 1)
receipts with a run ID retain their claims and produce `pending`. If the
launcher starts and produces no readable receipt, the feeder can recover an
admission from the local run listing. The lookup gets at most 20 seconds
within the original launch window. If it cannot identify a unique admission,
the claims remain held. Accepted receipts are atomically saved beside the card
so anonymous queued PS records can recover their item, files and host after
a restart.
Unknown or queued `run.status` in a handoff event requires reconciliation before
execution can be confirmed. The feeder skips unreadable receipt files and prunes
known terminal receipts only during live ticks with the switch open. Retain
launch directories while their runs are active.

Dry-run against the live keeper is read-only. After the scoped rollout GO,
deploy the CLI, policy, and feeder credentials to each approved Linux or WSL
checkout. In that checkout, install the user units with
`install -Dm644 deploy/systemd/pg-feeder.service ~/.config/systemd/user/pg-feeder.service`
and
`install -Dm644 deploy/systemd/pg-feeder.timer ~/.config/systemd/user/pg-feeder.timer`,
then run `systemctl --user daemon-reload`. After a healthy readback and rollout
approval, run `systemctl --user enable --now pg-feeder.timer`.
After installing the units and before enabling the timer, run
`plangraph feed --once --live-facts --readback`. Readback
ignores that switch, makes no claims, checks the Keeper principal for role
`l1` or `worker`, and reports live Windows RAM probe failures even when cached
RAM is usable. An eligible tick prints `would_spawn`. See [feeder decision evidence](feeder-decision-evidence.md) for prerequisite holds, placement and start budgets. The [attended inbox](operations/oversight-inbox.md#feeder-shadow) shows shadow coverage.

The feeder reads one day of ended writer attempts from Keeper. Until that
history includes a successful writer on the host, the feeder admits one writer
at a time and reports `canary_in_progress` while the slot is occupied. By default
it pauses a host after four non-successes among its last six attempts, including
writers that end with `no_commit`. The pause ends when enough unsuccessful
attempts leave that window.

Before the WSL workstation's feeder rollout is approved, keep the timer
disabled or set `feeder.off`. The host must show positive evidence of one of two states:
`systemctl --user is-enabled pg-feeder.timer` prints exactly `disabled` and
`systemctl --user is-active pg-feeder.timer` prints exactly `inactive` (any other
output, such as `enabled`, `enabled-runtime`, `active` or `activating`, does not count;
`systemctl --user disable --now pg-feeder.timer` reaches the state), or
`~/.config/plangraph/feeder.off` exists.

## Native Codex quota observations

Native Codex writers record their rate limit in `~/.codex/sessions` (the `.jsonl` files at the root
and under year/month/day). On each writer host `plangraph quota native-observe --account ALIAS`
prints the row the newest `codex` event would add:

```json
{"rows":[{"provider":"codex","connection_id":"ALIAS","window_key":"weekly","remaining_percentage":75.0,"next_reset_at":1900000000,"created_at":"2027-01-15T08:00:00Z"}]}
```

Only the event time and the used percent, window and reset time of the primary window are read.
`ALIAS` is the opaque account name the deployment owner assigns; hosts that share a subscription
share it, and it equals the gateway's connection id only when both are verified to be one account.
No row and a named reason (`no_session_source`, `no_codex_observation`, `malformed_record`,
`invalid_timestamp`, `invalid_reading`, `future_observation`, `ambiguous_observation`,
`scan_incomplete`) come back, with exit status 1, when there is no usable newest event.

Both commands are report-only until `PLANGRAPH_NATIVE_QUOTA_WRITE=1` is set on that host. With the
switch, `native-observe` needs `--account` and `--out FILE`, and the file receives this run's rows
(an empty list after a failed scan), mode 0600; without both it writes nothing and exits 2. The
center adds those files to its envelope:

```text
plangraph quota native-merge --envelope DB.json --native ALIAS=FILE [--observation-limits SMALLEST:LARGEST] [--out FILE]
```

A file with a foreign field, account or value contributes nothing. The newest row of an account
and window wins over the stored one. With `--observation-limits` (the smallest and largest
`quota_max_age_seconds` of the receiving workers, at most 21600), a native row no older than the
smallest limit also drops the same account's other stored windows that are older than the largest
one; native rows are never dropped. Without it they stay, and the reader refuses that account. To roll a host back, unset its switch and
remove its `--native` input. Copying the files from the writer hosts to the center is not part of
these commands.

## Publishing the quota snapshot

`plangraph quota --export PATH` writes the center's envelope and `plangraph quota --push
SSH_DESTINATION` replaces a worker's `~/.config/plangraph/quota-facts.json` over SSH. Both read the
quota snapshot store, stamp `observed_at` with the export time and keep the observation times. They
take the `--native` and `--observation-limits` inputs above. A snapshot without a usable codex
observation is not published, and a cut transfer leaves the previous file. The publisher applies no
age limit: an old observation arrives unchanged and the worker refuses it as `quota_stale`.

`pg-quota-facts@.timer` (one instance per worker) pushes every five minutes to the `HOST_LINK_SSH` destination of
`host-links/WORKER.env`. Set `QUOTA_SNAPSHOT_DB` in `quota-alarms.env`, and extra arguments as
`QUOTA_PUSH_ARGS`. The native rows are published only when one of those two files also sets
`PLANGRAPH_NATIVE_QUOTA_WRITE=1`; without it the push reports them and sends the store rows alone.
Host sync installs the template and enables no instance; enable one when the
feeder leaves dry mode, after the site's earlier push timer is stopped.

## One name per computer

A computer is known by its id in the host registry: `coding-vm`, `dell-build`,
`ws-build` or `tower-1`. `feeder/host_names.rs` holds the only table of former
names:

| former name | id |
|---|---|
| `coding` | `coding-vm` |
| `dell` | `dell-build` |
| `workstation`, `ws` | `ws-build` |

A name the host registry knows, as an id or an alias, in full or by its first DNS
label, is that registry entry, whatever the table says. Only a name the registry
does not know is read by the table. A former name, also as the first DNS label of
a longer one, is read as the table's target. If that target is a registry alias,
the alias resolves to its registered id, so
the decision, the placement candidates and the shadow record carry the id when a
computer still calls itself by the former name. A name in neither list stays
itself and refuses as `unknown_host:<name>` unless the policy lists it.

A policy file may still key `[max_writers]` by former or long names. The entry
under exactly the name the computer came in with counts, then the entry under its
id, then an entry under another of its names; of several of those, the smallest.
Two unaliased fully qualified names in different domains cannot inherit each
other's limits just because they share the first DNS label.

Stored records are mapped to the ids when they are read: the winner and the
candidates of a journalled placement, the idle places the oversight cursor holds
and the feeder's notice streaks, so a span or a streak goes on across the change
of name. The fold joins ranges in start order so that a range can bridge a gap
between two other aliases before the latest continuous span is chosen. The
oversight checks `feeder.stuck`, `feeder.shadow` and `feeder.notice`
read old records the same way. The writer balance first takes the newest
readiness record of each computer, under whichever name, and then judges whether
that record is ready.

An unreadable registry leaves idle-place coverage and shadow comparison incomplete.
Consuming ticks during the outage restarts idle spans when coverage resumes.
Oversight still reports feeder failures, silence, unowned holds, unpermitted live
starts, and an enabled timer that runs without writing a shadow record.

## Free disk for a new start

A new writer asks each work and build drive for 60 GB free, which covers
20 GB for the start and 40 GB left free afterward. Each unbuilt writer on that
drive adds 20 GB. The shared chooser caps that demand at 15 percent of the
drive's size. Configured floors still apply. With no other limits or
reservations, a 1.8 TB work drive can take a writer at 100 GB free and refuses
at 59 GB free. `work_disks/demand.rs` holds the rule. A refusal names the drive,
the free space and the required space in GB.

```text
disk_low: no work mount meets 5 GiB and the free space a new writer asks for (/mnt/work-a: work drive is above the high-water mark: 55 GB free, 60 GB asked for a new start)
```

`writer_start.rs` answers whether one more writer may start, and on which drives:
of each drive list, the drive its order takes among those that meet the demand.
The feeder asks before every start of a tick, counting the starts the tick has
already made or, on a trial tick, would make, and stops asking once the work
cutoff passes. The native writer and the native batch ask the same function when
they take their work drive and build drive, and refuse when no drive meets the
demand. The feeder passes them no path. A resumed run stays on its drives.

The feeder's question and a native start are one decision. The feeder reads every
drive setting from its effective environment, and its question takes no
round-robin turn. It refuses what a native start refuses, also a held disk
pressure and a registered writer host that lists no build drive. Only for a
computer that the registry does not mark as a writer host and that lists no build
drive does it answer without one. Each drive is read once per question. The policy's `disk_floor_bytes` is held against each drive the
writer would take, by the reading that drive was chosen by, plus 20 GB for each
unbuilt writer on it. The inventory page asks the same function for its drive.

A native start counts the writers from the run records of its computer. A record
that cannot be read may be a writer's: the start refuses and names it. Of two
starts that have not chosen their drives yet, only the later one, by start time and
then run id, counts the other, so both cannot refuse each other. Only started,
nonterminal writers reserve disk space. The writer cap and file-overlap checks
also account for queued writers and active controllers. Standalone affected
tests and check runs reserve no writer space.

A writer has two drives: that of its checkout, which counts for the work drive,
and that of its build, which counts for the build drive. A writer that names no
drive of a kind counts on every drive of that kind, and on a drive that holds both
it counts once. A started run counts on the drives its receipt names. A receipt
without them, and a simulated start of a trial tick, counts on every drive.
For the disk reservations it simulates, a dry run may refuse more than a live tick,
never less; the claim, start reservation and launch of a live tick can still refuse
a start that a dry run lists.

A writer is unbuilt until a check program of it was launched and has ended, green
or red. The check wrapper prints a line of its own once the check program has started,
and only that line says so: a host run that reports an exit without it leaves the
writer unbuilt, and so does a program that could not be started. A record whose
stored checks passed counts as built too, so an older record without that mark
does. A retry or a recheck that replaces those checks keeps that. A check that
found the pool busy, that the build host refused or that failed before the launch
leaves the writer unbuilt.

A measured shortage is an ordinary refusal of the tick, with `first_refused` on a
trial tick, and `feeder.stuck` counts it as a disk refusal. A drive that cannot be
read, a work mount that is gone, or an unreadable host profile or registry is a
failed source: the tick refuses, carries `error: true`, and the shadow does not
count it as evaluated. If the tick already started work, it records the starts
and gives the drive fault as its top-level reason for oversight. A pinned build
drive that is gone or cannot be read is never replaced by another one.

`PLANGRAPH_DISK_MIN_FREE_PERCENT` is a second limit on a mount list without a host
profile. A set value counts as it stands. For a new writer's start, the unset
limit is 10 percent free capped at 60 GB. A writer's build drive uses the same
default on resume and when building the publication policy. Generic build
probes and standalone Cargo preflight use 10 percent of the drive
([build pool](specs/WS-WORK-DRIVES-BUILD-POOL.md)). Profile floors apply as before.
The disk alarm at 85 percent used raises its notice and stops no start.

## Batch roster admission

Implement and native writer cards with an explicit batch roster pass through
`plangraph batch admit` before placement. The check uses the same key and file scope
matching as the feeder for the no-related-work exception. The spawner returns the
admission refusal if it cannot run the CLI or verify that exception. See [writer feeder](writer-feeder.md).

## Writer model and effort

The feeder uses the `native-codex` leg and takes its model from the current
Codex subscription entry in `catalog/ai-registry.json`. Cards carry `model` and
`effort` with `effort_decision` set to D-7758. Clear work requests medium effort.
A high review tier, open specification points or open card approvals requests
high effort. A batch uses high effort if any member does. The existing hold for
high-tier specifications with unresolved points still applies.

Use `{{writer_trailer}}` in custom feeder house rules for the Writer trailer
matching the card. Dry plans and live launches share the same card builder.
At or below the configured remaining-quota floor the decision names
`provider_quota` and no writer starts.

## Batch brief rendering

Versioned batch briefs render the item specs before the Run values block. The
block has a 150-word limit, including the trailers and gate paths. Admission
identifies the item key when its text contains a Keeper truncation marker or a
Markdown heading without content. Code examples can quote the marker and heading
syntax.

Batch formation excludes Keeper rows marked `merged_on_default`.

## Codex pool pace

The live feeder records a Codex pool sample at most once every ten minutes.
It includes per-window usage and reset times, ready item count, and live and
waiting runs by leg. When measured usage is below 70% of the elapsed-window
pace and implementation or unseated review work is ready, oversight reports
the alert even on ticks with zero admitted runs.
The feeder fills those places through its usual admission policy. A successful
Codex quota probe can clear unscoped 429 bookings captured before that call.

## Scheduled shadow decisions

For shadow rollout, install the shipped feeder service with its timer and clear
any earlier command override. The unit runs with `--dry-run --record-shadow`.
A dry tick evaluates capacity and work with the kill switch bypassed and marks
its decision with `kill_switch_ignored` while the hold is present. It never claims
or launches work. Hosts whose registry entry has explicit roles without
`implement` return `non_writer_host` before a capacity or Keeper read.

The dry tick records proposed keys, host, and leg, plus the first refused
candidate and its reason. It emits one `would start <n> keys:` line on stderr.
The 30-minute `feeder/shadow.json` history retains decisions, notices and idle slots,
and each tick's limits and live setting, which [Settings](settings-page.md) reads as the feeder's report.
`plangraph oversight run --check feeder.shadow` reports matches, shadow-only and
actual-only placements, idle slots, and gaps in local placement evidence.
Run the check on each feeder host.
A tick with a `quota_stale`, `quota_booking_unreadable` or `windows_ram_live_probe`
notice, whether it proposes work, idles or refuses, is recorded as `source_unavailable`,
is not counted as evaluated and has no batch compared that no evaluated tick proposed.
Live and recorded shadow ticks accumulate `notice_counts` by host and kind in
`feeder/notices.json`. Readback leaves the totals untouched. The `feeder.notice`
oversight check warns after 24 hours of repeated notices. A healthy tick or a gap
over 30 minutes resets the streak while preserving its total.

The initial Keeper ready request uses the configured [tick work budget](feeder-decision-evidence.md#tick-deadline).

## Live starts

The shipped unit is dry. Live starts need a separate change of the unit's command, which drops
`--dry-run`, the setting below and the decision it names; `feeder.off` is stronger than all three.

Only one computer may start writers. `live_host` in `deploy/feeder/policy.toml` names it: exactly
one name, compared with the canonical name of this computer (`PLANGRAPH_HOST_NAME`, else `self` of
the host registry, aliases resolved). Every other computer stays dry with `live.held_by`
`not_the_live_host:<name>`, whatever its own setting says. Without a value, or with an empty one,
no computer starts (`no_live_host`), and a list of names makes the policy invalid. A tick that is
given `--policy` never starts (`policy_given_by_hand`). The named computer also needs a writer
limit under `[max_writers]` for its canonical name, or the tick refuses it as `unknown_host`.

On that computer, `~/.config/plangraph/feeder-live.toml` permits the starts:

```toml
live = true
decision = "D-<number>"        # the decision whose row permits live starts here
starts_per_hour = 2
writers = 2                    # at the same time, parked writers included
projects = ["plangraph"]
```

The file is off by default. A missing, unreadable or invalid file, `live = false` or a missing
decision number keep the tick dry, and so does a tick without `--live-facts`; the row says why in
`live.held_by`. The kill switch `feeder.off` is stronger than the file.

### The decision that permits it

The number in the file permits nothing by itself. Every live tick fetches the origin main of the
decision log that `PLANGRAPH_BASE_DECISIONS_FILE` names (the log the spawner reads its waivers
from) and reads that one row with the Keeper's decision reader. The decision cell of the row must
hold exactly one token of this form, with single spaces and the full 40 digit commit id:

```text
Feeder-Live: <host id> <full commit id>
```

The host must be this computer, which is the one `live_host` names. The installed release (the
release receipt whose binaries are the installed ones) must be that commit or a later one, and
must be on `origin/main` of the checkout. Otherwise the tick stays dry and `live.held_by` says
which part is missing: `decision_log_unconfigured`, `decision_unreadable`, `decision_missing`,
`decision_ambiguous`, `decision_withdrawn` (a later row retires it, or its cell opens with
`withdrawn`, `superseded`, `replaced` or `corrected`), `decision_grants_no_start`,
`decision_grants_more_than_once`, `decision_names_another_host`, `installed_release_unknown`,
`granted_commit_not_in_release` or `installed_release_not_on_main`.

### One decision, and what is read before each start

A tick decides once. A tick that may write takes its local lock first and then reads, in this
order: the policy, the computer registry, the writers of this computer, the runs of the fleet, the
Keeper's items, the attempts and the open pull requests. It decides on those readings, claims the
items of one batch, reserves the start at the Keeper and starts exactly the card and brief of that
decision. The Keeper refuses a claim of an item that is no longer open or that has unfinished
dependencies, and it binds the reservation and its single dispatch grant to the claim epochs. The
claim itself takes no expected epoch.

One tick starts one batch (`one_start_per_tick`), and a dry tick with a usable setting proposes
one.

From the first reading to the start of the spawner at most 60 seconds pass, on a clock that only
moves forward. Older readings start nothing (`facts_too_old`): the claims and the reserved start go
back, and neither the hour nor the token budget counts the start (a `withdrawn` row in the start
record). If that row cannot be written, the start stays counted and the tick is an error.

Right before the spawner process the tick reads two things once more. First it lists the writers of
this computer again, with the same strict reader as before: when they reach the setting's
`writers`, parked ones included, nothing starts (`max_writers`), and a listing that cannot be read
stops the start as a fault (`writers_unreadable`, or `writer_admission_busy`, which is no fault,
while another start holds the lock). Then it reads the stop switches: the kill switch, `live_host`
and the setting file. The claims and the reserved start go back as above.

Nothing else is read again. Any other change in the world within these 60 seconds, for example a
grant withdrawn or an item changed, is accepted: the Keeper reservation, the cap of one start per
tick and the next tick bound it. This is a decision, not an open point. The same holds for the
policy cap, which the second count does not apply.

* Writer places. The limit is the smallest of `writers`, the policy cap of this computer
  (`[max_writers]`), the ceiling of its host profile and what free memory allows. `writers` counts
  parked writers; the cap counts those that hold a place. Until the computer has a successful writer
  in the last day, any writer present, a parked or hand started one included, stops the start
  (`canary_in_progress`).
* The writers of this computer are listed from the spawner's records of this computer and the
  launcher's session records. That list decides their places and their write sets, also where the
  listing of the fleet says otherwise; a writer whose records name no host is one of this computer.
  [`sessions.waiting`](operations/oversight-inbox.md#sessions-waiting) reads the same local rows.
  A tick that may write lists them under the spawner's `native-writer-admission.lock`; while another
  start holds that lock the feeder does not start (`writer_admission_busy`). A run record without
  its `run_id` or `status`, a writer's session record without its `name`, `session_name` or `host`,
  any other record that cannot be read, a session roster that is needed and not answered, or a run
  of unknown state counts as a full computer (`writers_unreadable`). The decision row names the
  source in `unreadable_source`, for example `run record <run id>: invalid_json`: the record file or
  the probe and the kind of error, with no path beyond the run id.
* The lock is given back before the spawner runs, because the spawner takes it itself. The spawner
  counts native writers against the host profile, not against the feeder's cap, and a hand launch
  takes no lock.
* The host pause counts failed attempts of every project. With a usable setting, a reading login
  that sees only some projects leaves the history unknown, and nothing starts
  (`attempt_history_unknown`). Attempts or a token total that cannot be read are a fault: the tick
  row carries `error` and the finding `no_progress`, and the tick exits 2.

A spawner call that is killed at the launch cutoff, dies or answers nothing usable has an unknown
result. The claims and the reserved start stay, and nothing else starts for these items. Later
ticks settle it from the run records. While a run record names the start, it is carried on and
settles by how the run ends. Without any run record the start is given back, as capacity, once the
claim leases have ended or the items are no longer claimed under them, and only by a tick that read
every record of this computer.

### Two logins

A live computer has two Keeper logins. `PG_TOKEN_FILE` stays the login of the dry tick: it reads the
ready list, the items and the attempt history, so it must see all projects (`whoami` shows an empty
`projects` list). `PG_FEEDER_TOKEN_FILE` names the token file of the login that claims, releases and
reserves starts, a worker login limited to plangraph. Without it a real tick runs dry
(`live_login_missing`). The claims belong to this second login, so the claim heartbeat profile that
renews them (`plangraph-claim-heartbeat@.service`) must use it. Without such a profile the claims of
a long run lapse when the claim lease ends, two hours by default.

Every start is written to `feeder/starts.jsonl` before the spawner is asked: items, computer,
reason, decision, status file, estimated tokens and the CPU, memory and disk that were read. A
second row holds the spawner's answer. The record keeps 5000 rows; the status files of older
starts stay in `feeder/permitted-starts.txt`, so oversight still knows their writers as permitted.
A start that cannot be written is not launched and counts as a failed start of its items; an answer
that cannot be written appears in the tick row as `start_record_error`. A record that cannot be
read refuses with `start_record_unreadable`, as an error, in live, dry and readback ticks. A dry or
readback decision on a computer with a usable setting refuses once `starts_per_hour` is used up,
proposes no more batches than the hour still allows and names the batch it held back in
`first_refused`. A tick that started a batch and then failed still lists what it started, and is
an error: it exits 2, oversight counts it and the shadow history records it as unavailable.

A dry tick, a readback and a held tick list the runs without finishing abandoned ones, on this
computer and on those asked over SSH: the listing names a publisher that cannot run
(`PLANGRAPH_LIFECYCLE_PUBLISHER=/dev/null/read-only`), and the feeder puts itself before `ssh` so
that the command sent to another computer names it too. That command also sets
`PYTHONDONTWRITEBYTECODE=1`, so a listing writes no bytecode into a checkout there.

## What is taken first

Among the items of one project a started item goes before a new one. An item is started when the
Keeper's current facts show work: it is in review, holds verified evidence of its current claim,
has landed commits or an open pull request, or has a branch named for exactly that item (`lane/<id>` or `lane/feeder-<id>`,
locally or on `origin`). A claim alone is no work, and neither is the text of a note. Then pull
request work, CI fixes and other work follow, by priority; among equal priorities
`category: speed` goes first. The pull request labels of a note still move an item forward in that
order. With `open_pr_bound` set, more open pull requests than the bound (drafts and
those labelled `parked` do not count), or a count that cannot be read, leave only started items; a list of 1000 or more is no count. The count has ten seconds, so
a stalled `gh` leaves the tick the time to take them.

The batch admission of a spawn does not believe the card about this. For a short batch it counts
the open pull requests itself and, above the bound, asks the Keeper for the work of every member of
the roster. Only when every member is started does it ignore related items that are not.

Never taken: items of `basic-analysis`, items of the owner or the operator, questions and
decisions, items without a specification, and items of review tier high whose specification has
an open question: a section headed `Open questions`, `Open points` or `Questions`, its
subsections included, that says something other than none, or an entry under
`spec_facts.open_approvals` of its card.

`token_budget_per_hour` in the policy refuses a start once the tokens of the attempts that ended
in the last hour, plus the estimates of the last hour's starts that have not reported their own,
reach that number. It needs a login that sees the
attempts of all projects (`whoami` shows an empty `projects` list) and both usage counters of every
attempt that ended in that hour; otherwise the total is unknown and nothing starts
(`token_total_unknown`). The budget is unset until a person sets it.
The tick records an unset budget as `null` in its limits. The [Settings page](settings-page.md#in-force)
shows that as `not set`.

## Windows task samples

Schedule the native Windows executable to run
`plangraph feed windows-ram-sample PATH` every two minutes. Use a file on a
Windows volume readable from WSL under the service account. Set
`PLANGRAPH_WINDOWS_RAM_SAMPLE` in the service environment to the WSL path of
that file. A missing, stale or future task sample records a notice and falls
back to WSL memory with its usual floor.

## Independent admission limits

The configured per-host writer cap bounds live RAM and CPU-based slots. The
capacity line reports the effective limit and the decision's `limits` object
reports the configured cap, provider quota reading and floor, and landing backlog.

The CLI checks native batch scope through `pg-spawnd native-writer-policy
duplicate-batch` before placement. The read-only check refuses a batch with
an item or push ref already held by a native writer in the configured state.

Set `landing_backlog_max` to enforce a backlog bound. The feeder uses
`plangraph land-train waiting --repo PATH --format count` under the tick's discovery
budget. This is the existing exact-head landing projection, with the same
acceptance records and forge observations. The count excludes heads whose
acceptance has invalidated under the current seat policy. The feeder refuses
when the count exceeds the configured maximum or the projection cannot be read.

The feeder also skips a family after `barren_family_pause_runs` failed ended
implement attempts across hosts, among its recent attempts in the last day.
The skip names the family and observed failure count.

## PostgreSQL test fixture admission

Before forming a batch or claiming work, the feeder reads the selected
items' trusted cards from `origin/main`. An item whose check requires the
writer PostgreSQL fixture is skipped with
`postgres_test_fixture_unavailable` when the local probe fails. Other items
continue through normal batch selection.

Cards are read as YAML, including the JSON subset. Repeated project prefixes
in Keeper keys resolve to the same trusted card as the canonical key.

The Rust CLI readback fixtures use a real Git executable on their isolated
PATH and commit the candidate cards to their pinned `origin/main` tree.
