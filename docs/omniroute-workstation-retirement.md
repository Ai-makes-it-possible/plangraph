# Workstation gateway retirement

The attended operator uses the serialized maintenance path for rehearsal,
retirement and recovery. Retain the installation and data and apply the D-7227
exclusions for native Muse and direct Meta throughout.

1. Freeze the current fleet inventory, central deployment, policy and upstream
   release revisions. For every host, save the effective central client revision
   and the known-working pre-cutover client revision, including overrides. Use
   the [parent route and child read-back](opencode-gateway.md#fleet-endpoint-read-back)
   for both. Resolve the API edge, witnessed transport, exact-head join and gate,
   deployment read-back and both [central drift checks](../deploy/omniroute/README.md#read-only-drift-against-the-approved-export-and-the-registry)
   against each host's frozen revisions and effective client settings.
2. Record the configured service identity, active and enabled states, and retained
   volume or directory identity. Refuse missing or ambiguous proof and inventory,
   revision, route or data drift. A dry run stops after preflight reads.
3. Rehearse central unavailability through the approved controlled probe. Restore
   the workstation service to its captured active and enabled states and reapply
   each host's retained revisions. Verify routes, child settings and exclusions,
   then restore the recorded central settings and verify central health.
4. Replay the rehearsal receipts. Immediately before stopping, repeat the
   service, data, revision and route checks. Repeat preflight and rehearsal on drift.
5. Stop the configured workstation service and confirm it is inactive. Disable
   it and independently confirm it is still inactive and disabled. Check the
   retained data identity and every host's central route, child and exclusions.
6. After interruption, read back both service settings against preflight before
   finishing the transition. If central is unhealthy, restore the captured service
   states and retained client revisions on every host. Verify service, data, routes,
   children and exclusions before resuming. Preserve both receipt sets and obtain
   fresh preflight and rehearsal evidence before retrying.

## Checklist and receipts

Each checklist row records the ordered stage ID, client settings, active and enabled expectations,
route health, the act recorded and the outcomes that include it. `captured` means
the setting before stop. `either` permits rollback from either enabled state
after stop. A null health expectation leaves health open until the next read-back.

```json retirement-checklist
[
    ["preflight", "central", "captured", "captured", true, "read", ["dry-run", "rehearsal", "retired", "resumed", "rolled-back", "rolled-back-disabled"]],
    ["outage", "central", "captured", "captured", false, "probe", ["rehearsal", "retired", "resumed", "rolled-back", "rolled-back-disabled"]],
    ["rehearsal-restore", "retained", "captured", "captured", true, "restore", ["rehearsal", "retired", "resumed", "rolled-back", "rolled-back-disabled"]],
    ["rehearsal-verify", "retained", "captured", "captured", true, "read", ["rehearsal", "retired", "resumed", "rolled-back", "rolled-back-disabled"]],
    ["return-central", "central", "captured", "captured", true, "central-clients", ["rehearsal", "retired", "resumed", "rolled-back", "rolled-back-disabled"]],
    ["before-stop", "central", "captured", "captured", true, "read", ["retired", "resumed", "rolled-back", "rolled-back-disabled"]],
    ["stop", "central", "off", "captured", null, "stop", ["retired", "resumed", "rolled-back", "rolled-back-disabled"]],
    ["interrupted", "central", "off", "captured", true, "read", ["resumed"]],
    ["disable", "central", "off", "off", null, "disable", ["retired", "resumed", "rolled-back-disabled"]],
    ["postflight", "central", "off", "off", true, "read", ["retired", "resumed"]],
    ["unhealthy", "central", "off", "either", false, "read", ["rolled-back", "rolled-back-disabled"]],
    ["rollback-restore", "retained", "captured", "captured", true, "restore", ["rolled-back", "rolled-back-disabled"]],
    ["rollback-verify", "retained", "captured", "captured", true, "read", ["rolled-back", "rolled-back-disabled"]]
]
```

Supply one sanitized JSON bundle per replayable outcome.

- `outcome` is a checklist outcome. `scope` contains opaque nonblank `inventory`,
  `deploy`, `policy`, `upstream`, `service` and `data` identities. `initial` is
  the captured pair of active and enabled booleans in that order.
- `hosts` contains one row per frozen host. `id` is a site-neutral label made
  of ASCII letters, digits and hyphens. `central` and `retained` each contain
  the client settings revision (including overrides), parent route identity and
  child launch identity. Use opaque labels for both route identities.
  `g1` holds `scope`, central `client` revision, full reviewed `head` and
  `edge`, `transport`, `deploy`, `drift_export` and `drift_registry` references.
- `stages` holds the ordered receipts. Each has a unique `id`, the preceding
  receipt's ID in `previous` (null at preflight), `step`, `scope`, boolean
  `active` and `enabled`, and the recorded `act`. Each stage has a `hosts`
  list with one row per host. Each row contains `id`, the observed `route`
  triple, and boolean `healthy`, `native_muse` and `direct_meta` read-backs.
  Require at least one unhealthy host for outage evidence and all healthy for success.
- Beside the bundle, provide a self-contained sanitized Git checkout for each
  host at its site-neutral ID. Preserve the compared commits and the exact-head
  `.git/reviews/approval-HEAD.txt` and `.git/reviews/approval-HEAD.joined.json`.
  Preserve witness identities and remove site and credential values.

Set `PLANGRAPH_RETIREMENT_RECEIPTS` to the bundle file and run from the repository root:

```sh
cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test gateway_retirement retirement_receipt_replay -- --exact
```

Replay uses the join and review gate. The operator verifies fleet coverage and evidence freshness.
