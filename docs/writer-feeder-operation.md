# Writer feeder operation

## One name per computer

A computer is known by its id in the host registry: `coding-vm`, `dell-build`,
`ws-build` or `tower-1`. `feeder/host_names.rs` holds the only table of former
names:

| former name | id |
|---|---|
| `coding` | `coding-vm` |
| `dell` | `dell-build` |
| `workstation`, `ws` | `ws-build` |

The host registry resolves full names and first DNS labels to their registered ids.
An id that is itself a former name maps to the present name unless the registry
assigns that present name to another computer. A name the registry does not
recognize is looked up in the table by its first DNS label. If the table's target
is a registry alias, it resolves to the registered id. Decisions, placement
candidates and shadow records use the resolved id. An unrecognized name with
no table entry refuses as `unknown_host:<name>` unless the policy lists it.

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
oversight checks use the mapped ids for idle places in `feeder.error`,
shadow comparisons in `feeder.shadow` and notice streaks in `feeder.notice`.
The writer balance first takes the newest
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

### Owner-named P10 incidents

A native writer card with exactly one distinct `item_keys` entry can request
`"batch_exception": {"reason":"owner_incident","decision_id":"D-123"}`.
Keeper must give the item a stored priority of 10. The active row in the
protected decision log must name the full item key as a separate token, for
example `demo:INCIDENT` in backticks. The usual prerequisite and lane checks apply.
The target rechecks the final roster with `plangraph batch admit --record-owner-incident`
and saves `batch_exception` and `batch_exception_count: 1` on the run record.
This check waits up to 45 seconds, because it reads Keeper and then the decision log, 20 seconds each at most.

## Writer model and effort

The feeder's native writer uses the `native-codex` leg and takes its model from the current
Codex subscription entry in `catalog/ai-registry.json`. Cards carry `model` and
`effort` with `effort_decision` set to D-7758. Clear work requests medium effort.
A high review tier, open specification points or open card approvals requests
high effort. A batch uses high effort if any member does. The existing hold for
high-tier specifications with unresolved points still applies.

Use `{{writer_trailer}}` in custom feeder house rules for the Writer trailer
matching the card. Native briefs use the card's model and effort. Routed briefs
use the selected leg's trailer, and routed cards carry its model and any effort
specified by the leg. Dry plans and live launches share the same card builder.
The feeder skips a model at or below its remaining-quota floor and checks the
next one in policy order. If no model qualifies, the decision reports `provider_quota`.

## Batch brief rendering

Versioned batch briefs render the item specs before the Run values block. The
block has a 150-word limit that excludes `Plan-Item` trailers and `GATE_PATHS`. Admission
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
The spawn card carries the cap as `writer_cap`, and the spawner checks it again
under its own lock against [every writer of the computer](placement-rules.md#native-writer-places).

The CLI checks native batch scope through `pg-spawnd native-writer-policy
duplicate-batch` before placement. The read-only check refuses a batch with
an item or push ref already held by a native writer in the configured state.
A `native-codex` record that names no role counts as a writer's.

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
