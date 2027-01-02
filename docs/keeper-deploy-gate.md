# Keeper deploy gate

A merged item that ships a systemd unit or a new binary stays open until every
required `host:unit` pair is proven. `plangraph keeper-policy deploy-pending`
decides this. Keeper calls it on every close path with the item's facts on stdin
and reads back the missing pairs. The merge-close report prints the same list.

## Required pairs

The hosts come from the aggregate host-sync proof, else the item's
`Deploy-Hosts:` line matched against the reporting hosts, else every reporting
host, else the part's `Deploy:` trailers, else every release host of the
registry. The registry is `PG_LANDING_HOSTS`. Roles are read as deployment
reads them: `PG_HOST_ROLES`, the `host-roles` file and the registry entry for the
local host, the registry entry for the others.

A part's trailers count for the program that its own package builds from the
file the part added. Where only a folder or file name is known and more than one
changed file goes by it, whether or not each builds a program, every program it
can mean also owes the release roster.

`deploy/manifest.toml` at the pinned default tip then narrows the pairs:

- A retired unit, a `not_deployed` entry, and a unit the manifest does not name
  need no pair. The last applies only when the scanned repository is the item's
  own. A binary the manifest does not name keeps its pairs.
- A host without a role of the entry needs no pair. If none of the selected hosts
  holds the role, every registry host that holds it is required. `pg-feeder` names
  the roles `keeper` and `worker`, so each host with one of them owes its pair.
- A host whose roles cannot be read keeps its pairs, marked `roles unreadable`.

A repository without a readable manifest, or with nothing at its configured path,
narrows nothing, except that retired units never count. The retired
units are the list in `rust/plangraph-cli/src/deploy_manifest/retired.rs`. A path that holds
something else, or cannot be read, is an error, and the close is refused. With no
host to require, the answer is `(hosts unnamed)`.

## Proof

A pair is proven by a verified `deploy` row of the item's present epoch,
recorded at or after its latest landing as the live check counts it (a head that
a GO named for the item is one of its landings; the automatic close dates the
landing from its accepted proofs for both checks; a oneshot service needs its
timer's row), or by that host's release receipt when it holds the item's
landings and:

- for `bin:NAME`, a binary of exactly that name is installed. An added entry
  point takes its name from its package's `Cargo.toml` at the pinned commit: the
  `[[bin]]` of that file, else the package name for `src/main.rs`. With
  `autobins = false` an undeclared file is no program. A row counts only under
  that name. With nothing at the configured path the name cannot be read, so
  every `bin:` pair stays, marked `program name unreadable` when a proof under the
  folder's name exists;
- for a unit, its definition is current and its process proves it.

A target that no role places is asked of the selected hosts, and of every host
of the release roster when none is selected. A failed unit holds the pair even
beside a deploy row. The missing pair names the
reason, for example `host:unit (unit failed)`.

An item that owes pairs and has all of them proven gets no further refusal from
the aggregate receipt gate. That gate keeps its job for items without pairs. A
`deploy-pending` or `host-sync-proof` run that times out or fails refuses the
item as `deploy_policy_failed`, and the close page goes on. A Git read that
fails or passes 30 seconds is such a failure; in the aggregate gate it refuses
as `deploy_manifest_unreadable`. Only a path the commit does not have counts as
absent.

`host-sync --check-release` reports `unit_health` in the fleet read
(`PLANGRAPH_RELEASE_ARTIFACT_RECEIPT=1`). Each manager call has a deadline of
three seconds. The record only grows: it keeps `state` and `on`, and a host
that reports only those gives unknown health for its units, keeps a `failed`
unit failed and still proves binaries. Installation watches use
`activation_proven` and `activation_failed` for runs tied to the installed
binary inodes and current unit definition. A rollout can start these runs
before it saves the release stamp. Long-running services report their current
invocation identity and start. The legacy gate continues to use these facts:

- `failed`: the unit is failed or its last result was not success.
- `current`: the loaded definition equals the release's file and no daemon
  reload is pending; unknown when either file cannot be read.
- `run`: what its process shows, as below.

| Unit | `proven` requires |
| --- | --- |
| service with a timer of its family, or `Type=oneshot` | last run started after the definition was written and succeeded; a family timer is active |
| service started only by another unit's `OnFailure=` | nothing further |
| any other service | active, and its main process started after the definition and the `ExecStart` program were written, to the microsecond; else `old process` |
| a family timer that is not read | nothing is proven and the unit is not known to be off |
| any other unit | active |

Health is reported also when Keeper cannot compare the receipt's revision with
its copy of the repository; such a receipt proves no landing. Templates and
units rendered by their own installer report no health. A host whose installed
binary reports no health proves binaries only. Both cases need a `deploy` row.


## Decision holds

A unit that the operator keeps off can be recorded as held by a named field in the
decision cell of a decision row:

```text
Deploy-Hold: host=<host id or alias> unit=<unit file> until=<YYYY-MM-DD>;
```

A hold has no effect on merge-to-done: `deploy-pending` still lists a held pair, and
nothing reads the field yet. The reader (`keeper_policy/deploy_hold.rs`) is for the
settlement of deployments after the merge. It takes a copy of the decisions file that
the caller has pinned to one revision, and it fetches and writes nothing.

`until` is optional and is the last day, in UTC, the hold applies. The field ends at `;`,
at `·`, at the next named field (such as `Waives:`) or at the end of the cell, and holds
nothing else. Write one field per `host` and `unit` pair. The row counts only when the
header of its own table has `decision` as its third column and as many columns as the row;
the table ends at the first line that does not start with `|`. Prose, a quoted field and a
field with any other word give no hold. The standalone Rust hold reader uses rows
visible to either the historical or validated interpretation and returns an
unreadable result if a fence lacks a closing marker of the same character and
sufficient length. Deployment settlement has no production caller for this reader
yet. The reader keeps a hold if the interpretations disagree about its retirement.
A hold ends when its day passes or when a later row
supersedes, corrects, withdraws or replaces its decision, written with the number directly
after the verb (`Supersedes D-12`). Decision authority also honors the
frozen Keeper reader's decimal digit spellings. The same list rule applies to GO approvals
(`Withdraws D-12 and D-14` retires both earlier decisions). Other wording, such
as "lifts the hold", ends nothing.
