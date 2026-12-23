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

A pair is proven by a verified `deploy` row (a oneshot service needs its
timer's row), or by that host's release receipt when it holds the item's
landings and:

- for `bin:NAME`, the binary is installed;
- for a unit, its health is `ok`.

A failed unit holds the pair even beside a deploy row. The missing pair names
the reason, for example `host:unit (unit failed)`.

`host-sync --check-release` reports `unit_health` in the fleet read
(`PLANGRAPH_RELEASE_ARTIFACT_RECEIPT=1`). A unit is `ok` when its loaded
definition equals the release's file, no daemon reload is pending and:

| Unit | Required |
| --- | --- |
| service with a timer of its family, or `Type=oneshot` | last run started after the definition was written and succeeded; a family timer is active |
| service started only by another unit's `OnFailure=` | not failed |
| any other unit | active |

Templates and units rendered by their own installer report no health. A host
whose installed binary reports no health proves binaries only. Both cases need a
`deploy` row.

## Units a decision holds off

Attach a hold as a `deploy` row on a claimed, open or in-review item:

```
kind: deploy
ref:  {"host": "HOST", "unit": "UNIT", "hold": "D-NNNN"}
```

Keeper records the row as unverified, because the unit is not active. The gate
verifies it at each close: the decisions log must hold `D-NNNN`, no later row
may retire it, and its decision cell must name the unit (file name or family
name). The hold satisfies that pair and stays on the closed item. It stops
counting when the host's receipt reports the unit enabled or running. A close
path that reads no receipt trusts the hold until its decision is retired.
