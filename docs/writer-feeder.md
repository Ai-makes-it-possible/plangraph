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
roster entry or a live PID establishes liveness for sessions absent from ps. On
Linux, the kernel can confirm a PID even when the feeder's procfs hides its entry.
The feeder also recognizes its own PID as live.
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

The native supervisor samples CPU under the drive reservation lock before choosing drives or
publishing the start. A CPU refusal leaves the drive cursors and checkout directories in place.
It carries the launch's status path so a feeder tick can settle a queue continuation as capacity
and return the start budget.

Before a tick that may start a writer counts the places, it asks `pg-spawnd reconcile-supervisors`
for each record that says `running` and has no end, as the listing did: a run whose supervisor has
exited ends there. The program is `PLANGRAPH_LIFECYCLE_PUBLISHER`, else `pg-spawnd` on `PATH`, else
`~/.local/bin/pg-spawnd`.

Two readers of a tick still read every record: the landing backlog (`plangraph land-train waiting`,
used when `landing_backlog_max` is set), and the listing that adopts a start whose receipt is
unreadable. The `writers_unreadable` refusal names the failed writer record or listing program in
`unreadable_source`, alongside the read error or subprocess status.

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
in a local policy file. Feeder writer counts and fleet occupancy share a case-insensitive
resolver for registry names, former host names and DNS names. The feeder reads registry aliases
from `~/.config/plangraph/hosts.json` and gives explicit policy `[host_aliases]` precedence.
A facts host inconsistent with registry `self` or `PLANGRAPH_HOST_NAME` refuses;
active writers with no host refuse instead of silently counting zero.

`--live-facts` samples available memory, one-minute load, and free disk on the
run-state and existing Cargo target filesystems. Linux and WSL count host CPUs
from `/proc/stat`, independent of service affinity and CPU quota. The identity
comes from `PLANGRAPH_HOST_NAME` or the host registry.

