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

`deploy/manifest.toml` at the pinned default tip then narrows the pairs:

- A retired unit, a `not_deployed` entry, and a unit the manifest does not name
  need no pair. The last applies only when the scanned repository is the item's
  own. A binary the manifest does not name keeps its pairs.
- A host without a role of the entry needs no pair. If none of the selected hosts
  holds the role, every registry host that holds it is required.
- A host whose roles cannot be read keeps its pairs, marked `roles unreadable`.

A repository without a readable manifest narrows nothing, except that retired
units never count. With no host to require, the answer is `(hosts unnamed)`.

## Proof

A pair is proven by a verified `deploy` row of the item's present epoch,
recorded at or after its latest landing as the live check counts it (a oneshot
service needs its timer's row), or by that host's release receipt when it holds
the item's landings and:

- for `bin:NAME`, a binary of exactly that name is installed. An added entry
  point takes its name from its package's `Cargo.toml` at the pinned commit: the
  `[[bin]]` of that file, else the package name for `src/main.rs`;
- for a unit, its definition is current and its process proves it.

A target that no role places is asked of the selected hosts, and of every host
of the release roster when none is selected. A failed unit holds the pair even
beside a deploy row. The missing pair names the
reason, for example `host:unit (unit failed)`.

## Decision holds

A unit that the operator keeps off has no deployment to prove. A decision row
holds it with a named field in its decision cell:

```text
Deploy-Hold: host=<host id or alias> unit=<unit file> until=<YYYY-MM-DD>;
```

`until` is optional and is the last day, in UTC, the hold applies. The field
ends at `;` or at the end of the cell and holds nothing else. Write one field per
`host` and `unit` pair. Prose, a quoted field, a field with any other word and a
row inside a code block give no hold. A hold ends when its day passes or when a
later row supersedes, corrects, withdraws or replaces its decision, written with
the number directly after the verb (`Supersedes D-12`). Other wording, such as
"lifts the hold", ends nothing.

`deploy-pending` leaves a held pair out of the missing pairs and names it on
standard error, for example
`host:unit is held off by D-12 (decisions at <commit>)`. A hold never covers a
binary, a unit the host reports failed or turned on, or an answer without a
host (`(hosts unnamed)`). It is not a deployment proof: an item that also owes
live evidence still needs its `deploy` row. Keeper records only the missing
pairs, so the decision row is the record of the hold.

The holds come from `decisions_file` of the Keeper config (`PG_CONFIG`, else
`~/.local/share/plangraph/keeper.json`), read from `origin/main` of its
repository and never from the checkout. When the last fetched copy holds a
missing pair, `origin` is fetched again before the hold counts. A fetch or read
that fails gives no hold. A new row counts once that checkout has fetched it,
which Keeper does whenever it reads a decision.

An item that owes pairs and has all of them proven gets no further refusal from
the aggregate receipt gate. That gate keeps its job for items without pairs. A
`deploy-pending` run that times out or fails refuses the item as
`deploy_policy_failed`, a Git read past 30 seconds as
`deploy_manifest_unreadable`, and the close page goes on.

`host-sync --check-release` reports `unit_health` in the fleet read
(`PLANGRAPH_RELEASE_ARTIFACT_RECEIPT=1`). Each manager call has a deadline of
three seconds. The record only grows: it keeps `state` and `on`, and a host
that reports only those gives unknown health for its units and still proves
binaries. A unit's reading holds three separate facts:

- `failed`: the unit is failed or its last result was not success.
- `current`: the loaded definition equals the release's file and no daemon
  reload is pending; unknown when either file cannot be read.
- `run`: what its process shows, as below.

| Unit | `proven` requires |
| --- | --- |
| service with a timer of its family, or `Type=oneshot` | last run started after the definition was written and succeeded; a family timer is active |
| service started only by another unit's `OnFailure=` | nothing further |
| any other service | active, and its main process started after the definition and the `ExecStart` program were written, to the microsecond; else `old process` |
| any other unit | active |

Health is reported also when Keeper cannot compare the receipt's revision with
its copy of the repository; such a receipt proves no landing. Templates and
units rendered by their own installer report no health. A host whose installed
binary reports no health proves binaries only. Both cases need a `deploy` row.