On WSL, Windows free physical memory above its floor caps `MemAvailable`. The
15-second probe prefers PowerShell in `PATH` and falls back to the stock
executable under `/mnt/c/Windows/System32`. Either executable uses the newest
listening socket in `/run/WSL` when `WSL_INTEROP` is absent. A failed probe emits
`windows_ram_live_probe` and uses WSL memory above its normal floor. Fresh cached Windows RAM
stays visible in readback. When `.exe` fails with an exec format error, check
[`wsl-interop`](setup-components.md#wsl-executable-interop) on that computer.

Live hosts admit by free RAM above `ram_floor_bytes`, divided by
`ram_per_run_bytes` to measure `slots_by_ram`. The host profile's
`writer_places` or `max_writers` caps the resulting writer limit, with the
feeder's configured limit as the fallback. Low work disk or a build queue with
at least one waiting writer per pool slot pauses new writers. Active builds
consume pool slots. Live selection and the final start check use the smaller of
the local and policy caps. Parked writers count toward both the ceiling and the queue.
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
Duplicate preflight compares the keys named in the requested card against those runs.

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
harness alias bookings in that scope. The feeder reads the [routing ledger](spawner-leg-state.md). An unreadable booking store adds
`quota_booking_unreadable` (D-7462).

For manual planning, run `plangraph batch form [--repo PATH] [--reviews PATH] [--policy PATH]`.
It reads Keeper ready items and the feeder's live writer inventory, then prints JSON spawn
cards in priority order. The [chain batching policy](../skills/phase-batch-orchestration/SKILL.md#form-the-batch) governs the planned roster. The current selector
loads `deploy/feeder/policy.toml` from the selected checkout by default and uses the configured
token estimate and batch limit, with the limit bounded to five through twenty.
The command uses the spec write set when present and otherwise uses the Keeper item's file metadata.
Groups below five appear under `unbatched` and invalid metadata appears under `skipped`.
The command makes no claims or launches and runs while the feeder is off.

Spawn checks explicit writer batch cards (cards with `item_keys`) before placement. A trial
pick requires exactly one item, even when related items are ready.
Admission matches the roster and batch steps to the sealed dispatch in this computer's
feeder store. A missing pick returns "This pick is not stored on this computer."
A batch assigned to a different computer names that computer before SSH or any claim.
A session running under the same account can write the feeder state itself, so the one-item
exception must be removed before the feeder starts by itself.
Other batch cards require five to twenty items. A card with one to four items
can carry `batch_reason: "fix-round: <reason>"` for an earlier run or
`batch_reason: "no-related-ready-item"` when no related item is ready. The second exception
checks Keeper directly using the batch members' key areas and write sets.
Cards with more than twenty items are refused.

Policy `batch_max_items` defaults to 6 when the source leaves it unset. The feeder loads its
configured batch size and per-computer caps from the deployed policy. The batch size range is 1..=20.
Set it to 1 for single-item runs. A value outside
the range refuses the tick as `invalid_policy`. The tick reports `limits.batch_max_items` for settings readback.
A batch holds the first eligible item in launch order plus later eligible items of its family or sharing its
files, in launch order. Every item is claimed on its own, then checked against the claimed
items of every host (the keeper snapshot, queued runs included): a claim whose files overlap
another live claim outside the batch is released by its own epoch and skipped as
`files_reserved_by:<key>`, so two hosts that claim at once never both keep overlapping files
(both may yield; the next tick retries). A failed launch releases only its own batch's claims.
Multi-item cards list every key as `item_keys` and carry the union of the files.
For an ordinary batch roster below five items, the feeder requests the `no-related-ready-item`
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
The feeder sends the card and the brief as before; the rules file is the operator's own setting and holds no credentials.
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

### Starting a trial pick

The trial timer checks item eligibility before assigning a proposal slot and
keeps one waiting pick for one eligible item. The pick binds
the complete Keeper item content and wish to the exact card and brief. The feeder's private
state keeps the inputs. The timer logs the decision summary. It replaces the
waiting pick after one hour, when Keeper shows that the item changed or was
claimed, or when the current proposal for the item no longer matches the pick.
Each named pick pins its own branch and writer run name with the first eight hexadecimal digits of its ID, so a later pick for the same item can reserve a fresh branch.

`plangraph feed --once --readback` shows the waiting pick's ID, items, wish,
reason and age. Give the start for that ID with
`plangraph feed --once --start-pick ID`. A new named start requires a valid
setting with `live = false` and records `live_setting_hold: setting_off` in the
start journal. The shadow records the normal batch proposal. The trial then
checks and routes at most `batch_max_items` candidates in priority order, with
up to five seconds of the remaining tick budget. It reports `trial_budget` if
that time runs out. A candidate's `no_route` or `no_independent_reviewer`
refusal closes that item's waiting pick with the same reason. The trial tries
the next candidate within its bounds after an item refusal or a route to a
writer that cannot run a named pick. Holds on the computer or feeder service
leave a waiting pick in place.

The feeder reads Keeper and checks the policy file limits, `canary_in_progress`,
the pause after failed runs using complete attempt history, the landing limits,
the stop file, and the checks of the computer. A fresh fleet placement that
ranks another computer first holds the named start. The first dispatch requires the
saved Keeper revision even if an edit restored the selected item content.
The feeder books the dispatch before
recording that the spawner may be called. If `feeder.off` appears while that
receipt is being sealed, the feeder withdraws the dispatch and reports `kill_switch`.
An interrupted preparation known to be unsent gives back its own booking and
ends as `not started`. Once the spawner may have been called, the feeder checks
the owner's receipts. The feeder uses its fleet reader for the timer and the
named start's inventory and authorization. A local start through
`plangraph-spawn` inherits `PG_URL` and `PG_TOKEN_FILE`. For a named start, the
feeder takes those settings from the running local spawner service so one
worker login claims, renews, and returns the run. Configure the service with a
worker that has access to the item and point the reader at the same Keeper.
When `PG_FEEDER_TOKEN_FILE` is set, it must identify the same worker as the
service. A different worker, different Keeper, or unverified service login
refuses the start before dispatch.
The spawner enforces the effective feeder writer cap under
its admission lock. Its native batch card uses the absolute provider paths from
`PLANGRAPH_BATCH_CI_CLASS_COMMAND` and `PLANGRAPH_BATCH_TRAIN_JOIN_COMMAND`. These paths
identify installed executables on the computer that runs the batch.
If the destination CPU is busy at registration, the named launch waits within its admission window with the same run ID, pick and Keeper epoch. A repeat while that command is waiting reports `pick state busy`.
The launcher checks the stop file, pick expiry, trial setting and original cutoff
at supervisor release. Those checks also apply to a first direct `batch-steps` takeover after
the starter exits. A takeover with a saved CPU wait requires a passing sample.
A busy CPU leaves the run waiting.

The card names `refs/heads/main` and the steps pin the commit selected by the
trial. The worktree starts at that commit even when main has advanced. If the
commit has left main's history, the worktree step refuses the pick. The placed
run stores the writer report at `reviews/status.txt` and renders the brief with
that path. The batch step runner performs the checks and review for these cards.

Repeat the same command if the launch reply is lost. The feeder checks the
local run journal and settles after a complete scan without conflicting receipts.
If it reports `pick_launch_outcome_unknown`, `retry_safe` confirms that a repeat
can recover the same dispatch. The response includes a known `run_id` and its
current `wait_reason` when available.
The same command returns the recovered or saved run ID while the exact epoch is
claimed with a live lease or held in review. The trial reads the owner record
before proposing another pick. It reports `pick_in_dispatch: PICK RUN` while
the dispatch is unresolved and includes the run ID once known. It settles an
ended run from the verified owner outcome and waits for any remaining claim to
be returned.
With a complete owner read showing no pick receipt and no unresolved claim, an
expired dispatch ends once as `not started`, even after a failed registration.
The verified result clears its estimated tokens and keeps its dispatch in the
hourly start count.
The timer can then store a new pick. An incomplete read or unresolved owner
claim keeps the dispatch pending, even after a launcher refusal.
Recovery uses the remaining feeder deadline.
Once a dispatch is in doubt, repeating its ID checks for the existing admission.
The feeder saves a definitive refusal before reading owner pages and reports
that refusal while the pages are unavailable.
It records the launch result once per dispatch before settling the pick.
After claiming, the launcher rereads the fleet's claims as its claimant, then
takes a fresh snapshot for prerequisites. An overlapping scope or a parked prerequisite returns the
launcher's exact grant. The placed launcher reserves and dispatches that epoch
through the same Keeper start budget as a timer start. It journals the attempt
with the owner run so the claimant can settle refused and ended starts.
The launcher also checks that
the first grant is the epoch immediately after the one saved at selection and
compares the content digest, excluding ownership, timestamps and activity.
The digest also excludes Keeper's computed state, priority and deployment views
while retaining the declared priority and dependencies.
A mismatch returns its own claim. The launcher publishes
`chain/pick.json` with the pick ID, original revision, start giver and time
before publishing the run. The feeder links the run after seeing the owner's
receipt and durable evidence that the launcher released the supervisor. Oversight
matches the owned pick receipt to the feeder's start booking and actual roster.
A terminal owner run that
never started a supervisor releases its token estimate, returns a refusal and
permits one fresh authorization for the same pick when the Keeper status,
dependencies, and launch inputs still agree with the original selection and the
next claim epoch follows the epoch returned by that run.
The ordinary check reads ATX headings line by line. A question above a line
of dashes still holds the item. The trial also reads indented headings and
apparent questions inside HTML and unclosed code fences. A trial pick requires the Markdown and card
files to match the trial's pinned `origin/main` commit. The same commit supplies
the house rules and becomes the pick's launch base. The card supplies the write
set and declared work on secrets still holds the pick. The named-start origin check
refuses URLs with a username or password. HTTPS without user information,
scp-style SSH addresses and local paths pass this check.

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

## Writer model order

The feeder works through `[[writer_models]]` in file order on each tick. Each
entry has a `model`, the `quota_provider` identity in the quota snapshots, and
a `remaining_floor_percent`. A model needs one account whose newest observation
for every known window leaves strictly more than the floor. An incomplete
account cannot supply headroom. A fresh observation after a reset can
restore the first model to the top of the order.

The shipped order contains only the native Sol writer. Its existing account
and booking checks still apply. An additional model can use its center-published
pool alongside local Codex readings. Additional models use the spawner's
implementation route. Use the model spelling returned by that route. Before selecting a model,
the feeder checks the repository review route with its family excluded. The
launch pins a routed leg and cannot fall through to a different one.
A routed writer gets the assigned work and writes its report in an isolated
worktree. The native writer continues to use its native batch supervisor.

Each ordered decision and admitted start reports `writer_selection` with
`chosen_model`, `leg` and the ordered `skipped` models. The skip reasons are
`ceiling`, `stale`, `unknown`, `no_route` and `no_independent_reviewer`.
The existing `provider_quota` refusal remains the stop reason when no model
qualifies. Configuration files from before the model order retain the previous
proposal behavior until they declare `writer_models`.

## Operations

With `PLANGRAPH_BASE_DECISIONS_FILE` unset or empty, the live grant uses the
site's `keeper.decision_source`. The `log` source holds with
`decision_log_unconfigured`. The `keeper` source reads `/v1/decision_document`
and requires a complete document from the Keeper ledger. Configuration or read
failures, including withheld rows, hold with `decision_unreadable`. The row
check holds with `decision_missing`, `decision_ambiguous`, or
`decision_withdrawn` for an absent, duplicate, or retired grant.
A later withdrawal can retire several grants in one decision. The feeder checks
every D-id in the list with either source.

See [writer feeder operation](writer-feeder-operation.md) for
<a id="one-name-per-computer"></a>[host identity](writer-feeder-operation.md#one-name-per-computer),
<a id="free-disk-for-a-new-start"></a>[disk admission](writer-feeder-operation.md#free-disk-for-a-new-start),
<a id="batch-roster-admission"></a>[batch admission](writer-feeder-operation.md#batch-roster-admission),
[owner-named incidents](writer-feeder-operation.md#owner-named-p10-incidents),
<a id="writer-model-and-effort"></a>[writer model and effort](writer-feeder-operation.md#writer-model-and-effort),
<a id="batch-brief-rendering"></a>[batch briefs](writer-feeder-operation.md#batch-brief-rendering),
<a id="codex-pool-pace"></a>[pool pace](writer-feeder-operation.md#codex-pool-pace),
<a id="scheduled-shadow-decisions"></a>[scheduled shadow decisions](writer-feeder-operation.md#scheduled-shadow-decisions),
<a id="live-starts"></a>[live starts](writer-feeder-operation.md#live-starts),
<a id="the-decision-that-permits-it"></a>[live authorization](writer-feeder-operation.md#the-decision-that-permits-it),
<a id="two-logins"></a>[Keeper logins](writer-feeder-operation.md#two-logins),
<a id="one-decision-and-what-is-read-before-each-start"></a>[tick reads](writer-feeder-operation.md#one-decision-and-what-is-read-before-each-start),
<a id="what-is-taken-first"></a>[item order](writer-feeder-operation.md#what-is-taken-first),
<a id="windows-task-samples"></a>[Windows samples](writer-feeder-operation.md#windows-task-samples),
<a id="independent-admission-limits"></a>[admission limits](writer-feeder-operation.md#independent-admission-limits)
and <a id="postgresql-test-fixture-admission"></a>[PostgreSQL fixtures](writer-feeder-operation.md#postgresql-test-fixture-admission).
On the placed host, recording an owner incident uses the remaining writer
admission time.
See <a id="native-codex-quota-observations"></a>[native quota observations](writer-feeder-quota.md#native-codex-quota-observations)
and <a id="publishing-the-quota-snapshot"></a>[snapshot publishing](writer-feeder-quota.md#publishing-the-quota-snapshot)
for the quota producers.

The owner page's [project standstill findings](owner-web.md#project-standstills-on-now)
use the feeder's recorded model decision when reporting why a project is idle.
